//! A portable snapshot of active timeline records. No auth state, signed URLs or host paths.
use crate::store::Capture;
use murmur_core::{Delivery, MediaAttachment, Timeline};
use nsh_core::prelude::*;
use serde_json::json;
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tempfile::NamedTempFile;
use zip::{ZipWriter, write::SimpleFileOptions};

const MEDIA: &str = "export.media_incomplete";
const WRITE: &str = "export.write_failed";
type Result<T> = std::result::Result<T, &'static str>;

fn image(
    media: &MediaAttachment,
    client: &mut Option<reqwest::blocking::Client>,
    out: &mut impl Write,
) -> Result<()> {
    let mut source: Box<dyn Read> = if let Some(file) = media
        .local_path
        .as_ref()
        .and_then(|path| File::open(path).ok())
    {
        Box::new(file)
    } else {
        if client.is_none() {
            *client = Some(
                reqwest::blocking::Client::builder()
                    .https_only(true)
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(60))
                    .build()
                    .map_err(|_| MEDIA)?,
            );
        }
        let resp = client
            .as_ref()
            .ok_or(MEDIA)?
            .get(&media.url)
            .send()
            .map_err(|_| MEDIA)?;
        if resp.status() != reqwest::StatusCode::OK {
            return Err(MEDIA);
        }
        Box::new(resp)
    };
    let mut header = [0u8; 16];
    source.read_exact(&mut header).map_err(|_| MEDIA)?;
    if nsh_core::picker::sniff(&header).is_none() {
        return Err(MEDIA);
    }
    out.write_all(&header).map_err(|_| WRITE)?;
    io::copy(&mut source, out).map_err(|_| MEDIA)?;
    Ok(())
}

fn build(view: Arc<Timeline>, dir: &Path, is_zh: bool) -> Result<NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix("Murmur-")
        .suffix(".zip")
        .tempfile_in(dir)
        .map_err(|_| WRITE)?;
    let mut zip = ZipWriter::new(file.as_file_mut());
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut client = None;
    let mut notes = Vec::with_capacity(view.entries.len());
    for entry in view.entries.iter() {
        let id = entry.local_id;
        let mut attachments = vec![];
        let mut markdown = format!(
            "# {}\n\n{}\n",
            crate::ui::day(entry.created_ms).format("%Y-%m-%d %H:%M:%S %:z"),
            entry.text
        );
        for (i, m) in entry.media.iter().enumerate() {
            let ext = match m.mime_type.as_str() {
                "image/png" => "png",
                "image/webp" => "webp",
                "image/gif" => "gif",
                "image/heic" => "heic",
                "image/heif" => "heif",
                "image/jpeg" => "jpg",
                _ => "img",
            };
            let path = format!("images/{id}-{}.{ext}", i + 1);
            zip.start_file(&path, opts).map_err(|_| WRITE)?;
            image(m, &mut client, &mut zip)?;
            let alt = if is_zh {
                format!("图片 {}", i + 1)
            } else {
                format!("Photo {}", i + 1)
            };
            markdown.push_str(&format!("\n![{alt}](../{path})\n"));
            attachments.push(json!({"id":m.id,"path":path,"mime_type":m.mime_type,"width":m.width,"height":m.height}));
        }
        let remote = match &entry.delivery {
            Delivery::Synced(f) => Some(
                json!({"id":f.id,"content_version":f.content_version,"revision":f.revision,"title":f.title,"tags":f.tags,"thread_id":f.thread_id,"spine_analysis_enabled":f.spine_analysis_enabled}),
            ),
            _ => None,
        };
        let path = format!("notes/{id}.md");
        zip.start_file(&path, opts).map_err(|_| WRITE)?;
        zip.write_all(markdown.as_bytes()).map_err(|_| WRITE)?;
        notes.push(json!({"local_id":id.to_string(),"created_ms":entry.created_ms,"input_type":entry.input_type,
            "text":entry.text,"markdown":path,"media":attachments,"remote":remote,
            "remote_deleted":entry.remote_deleted,"conflict":entry.conflict.as_ref().map(|c|json!({"text":c.text,"content_version":c.content_version}))}));
    }
    zip.start_file("records.json", opts).map_err(|_| WRITE)?;
    serde_json::to_writer_pretty(&mut zip, &json!({"version":1,"records":notes}))
        .map_err(|_| WRITE)?;
    zip.finish().map_err(|_| WRITE)?;
    file.as_file().sync_all().map_err(|_| WRITE)?;
    Ok(file)
}

