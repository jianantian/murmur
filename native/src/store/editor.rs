use super::*;

#[derive(Clone, Copy)]
pub struct Editor {
    revision: Stored<u64>,
    pub draft: Signal<String>,
    pub draft_voice_sessions: Signal<Vec<String>>,
    pub draft_voice_hash: Stored<Option<u64>>,
    pub draft_images: Signal<Vec<murmur_core::LocalImage>>,
    pub picking_images: Signal<bool>,
    pub saving: Signal<bool>,
    pub composing: Signal<bool>,
    pub failed: Signal<bool>,
    pub field: ElementRef,
    pub continuous: Signal<bool>,
    pub compose_open: Signal<bool>,
}

impl Editor {
    pub(super) fn new() -> Self {
        Self {
            revision: stored(0),
            draft: signal(String::new()),
            draft_voice_sessions: signal(Vec::new()),
            draft_voice_hash: stored(None),
            draft_images: signal(Vec::new()),
            picking_images: signal(false),
            saving: signal(false),
            composing: signal(false),
            failed: signal(false),
            field: element_ref(),
            continuous: signal(data_dir().is_some_and(|p| p.join("continuous").exists())),
            compose_open: signal(false),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct DraftVersion {
    generation: u64,
    revision: u64,
}

impl Editor {
    pub fn toggle_continuous(self) {
        let enabled = !self.continuous.get_untracked();
        self.continuous.set(enabled);
        if let Some(dir) = data_dir() {
            let path = dir.join("continuous");
            let _ = if enabled {
                std::fs::write(path, b"1")
            } else {
                std::fs::remove_file(path)
            };
        }
    }
    pub fn has_draft(self) -> bool {
        self.draft.with(|s| !s.is_empty())
            || self.draft_images.with(|v| !v.is_empty())
            || self.picking_images.get()
    }

    pub fn set_text(self, text: String) {
        if self.draft.with_untracked(|old| old == &text) {
            return;
        }
        self.revision.replace(self.revision.get() + 1);
        self.draft.set(text);
    }

    pub(super) fn version(self, generation: u64) -> DraftVersion {
        DraftVersion {
            generation,
            revision: self.revision.get(),
        }
    }

    pub(super) fn invalidate(self) {
        self.picking_images.set(false);
        self.saving.set(false);
        self.failed.set(false);
    }

    pub(super) fn reset(self) {
        self.invalidate();

        self.set_text(String::new());
        self.draft_voice_sessions.set(Vec::new());
        self.draft_voice_hash.replace(None);
        self.draft_images.set(Vec::new());
        self.composing.set(false);
        self.compose_open.set(false);
    }

    pub(super) fn finish_pick(self, version: DraftVersion, generation: u64) -> bool {
        if version.generation != generation {
            return false;
        }
        self.picking_images.set(false);
        self.revision.get() == version.revision
    }

    pub(super) fn finish_save(
        self,
        version: DraftVersion,
        generation: u64,
        success: bool,
        submitted: &[murmur_core::LocalImage],
    ) -> bool {
        if version.generation != generation {
            return false;
        }
        self.saving.set(false);
        if !success {
            self.failed.set(true);
            return false;
        }
        // Only the submitted files now belong to the saved record.
        self.draft_images
            .update(|images| images.retain(|img| !submitted.contains(img)));
        if self.composing.get_untracked() || self.revision.get() != version.revision {
            return false;
        }
        self.draft.set(String::new());
        self.draft_voice_sessions.set(Vec::new());
        self.draft_voice_hash.replace(None);
        if self.picking_images.get_untracked() || !self.draft_images.with_untracked(Vec::is_empty) {
            return false;
        }
        if !self.continuous.get_untracked() {
            self.compose_open.set(false);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    fn image(path: &str) -> murmur_core::LocalImage {
        murmur_core::LocalImage {
            local_path: path.into(),
            mime_type: "image/png".into(),
            width: None,
            height: None,
        }
    }

    #[component]
    fn DelayedSave() -> impl IntoElement {
        let editor = Editor::new();
        editor.set_text("旧文字".into());
        editor.compose_open.set(true);
        editor.draft_images.set(vec![image("已提交")]);
        let submitted = editor.draft_images.get_untracked();
        let version = editor.version(1);
        editor.saving.set(true);
        editor.set_text("新文字".into());
        editor
            .draft_images
            .update(|images| images.push(image("新图片")));
        editor.finish_save(version, 1, true, &submitted);
        text(move || {
            format!(
                "{} {} {}",
                editor.compose_open.get(),
                editor.draft.get(),
                editor.draft_images.with(|images| images
                    .iter()
                    .map(|i| i.local_path.clone())
                    .collect::<Vec<_>>()
                    .join(","))
            )
        })
    }

    #[test]
    fn late_save_preserves_new_text_and_only_new_images() -> Result<(), String> {
        let mut app = Headless::start(EngineConfig::new(Root::of::<DelayedSave>())).unwrap();
        app.wait_for("true 新文字 新图片")?;
        Ok(())
    }

    #[component]
    fn ReboundEditor() -> impl IntoElement {
        let editor = Editor::new();
        editor.set_text("旧账号".into());
        let old = editor.version(1);
        editor.reset();
        editor.set_text("新账号".into());
        editor.picking_images.set(true);
        editor.saving.set(true);
        if editor.finish_pick(old, 2) {
            editor.set_text("旧图片".into());
        }
        editor.finish_save(old, 2, false, &[]);
        text(move || {
            format!(
                "{} {} {} {}",
                editor.draft.get(),
                editor.saving.get(),
                editor.picking_images.get(),
                editor.failed.get()
            )
        })
    }

    #[test]
    fn old_picker_and_save_cannot_modify_new_account() -> Result<(), String> {
        let mut app = Headless::start(EngineConfig::new(Root::of::<ReboundEditor>())).unwrap();
        app.wait_for("新账号 true true false")?;
        Ok(())
    }
}
