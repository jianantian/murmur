//! Private, device-only drafts. Keys are empty for the composer, local IDs for edits.
use super::*;
use rusqlite::{Connection, params};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedDraft {
    pub content: CaptureDraft,
    pub base: Option<(String, Option<i64>)>,
    pub voice_hash: Option<u64>,
}

pub type Drafts = HashMap<String, SavedDraft>;

pub(crate) fn read(db: &Connection, owner: &str) -> Result<Drafts, Error> {
    let mut q = db.prepare("SELECT slot,payload FROM editor_drafts WHERE owner=?")?;
    let mut rows = q.query([owner])?;
    let mut drafts = Drafts::new();
    while let Some(row) = rows.next()? {
        let payload: String = row.get(1)?;
        drafts.insert(
            row.get(0)?,
            serde_json::from_str(&payload).map_err(|_| Error::Storage)?,
        );
    }
    Ok(drafts)
}

impl Session {
    pub async fn drafts(&self) -> Result<Drafts, Error> {
        self.update(|s| read(&s.db, &s.owner)).await
    }

    pub async fn save_draft(&self, slot: String, draft: Option<SavedDraft>) -> Result<(), Error> {
        self.update(move |s| {
            if let Some(draft) = draft {
                let payload = serde_json::to_string(&draft).map_err(|_| Error::Storage)?;
                s.db.execute(
                    "INSERT INTO editor_drafts(owner,slot,payload) VALUES (?,?,?)
                    ON CONFLICT(owner,slot) DO UPDATE SET payload=excluded.payload",
                    params![s.owner, slot, payload],
                )?;
            } else {
                s.db.execute(
                    "DELETE FROM editor_drafts WHERE owner=? AND slot=?",
                    params![s.owner, slot],
                )?;
            }
            Ok(())
        })
        .await
    }
}

pub(crate) fn composer(db: &Connection, owner: &str) -> Result<Option<CaptureDraft>, Error> {
    use rusqlite::OptionalExtension;
    let raw: Option<String> = db
        .query_row(
            "SELECT payload FROM editor_drafts WHERE owner=? AND slot=''",
            [owner],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|v| serde_json::from_str::<SavedDraft>(&v).ok())
        .map(|d| d.content))
}
