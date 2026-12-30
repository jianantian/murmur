use galac_voice::{AgcConfig, SAMPLE_RATE, encode_pcm, encode_pcm_with_agc, transport, vad};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use zeroize::Zeroizing;

#[derive(Clone, Debug)]
pub struct LoadedAudio {
    pub samples: Vec<i16>,
    pub wav_bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct PreprocessOptions {
    pub agc: bool,
    pub opus_roundtrip: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AcousticMetrics {
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub rms_dbfs: f64,
    pub active_rms_dbfs: Option<f64>,
    pub noise_floor_dbfs: Option<f64>,
    pub est_snr_db: Option<f64>,
    pub peak_dbfs: f64,
    pub clipping_ratio: f64,
    pub vad_speech_ratio: f64,
    pub vad_segments: usize,
    pub leading_silence_ms: Option<u64>,
    pub trailing_silence_ms: Option<u64>,
    pub warnings: Vec<String>,
}

/// Loads any supported audio file (`.wav` natively, or `.m4a`/`.caf`/`.aac`/`.mp3`/`.ogg`
/// via `ffmpeg` / `afconvert`) into standardized 16 kHz mono PCM16 + WAV bytes.
pub fn load_audio(path: &Path) -> Result<LoadedAudio, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "wav" {
        let bytes =
            std::fs::read(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        return decode_wav_to_16k(&bytes);
    }

    let tmp = std::env::temp_dir().join(format!("murmur-asr-eval-{}.wav", std::process::id()));
    let conv_res = transcode_to_wav16k(path, &tmp);
    if let Err(err) = conv_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    let bytes = std::fs::read(&tmp)
        .map_err(|e| format!("failed to read transcoded wav {}: {e}", tmp.display()));
    let _ = std::fs::remove_file(&tmp);
    decode_wav_to_16k(&bytes?)
}

/// Converts any audio file (such as iOS Voice Memos `.m4a` / `.caf`) into 16 kHz mono PCM16 WAV.
pub fn transcode_to_wav16k(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let ext = src
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "wav" {
        let loaded = load_audio(src)?;
        std::fs::write(dst, &loaded.wav_bytes)
            .map_err(|e| format!("failed to write {}: {e}", dst.display()))?;
        return Ok(());
    }

    // Prefer ffmpeg (broadest codec support across iOS/macOS/Android recordings).
    if let Ok(status) = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(src)
        .args(["-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(dst)
        .status()
        && status.success()
    {
        return Ok(());
    }

    // Fallback to macOS built-in afconvert.
    let status = Command::new("afconvert")
        .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
        .arg(src)
        .arg(dst)
        .status()
        .map_err(|e| {
            format!(
                "failed to transcode {} (neither ffmpeg nor afconvert succeeded): {e}",
                src.display()
            )
        })?;
    if !status.success() {
        return Err(format!(
            "afconvert failed to transcode {} (exit {:?})",
            src.display(),
            status.code()
        ));
    }
    Ok(())
}

pub fn decode_wav_to_16k(bytes: &[u8]) -> Result<LoadedAudio, String> {
    let mut reader =
        hound::WavReader::new(Cursor::new(bytes)).map_err(|e| format!("invalid WAV file: {e}"))?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels).max(1);

    let interleaved: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.map(|v| f32::from(v) / 32768.0))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("WAV read error: {e}"))?,
        (hound::SampleFormat::Int, 24 | 32) => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("WAV read error: {e}"))?
        }
        (hound::SampleFormat::Float, 32) => reader
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("WAV read error: {e}"))?,
        other => {
            return Err(format!(
                "unsupported WAV sample format {:?} ({} bits)",
                other.0, other.1
            ));
        }
    };

    let mono: Vec<i16> = interleaved
        .chunks_exact(channels)
        .map(|frame| {
            let avg = frame.iter().sum::<f32>() / channels as f32;
            (avg.clamp(-1.0, 1.0) * 32767.0).round() as i16
        })
        .collect();

    if mono.is_empty() {
        return Err("audio contains zero samples".to_owned());
    }

    if spec.sample_rate == SAMPLE_RATE {
        let wav_bytes = wrap_wav16k(&mono);
        return Ok(LoadedAudio {
            samples: mono,
            wav_bytes,
        });
    }

    let resampled = encode_pcm(Zeroizing::new(mono), spec.sample_rate)
        .map_err(|e| format!("resampling failed ({} Hz -> 16 kHz): {e}", spec.sample_rate))?;
    let wav_bytes = resampled.to_vec();
    let samples = read_pcm16_from_wav(&wav_bytes)?;
    Ok(LoadedAudio { samples, wav_bytes })
}

