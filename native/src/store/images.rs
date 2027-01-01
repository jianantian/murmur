use super::*;
use nsh_core::picker::PickedFile;
use std::{io::Read, path::PathBuf};

const LIMIT: usize = 15 << 20;

fn dropped(uri: String) -> Option<PickedFile> {
    let path = url::Url::parse(&uri).ok()?.to_file_path().ok()?;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(PickedFile::new("drop", "", bytes.into()))
}

fn persist(dir: PathBuf, files: Vec<PickedFile>) -> Vec<murmur_core::LocalImage> {
    let mut added = Vec::new();
    if files.is_empty() || std::fs::create_dir_all(&dir).is_err() {
        return added;
    }
    for file in files {
        let bytes = file.data.bytes();
        if bytes.is_empty() || bytes.len() > LIMIT {
            continue;
        }
        let Some(mime) = nsh_core::picker::sniff(bytes) else {
            continue;
        };
        let ext = match mime {
            "image/png" => "png",
            "image/webp" => "webp",
            "image/gif" => "gif",
            "image/heic" | "image/heif" => "heic",
            "image/jpeg" => "jpg",
            _ => continue,
        };
        let path = dir.join(format!("{}.{ext}", murmur_core::Uuid::new_v4()));
        if std::fs::write(&path, bytes).is_err() {
            let _ = std::fs::remove_file(path);
            continue;
        }
        added.push(murmur_core::LocalImage {
            local_path: path.to_string_lossy().into_owned(),
            mime_type: mime.to_owned(),
            width: (file.size.width.0 > 0).then_some(file.size.width.0 as u32),
            height: (file.size.height.0 > 0).then_some(file.size.height.0 as u32),
        });
    }
    added
}

impl Capture {
    pub fn image_busy(self) -> bool {
        !self.ready.get()
            || self.busy.get()
            || self.editor.saving.get()
            || self.editor.picking_images.get()
            || self.editor.draft_images.with(Vec::len) >= murmur_core::CaptureDraft::MAX_IMAGES
    }
    pub fn pick_draft_images(self) {
        self.import_images(|limit| async move {
            let mut req = nsh_core::picker::PickRequest::default();
            req.limit = limit as u32;
            req.max_dimension = Some(nsh_core::geometry::DevicePixels(2048));
            req.quality = Some(nsh_core::geometry::Percentage(0.85));
            let files = pick_images(req).await;
            (files.len(), files)
        });
    }
    pub fn drop_images(self, event: &FileDropEvent) {
        let files = event.files.clone();
        let paths = event.uris.clone();
        self.import_images(move |limit| async move {
            let count = (files.len() + paths.len()).max(1);
            let files = blocking(move || {
                files
                    .into_iter()
                    .chain(paths.into_iter().take(limit).filter_map(dropped))
                    .take(limit)
                    .collect()
            })
            .await
            .unwrap_or_default();
            (count, files)
        });
    }
    pub fn paste_image(self) {
        self.import_images(move |_| async move {
            let mut files = vec![];
            if let Some(image) = nsh_core::element::clipboard_image().await
                && let Ok(response) = nsh_core::element::fetch(image.url).await
            {
                files.push(PickedFile::new("clipboard", "", response.body.into()));
            }
            (1, files)
        });
    }
    fn import_images<F: Future<Output = (usize, Vec<PickedFile>)> + 'static>(
        self,
        read: impl FnOnce(usize) -> F + 'static,
    ) {
        if self.image_busy() {
            return;
        }
        let Some(dir) = capture_data_dir() else {
            return self.notify(None, "toast.image_dir_unavailable");
        };
        let remaining = murmur_core::CaptureDraft::MAX_IMAGES
            - self.editor.draft_images.with_untracked(Vec::len);
        let generation = self.generation();
        let version = self.editor.version(generation);
        self.editor.picking_images.set(true);
        self.owner.run(||spawn(async move{
            let (total,mut files)=read(remaining).await;
            files.truncate(remaining);
            let added=blocking(move ||persist(dir.join("media"),files)).await.unwrap_or_default();
            if !self.editor.finish_pick(version,self.generation()){
                for img in added {let _=std::fs::remove_file(img.local_path);}
                if generation==self.generation(){self.notify(None,"toast.draft_changed_readd_images");}
                return;
            }
            let rejected=total.saturating_sub(added.len());
            self.track("media_pick_end",serde_json::json!({"ok":!added.is_empty()||total==0,"picked_count":added.len(),"rejected_count":rejected}));
            if rejected>0{self.notify(None,"toast.images_limit_rejected");}
            if !added.is_empty(){
                self.editor.draft_images.update(|list|list.extend(added));
                self.editor.compose_open.set(true);
            }
        }));
    }
}
