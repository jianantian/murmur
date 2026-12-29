//! Account-scoped recovery. Pending cloud moves keep their local snapshot until acknowledged.
use super::*;
use reqwest::Method;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

const TTL: u64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Afterthought {
    pub token: Uuid,
    pub text: String,
    pub deleted_ms: i64,
    pub images: i64,
}

pub(crate) fn install(db: &Connection) -> Result<(), Error> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS afterthoughts (
      token TEXT PRIMARY KEY, owner TEXT NOT NULL, original TEXT UNIQUE NOT NULL,
      deleted_ms INTEGER NOT NULL, created_ms INTEGER NOT NULL, input_type TEXT NOT NULL, draft TEXT NOT NULL);
      CREATE INDEX IF NOT EXISTS trash_owner ON afterthoughts(owner,deleted_ms);
      CREATE TRIGGER IF NOT EXISTS cancel_archive AFTER UPDATE OF mutation ON captures
        WHEN OLD.mutation='delete' AND NEW.mutation IS NOT 'delete' BEGIN
        DELETE FROM afterthoughts WHERE original=OLD.local_id;
      END;
      CREATE TABLE IF NOT EXISTS pending_restores (
        original TEXT PRIMARY KEY, token TEXT NOT NULL);
      CREATE TRIGGER IF NOT EXISTS finish_restore AFTER UPDATE OF mutation ON captures
        WHEN NEW.mutation IS NOT 'edit' BEGIN
        DELETE FROM pending_restores WHERE original=OLD.local_id;
      END;
      CREATE TRIGGER IF NOT EXISTS remove_restore AFTER DELETE ON captures BEGIN
        DELETE FROM pending_restores WHERE original=OLD.local_id;
      END;
      CREATE TABLE IF NOT EXISTS editor_drafts(owner TEXT NOT NULL, slot TEXT NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(owner,slot));")?;
    expire(db)
}

fn expire(db: &Connection) -> Result<(), Error> {
    db.execute(
        "DELETE FROM afterthoughts WHERE deleted_ms<=? AND NOT EXISTS
     (SELECT 1 FROM captures WHERE local_id=original AND mutation='delete')",
        [now_ms().saturating_sub(TTL) as i64],
    )?;
    Ok(())
}

pub(crate) fn archive(tx: &Transaction, owner: &str, id: Uuid, token: Uuid) -> Result<(), Error> {
    let draft = CaptureDraft {
        text: tx.query_row(
            "SELECT content FROM captures WHERE local_id=? AND owner=?",
            params![id.to_string(), owner],
            |r| r.get(0),
        )?,
        images: store::media_rows(tx, id)?
            .into_iter()
            .map(|m| LocalImage {
                local_path: m.local_path,
                mime_type: m.mime_type,
                width: m.width,
                height: m.height,
            })
            .collect(),
        voice_session_ids: store::voice_sessions(tx, id)?,
    };
    tx.execute("INSERT INTO afterthoughts SELECT ?,owner,local_id,?,created_ms,input_type,? FROM captures WHERE owner=? AND local_id=?",
        params![token.to_string(),now_ms() as i64,serde_json::to_string(&draft).map_err(|_|Error::Storage)?,owner,id.to_string()])?;
    Ok(())
}

// Undo supersedes the queued move. An in-flight move may already have committed
// without a receipt, so keep its token across restarts until GET resolves it.
fn undo_move(tx: &Transaction, owner: &str, original: &str, token: Uuid) -> Result<(), Error> {
    let n = tx.execute(
        "UPDATE captures SET mutation='edit', mutation_seq=mutation_seq+1,
         mutation_attempts=0, mutation_due=0, stale=0,
         delivery=CASE WHEN server_id IS NULL THEN delivery
             ELSE json_remove(delivery,'$.Synced.content_version') END
         WHERE local_id=? AND owner=? AND mutation='delete'",
        params![original, owner],
    )?;
    if n != 1 {
        return Err(Error::NotRetryable);
    }
    tx.execute(
        "INSERT INTO pending_restores(original,token)
         SELECT local_id,? FROM captures WHERE local_id=? AND server_id IS NOT NULL",
        params![token.to_string(), original],
    )?;
    Ok(())
}

impl Session {
    pub async fn local_afterthoughts(&self) -> Result<Vec<Afterthought>, Error> {
        self.update(|s|{
            expire(&s.db)?;
            cleanup::drain(&s.db);
            let mut q=s.db.prepare("SELECT token,substr(json_extract(draft,'$.text'),1,180),deleted_ms,json_array_length(draft,'$.images')
                FROM afterthoughts WHERE owner=? AND deleted_ms>? ORDER BY deleted_ms DESC")?;
            let mut rows=q.query(params![s.owner,now_ms().saturating_sub(TTL) as i64])?;
            let mut list=Vec::new();
            while let Some(row)=rows.next()?{
                list.push(Afterthought{token:row.get::<_,String>(0)?.parse().map_err(|_|Error::Storage)?,text:row.get(1)?,deleted_ms:row.get(2)?,images:row.get(3)?});
            }
            Ok(list)
        }).await
    }

    pub async fn cloud_afterthoughts(&self) -> Result<Vec<Afterthought>, Error> {
        self.request(library::Request::get(&["afterthoughts"]))
            .await
    }

    pub async fn recover(&self, token: Uuid) -> Result<(), Error> {
        self.dispose(token, true).await
    }
    pub async fn purge(&self, token: Uuid) -> Result<(), Error> {
        self.dispose(token, false).await
    }

    async fn dispose(&self, token: Uuid, restore: bool) -> Result<(), Error> {
        let local=self.update(move |s|{
            expire(&s.db)?;
            let item:Option<(String,String,i64,String,bool)>=s.db.query_row(
                "SELECT original,draft,created_ms,input_type,EXISTS(SELECT 1 FROM captures WHERE local_id=original)
                 FROM afterthoughts WHERE owner=? AND token=?",params![s.owner,token.to_string()],
                |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
            let Some((original,json,created,kind,pending))=item else {return Ok(false)};
            if pending {
                if !restore {return Err(Error::NotRetryable);}
                s.write(|tx,owner| undo_move(tx,owner,&original,token))?;
                return Ok(true);
            }
            s.write(|tx,owner|{
                if restore {
                    let draft:CaptureDraft=serde_json::from_str(&json).map_err(|_|Error::Storage)?;
                    let id=original.parse().map_err(|_|Error::Storage)?;
                    store::insert_draft(tx,owner,id,&draft)?;
                    tx.execute("UPDATE captures SET created_ms=?,input_type=? WHERE local_id=?",params![created,kind,original])?;
                }
                tx.execute("DELETE FROM afterthoughts WHERE owner=? AND token=?",params![owner,token.to_string()])?;
                Ok(())
            })?;
            Ok(true)
        }).await?;
        if local {
            return Ok(());
        }
        if self.account_id().is_none() {
            return Err(Error::NotRetryable);
        }
        let path = ["afterthoughts", &token.to_string()];
        if restore {
            let item: PageItem = self
                .request(library::Request::new(Method::POST, &path, None))
                .await?;
            self.update(move |s| {
                let id = item.fragment.id.clone();
                s.write(|tx, owner| store::merge_snapshot(tx, owner, item, false))?;
                s.cache_changed(&id);
                Ok(())
            })
            .await
        } else {
            self.request(library::Request::new(Method::DELETE, &path, None))
                .await
        }
    }
}
