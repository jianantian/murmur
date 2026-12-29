use murmur_core::{voice::VoiceError, *};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Default)]
struct VoiceApi(Mutex<Vec<(Uuid, Vec<u8>)>>);

#[async_trait::async_trait]
impl Remote for VoiceApi {
    fn account(&self) -> AccountId {
        AccountId::parse("0198a4c0-15e7-7000-8000-000000000001").unwrap()
    }
    async fn list(&self, _: Option<&str>) -> Result<Page, UploadError> {
        unreachable!()
    }
    async fn create(&self, _: Uuid, _: &str) -> Result<Fragment, UploadError> {
        unreachable!()
    }
    async fn upload_voice(&self, key: Uuid, wav: &[u8]) -> Result<PageItem, UploadError> {
        let mut uploads = self.0.lock().unwrap();
        uploads.push((key, wav.to_vec()));
        if uploads.len() == 1 {
            return Err(UploadError::Transient);
        }
        Ok(PageItem {
            fragment: Fragment {
                revision: 0,
                content_version: Some(1),
                id: "v1".into(),
                title: "voice".into(),
                tags: vec![],
                spine_analysis_enabled: true,
                thread_id: None,
                enrichment_status: Enrichment::Failed,
                media: vec![],
            },
            content: "transcript".into(),
            input_type: "voice".into(),
            created_at: "2026-01-01T00:00:00Z".parse().unwrap(),
        })
    }
}

#[tokio::test]
async fn batch_fallback_retries_same_audio_and_key_and_records_one_transcript() {
    let client = Client::open(":memory:").await.unwrap();
    let api = Arc::new(VoiceApi::default());
    let session = client.sign_in(api.clone()).await.unwrap();
    let mut clip = session
        .voice_from_pcm(vec![1000; 4410], 44100)
        .await
        .unwrap();
    assert_eq!(clip.take_transcript().await.unwrap(), None);
    assert_eq!(
        clip.upload().await,
        Err(VoiceError::Upload(UploadError::Transient))
    );
    assert!(session.watch_timeline().snapshot().entries.is_empty());
    assert_eq!(clip.upload().await.unwrap(), "v1");
    assert_eq!(clip.upload().await.unwrap(), "v1");
    let view = session.watch_timeline().snapshot();
    assert_eq!(view.entries.len(), 1);
    assert_eq!(view.entries[0].text, "transcript");
    assert_eq!(view.entries[0].input_type, "voice");
    let uploads = api.0.lock().unwrap();
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[0], uploads[1]);
    let (key, wav) = &uploads[0];
    assert_eq!(key.get_version_num(), 4);
    assert!(wav.starts_with(b"RIFF") && wav.len() > 44);
}

#[tokio::test]
async fn guests_and_revoked_sessions_cannot_upload() {
    let client = Client::open(":memory:").await.unwrap();
    let api = Arc::new(VoiceApi::default());
    let guest = client.guest().await.unwrap();
    assert!(matches!(
        guest.voice_from_pcm(vec![0; 100], 16000).await,
        Err(VoiceError::Core(Error::Guest))
    ));
    let session = client.sign_in(api.clone()).await.unwrap();
    let mut clip = session
        .voice_from_pcm(vec![123; 1600], 16000)
        .await
        .unwrap();
    client.guest().await.unwrap();
    assert_eq!(
        clip.upload().await,
        Err(VoiceError::Core(Error::SessionChanged))
    );
    assert!(api.0.lock().unwrap().is_empty());
}

struct DeviceEngine(galac_voice::Location);
#[async_trait::async_trait]
impl galac_voice::AsrEngine for DeviceEngine {
    fn capabilities(&self) -> galac_voice::Capabilities {
        galac_voice::Capabilities {
            location: self.0,
            formats: &[galac_voice::Format::Wav],
            modes: &[galac_voice::Mode::Batch],
        }
    }

    async fn recognize_batch(
        &self,
        audio: galac_voice::Audio<'_>,
        language: &str,
    ) -> Result<String, galac_voice::AsrError> {
        assert_eq!(self.0, galac_voice::Location::Local);
        assert_eq!(language, "zh");
        assert_eq!(&audio.bytes[..4], b"RIFF");
        Ok("端侧草稿".into())
    }
}

#[tokio::test]
async fn local_recognition_neither_uploads_nor_creates_a_fragment() {
    use galac_voice::{AsrError, Location};
    let client = Client::open(":memory:").await.unwrap();
    let api = Arc::new(VoiceApi::default());
    let session = client.sign_in(api.clone()).await.unwrap();
    let clip = session
        .voice_from_pcm(vec![900; 4800], 48000)
        .await
        .unwrap();
    assert_eq!(
        clip.transcribe_local(&DeviceEngine(Location::Cloud), "zh")
            .await,
        Err(VoiceError::Recognition(AsrError::Policy))
    );
    let clip = session
        .voice_from_pcm(vec![900; 4800], 48000)
        .await
        .unwrap();
    assert_eq!(
        clip.transcribe_local(&DeviceEngine(Location::Local), "zh")
            .await
            .unwrap(),
        "端侧草稿"
    );
    assert!(session.watch_timeline().snapshot().entries.is_empty());
    assert!(api.0.lock().unwrap().is_empty());
}