pub fn apply_preprocess(
    audio: &LoadedAudio,
    opts: PreprocessOptions,
) -> Result<LoadedAudio, String> {
    let mut current = audio.clone();
    if opts.agc {
        let wav = encode_pcm_with_agc(
            Zeroizing::new(current.samples.clone()),
            SAMPLE_RATE,
            AgcConfig::default(),
        )
        .map_err(|e| format!("AGC preprocessing failed: {e}"))?;
        let wav_bytes = wav.to_vec();
        let samples = read_pcm16_from_wav(&wav_bytes)?;
        current = LoadedAudio { samples, wav_bytes };
    }
    if opts.opus_roundtrip {
        let compressed = transport::compress_wav(&current.wav_bytes)
            .map_err(|e| format!("Opus compression failed: {e}"))?;
        let limit = current.wav_bytes.len().max(44) + 65_536;
        let decompressed = transport::decompress_wav(&compressed, limit)
            .map_err(|e| format!("Opus decompression failed: {e}"))?;
        let wav_bytes = decompressed.to_vec();
        let samples = read_pcm16_from_wav(&wav_bytes)?;
        current = LoadedAudio { samples, wav_bytes };
    }
    Ok(current)
}

pub fn read_pcm16_from_wav(wav_bytes: &[u8]) -> Result<Vec<i16>, String> {
    let mut reader = hound::WavReader::new(Cursor::new(wav_bytes))
        .map_err(|e| format!("failed to parse 16k WAV: {e}"))?;
    reader
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("failed to read PCM16 samples: {e}"))
}