#[derive(Clone, Copy)]
pub struct Export {
    pub busy: Signal<bool>,
    pub message: Signal<String>,
}
impl Export {
    pub fn new() -> Self {
        Self {
            busy: signal(false),
            message: signal(String::new()),
        }
    }
    pub fn start(self, state: Capture) {
        if self.busy.get_untracked() || state.privacy.locked.get_untracked() {
            return;
        }
        let Some(session) = state.session.get() else {
            return;
        };
        let generation = state.generation();
        self.busy.set(true);
        self.message.set(crate::i18n::tr("export.preparing"));
        state.owner.run(|| {
            spawn(async move {
                let result = async {
                    #[cfg(not(target_os = "ios"))]
                    let path = {
                        let name = chrono::Local::now()
                            .format("Murmur-%Y%m%d-%H%M%S.zip")
                            .to_string();
                        let Some(path) = nsh_core::element::pick_save_path(
                            nsh_core::file_dialog::SaveDialog::new().file_name(name),
                        )
                        .await
                        .map_err(|_| WRITE)?
                        else {
                            return Ok(String::new());
                        };
                        if path.exists() {
                            return Err("export.file_exists");
                        }
                        path
                    };
                    #[cfg(not(target_os = "ios"))]
                    let dir = path.parent().ok_or(WRITE)?.to_owned();
                    #[cfg(target_os = "ios")]
                    let dir = std::env::temp_dir();
                    if session.account_id().is_some() {
                        self.message.set(crate::i18n::tr("export.syncing_history"));
                        session
                            .sync_all()
                            .await
                            .map_err(|_| "export.history_incomplete")?;
                    }
                    let view = session.watch_timeline().snapshot();
                    let count = view.entries.len();
                    if view.closed
                        || view.storage_error
                        || (session.account_id().is_some() && !view.history_complete)
                    {
                        return Err("export.records_unavailable");
                    }
                    if count == 0 {
                        return Err("export.nothing_to_export");
                    }
                    self.message.set(crate::i18n::tr_args(
                        "export.exporting_count",
                        &[("count", &count)],
                    ));
                    let is_zh = crate::i18n::is_zh();
                    let file = blocking(move || build(view, &dir, is_zh))
                        .await
                        .map_err(|_| WRITE)??;
                    if state.generation() != generation || state.privacy.locked.get_untracked() {
                        return Err("export.cancelled");
                    }
                    #[cfg(not(target_os = "ios"))]
                    {
                        file.persist_noclobber(path).map_err(|_| WRITE)?;
                        Ok(crate::i18n::tr_args(
                            "export.done_count",
                            &[("count", &count)],
                        ))
                    }
                    #[cfg(target_os = "ios")]
                    {
                        share(file)?;
                        Ok(crate::i18n::tr("export.share_sheet_hint"))
                    }
                }
                .await;
                self.busy.set(false);
                self.message.set(if state.generation() == generation {
                    result.unwrap_or_else(crate::i18n::tr)
                } else {
                    String::new()
                });
            })
        });
    }
}

// UIKit owns the completion block while its sheet is visible. Keep the private
// temporary file alive through the handoff, including a cancelled share.
#[cfg(target_os = "ios")]
fn share(file: NamedTempFile) -> Result<()> {
    use objc2::{
        class, msg_send,
        rc::Retained,
        runtime::{AnyObject, Bool},
    };
    use objc2_core_foundation::CGRect;
    use std::ffi::CString;
    type Obj = *mut AnyObject;
    let path = CString::new(file.path().as_os_str().as_encoded_bytes()).map_err(|_| WRITE)?;
    let cleanup = std::sync::Mutex::new(Some(file));
    let done = block2::RcBlock::new(move |_: Obj, _: Bool, _: Obj, _: Obj| {
        drop(cleanup.lock().unwrap().take());
    });
    // Called on the window's UI thread. Present above any currently open sheet.
    unsafe {
        let app: Obj = msg_send![class!(UIApplication), sharedApplication];
        let windows: Obj = msg_send![app, windows];
        let count: usize = msg_send![windows, count];
        let mut presenter: Obj = std::ptr::null_mut();
        for i in 0..count {
            let window: Obj = msg_send![windows,objectAtIndex:i];
            let key: Bool = msg_send![window, isKeyWindow];
            if key.as_bool() {
                presenter = msg_send![window, rootViewController];
                break;
            }
        }
        if presenter.is_null() {
            return Err(WRITE);
        }
        loop {
            let next: Obj = msg_send![presenter, presentedViewController];
            if next.is_null() {
                break;
            }
            presenter = next;
        }
        let string: Obj = msg_send![class!(NSString),stringWithUTF8String:path.as_ptr()];
        let url: Obj = msg_send![class!(NSURL),fileURLWithPath:string];
        let items: Obj = msg_send![class!(NSArray),arrayWithObject:url];
        let sheet: Retained<AnyObject> = msg_send![msg_send![class!(UIActivityViewController),alloc],initWithActivityItems:items,applicationActivities:std::ptr::null_mut::<AnyObject>()];
        let _: () = msg_send![&*sheet,setCompletionWithItemsHandler:&*done];
        let pop: Obj = msg_send![&*sheet, popoverPresentationController];
        if !pop.is_null() {
            let view: Obj = msg_send![presenter, view];
            let bounds: CGRect = msg_send![view, bounds];
            let _: () = msg_send![pop,setSourceView:view];
            let _: () = msg_send![pop,setSourceRect:bounds];
        }
        let _: () = msg_send![presenter,presentViewController:&*sheet,animated:true,completion:std::ptr::null::<block2::Block<dyn Fn()>>()];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_attachment_aborts_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = Timeline::default();
        let item = murmur_core::Entry {
            local_id: murmur_core::Uuid::new_v4(),
            text: "note".to_string(),
            created_ms: 1,
            input_type: "image".into(),
            delivery: Delivery::Rejected,
            sync: murmur_core::SyncState::Local,
            remote_deleted: false,
            conflict: None,
            media: vec![MediaAttachment {
                local_path: Some(dir.path().join("missing").to_string_lossy().into_owned()),
                id: String::new(),
                url: String::new(),
                mime_type: "image/png".into(),
                width: None,
                height: None,
            }],
        };
        Arc::make_mut(&mut view.entries).push(Arc::new(item));
        assert_eq!(build(Arc::new(view), dir.path(), true).unwrap_err(), MEDIA);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
