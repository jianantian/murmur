//! Window-owned snapshots survive navigation. One ordered writer avoids stale saves.
use super::*;
use murmur_core::{CaptureDraft, Drafts, SavedDraft};

type DraftWrite = (Capture, u64, Session, String, Option<SavedDraft>);

enum Write {
    Draft(Box<DraftWrite>),
    Flush(tokio::sync::oneshot::Sender<()>),
}

#[derive(Clone, Copy)]
pub struct Journal {
    drafts: Stored<Drafts>,
    tx: Stored<mpsc::UnboundedSender<Write>>,
}
impl Journal {
    pub(super) fn new() -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Write>();
        spawn(async move {
            while let Some(job) = rx.recv().await {
                let (state, generation, session, key, value) = match job {
                    Write::Flush(done) => {
                        let _ = done.send(());
                        continue;
                    }
                    Write::Draft(payload) => *payload,
                };
                if let Err(murmur_core::Error::Storage) = session.save_draft(key, value).await
                    && state.generation() == generation
                {
                    state.notify(None, "toast.draft_not_saved");
                }
            }
        });
        Self {
            drafts: stored(Drafts::new()),
            tx: stored(tx),
        }
    }
    pub async fn flush(self) {
        let (done, wait) = tokio::sync::oneshot::channel();
        if self.tx.get().send(Write::Flush(done)).is_ok() {
            let _ = wait.await;
        }
    }
    pub(super) fn reset(self) {
        self.drafts.replace(Drafts::new());
    }
    pub fn get(self, key: &str) -> Option<SavedDraft> {
        self.drafts.with(|d| d.get(key).cloned())
    }
    pub fn put(self, state: Capture, key: String, value: Option<SavedDraft>) {
        let Some(session) = state.session.get() else {
            return;
        };
        if self.get(&key) == value {
            return;
        }
        self.drafts.with(|d| {
            if let Some(v) = value.clone() {
                d.insert(key.clone(), v);
            } else {
                d.remove(&key);
            }
        });
        let _ = self.tx.get().send(Write::Draft(Box::new((
            state,
            state.generation(),
            session,
            key,
            value,
        ))));
    }
    pub(super) fn watch(self, state: Capture) {
        effect(move || {
            if !state.ready.get() || state.busy.get() || state.editor.composing.get() {
                return;
            }
            let editor = state.editor;
            let content = CaptureDraft {
                text: editor.draft.get(),
                images: editor.draft_images.get(),
                voice_session_ids: editor.draft_voice_sessions.get(),
            };
            let draft =
                (!content.text.is_empty() || !content.images.is_empty()).then(|| SavedDraft {
                    content,
                    base: None,
                    voice_hash: editor.draft_voice_hash.get(),
                });
            self.put(state, String::new(), draft);
        });
    }
    pub(super) async fn load(self, state: Capture, session: &Session) {
        match session.drafts().await {
            Ok(drafts) => {
                self.drafts.replace(drafts);
                if let Some(saved) = self.get("")
                    && !state.editor.has_draft()
                {
                    let e = state.editor;
                    e.set_text(saved.content.text);
                    e.draft_images.set(saved.content.images);
                    e.draft_voice_sessions.set(saved.content.voice_session_ids);
                    e.draft_voice_hash.replace(saved.voice_hash);
                }
            }
            Err(_) => state.notice.set("error.draft_restore_failed"),
        }
    }
}