pub fn wrap_wav16k(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

pub fn pcm16_le_bytes(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn dbfs_from_rms(rms: f64) -> f64 {
    if rms <= 1e-9 {
        -96.0
    } else {
        (20.0 * rms.log10()).max(-96.0)
    }
}

fn samples_rms(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s) / 32768.0;
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt()
}

/// Computes acoustic front-end health metrics + Silero VAD segmentation on 16 kHz mono PCM16.
pub fn inspect_audio(samples: &[i16]) -> AcousticMetrics {
    let total_samples = samples.len();
    let duration_ms = (total_samples as u64) * 1000 / u64::from(SAMPLE_RATE);
    let rms = samples_rms(samples);
    let rms_dbfs = dbfs_from_rms(rms);

    let peak_abs = samples
        .iter()
        .map(|&s| (f64::from(s) / 32768.0).abs())
        .fold(0.0_f64, f64::max);
    let peak_dbfs = dbfs_from_rms(peak_abs);

    let clipped = samples
        .iter()
        .filter(|&&s| s.unsigned_abs() >= 32_700)
        .count();
    let clipping_ratio = if total_samples == 0 {
        0.0
    } else {
        clipped as f64 / total_samples as f64
    };

    // Run pure-Rust Silero VAD to separate speech vs non-speech regions.
    let mut detector = vad::silero::Detector::new(vad::silero::Config {
        start_threshold: 0.45,
        end_threshold: 0.30,
        hangover: Duration::from_millis(250),
    })
    .expect("valid silero config");

    let mut events = detector.push(samples);
    events.extend(detector.finish());

    let mut segments: Vec<(usize, usize)> = Vec::new();
    let mut current_start: Option<usize> = None;
    for ev in events {
        match ev {
            vad::Event::SpeechStart { sample } => {
                if current_start.is_none() {
                    current_start = Some((sample as usize).min(total_samples));
                }
            }
            vad::Event::SpeechEnd { sample } => {
                if let Some(start) = current_start.take() {
                    let end = (sample as usize).min(total_samples);
                    if end > start {
                        segments.push((start, end));
                    }
                }
            }
        }
    }
    if let Some(start) = current_start
        && total_samples > start
    {
        segments.push((start, total_samples));
    }

    let mut speech_mask = vec![false; total_samples];
    for &(s, e) in &segments {
        for flag in &mut speech_mask[s..e] {
            *flag = true;
        }
    }

    let speech_samples: usize = segments.iter().map(|(s, e)| e - s).sum();
    let vad_speech_ratio = if total_samples == 0 {
        0.0
    } else {
        speech_samples as f64 / total_samples as f64
    };

    let active_rms_dbfs = if speech_samples > 0 {
        let sum_sq: f64 = samples
            .iter()
            .zip(&speech_mask)
            .filter(|(_, is_speech)| **is_speech)
            .map(|(&s, _)| {
                let v = f64::from(s) / 32768.0;
                v * v
            })
            .sum();
        Some(dbfs_from_rms((sum_sq / speech_samples as f64).sqrt()))
    } else {
        None
    };

    // Estimate noise floor from non-speech frames; if audio is almost 100% speech,
    // fall back to the 10th percentile of 20ms frame RMS levels.
    let frame_len = 320usize; // 20 ms
    let mut non_speech_frame_dbs = Vec::new();
    let mut all_frame_dbs = Vec::new();
    for (idx, chunk) in samples.chunks_exact(frame_len).enumerate() {
        let start = idx * frame_len;
        let db = dbfs_from_rms(samples_rms(chunk));
        all_frame_dbs.push(db);
        if !speech_mask[start..start + frame_len].iter().any(|&b| b) {
            non_speech_frame_dbs.push(db);
        }
    }
    let noise_floor_dbfs = if non_speech_frame_dbs.len() >= 5 {
        non_speech_frame_dbs.sort_by(f64::total_cmp);
        Some(non_speech_frame_dbs[non_speech_frame_dbs.len() / 2])
    } else if !all_frame_dbs.is_empty() {
        all_frame_dbs.sort_by(f64::total_cmp);
        Some(all_frame_dbs[all_frame_dbs.len() / 10])
    } else {
        None
    };

    let est_snr_db = match (active_rms_dbfs, noise_floor_dbfs) {
        (Some(speech), Some(noise)) => Some(speech - noise),
        _ => None,
    };

    let leading_silence_ms = segments
        .first()
        .map(|&(s, _)| (s as u64) * 1000 / u64::from(SAMPLE_RATE));
    let trailing_silence_ms = segments
        .last()
        .map(|&(_, e)| (total_samples.saturating_sub(e) as u64) * 1000 / u64::from(SAMPLE_RATE));

    let mut warnings = Vec::new();
    if segments.is_empty() {
        warnings.push("no_speech_detected".to_owned());
    }
    if let Some(active) = active_rms_dbfs {
        if active < -35.0 {
            warnings.push(format!("low_gain({active:.1}dBFS)"));
        }
    } else if rms_dbfs < -40.0 {
        warnings.push(format!("very_quiet({rms_dbfs:.1}dBFS)"));
    }
    if clipping_ratio > 0.001 {
        warnings.push(format!("clipping({:.2}%)", clipping_ratio * 100.0));
    }
    if let Some(snr) = est_snr_db
        && snr < 10.0
    {
        warnings.push(format!("low_snr({snr:.1}dB)"));
    }
    if let Some(lead) = leading_silence_ms
        && lead < 50
    {
        warnings.push(format!("tight_leading_onset({lead}ms)"));
    }
    if let Some(trail) = trailing_silence_ms
        && trail < 50
    {
        warnings.push(format!("tight_trailing_cutoff({trail}ms)"));
    }

    AcousticMetrics {
        duration_ms,
        sample_rate: SAMPLE_RATE,
        rms_dbfs,
        active_rms_dbfs,
        noise_floor_dbfs,
        est_snr_db,
        peak_dbfs,
        clipping_ratio,
        vad_speech_ratio,
        vad_segments: segments.len(),
        leading_silence_ms,
        trailing_silence_ms,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_samples(seconds: f32, amp: f32) -> Vec<i16> {
        let n = (SAMPLE_RATE as f32 * seconds) as usize;
        (0..n)
            .map(|i| {
                let v = amp * (std::f32::consts::TAU * 440.0 * i as f32 / SAMPLE_RATE as f32).sin();
                (v * 32767.0).round() as i16
            })
            .collect()
    }

    #[test]
    fn wrap_decode_and_preprocess_roundtrip_preserve_16k_format() {
        let mut pcm = vec![0i16; 4000];
        pcm.extend(sine_samples(0.8, 0.04));
        pcm.extend(vec![0i16; 4000]);
        let wav = wrap_wav16k(&pcm);
        let loaded = decode_wav_to_16k(&wav).unwrap();
        assert_eq!(loaded.samples.len(), pcm.len());

        let agc = apply_preprocess(
            &loaded,
            PreprocessOptions {
                agc: true,
                opus_roundtrip: false,
            },
        )
        .unwrap();
        assert_eq!(agc.samples.len(), pcm.len());
        assert!(samples_rms(&agc.samples[6000..12000]) > samples_rms(&loaded.samples[6000..12000]));

        let opus = apply_preprocess(
            &loaded,
            PreprocessOptions {
                agc: false,
                opus_roundtrip: true,
            },
        )
        .unwrap();
        assert_eq!(opus.samples.len(), pcm.len());
    }

    #[test]
    fn inspect_audio_flags_clipping_and_low_gain() {
        let quiet = sine_samples(1.0, 0.002);
        let q_metrics = inspect_audio(&quiet);
        assert_eq!(q_metrics.duration_ms, 1000);
        assert!(q_metrics.rms_dbfs < -45.0);

        let loud: Vec<i16> = vec![32_767; 16_000];
        let l_metrics = inspect_audio(&loud);
        assert!(l_metrics.clipping_ratio > 0.9);
        assert!(l_metrics.warnings.iter().any(|w| w.starts_with("clipping")));
    }
}
