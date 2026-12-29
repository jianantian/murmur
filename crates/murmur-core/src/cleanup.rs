//! Keep file disposal durable across local deletes, remote receipts and page eviction.
use crate::Error;
use rusqlite::Connection;
use std::{fs, io, path::Path};

pub(crate) fn install(db: &Connection) -> Result<(), Error> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS media_unlink (path TEXT PRIMARY KEY NOT NULL);
         CREATE INDEX IF NOT EXISTS capture_media_path ON capture_media(local_path);
         CREATE TRIGGER IF NOT EXISTS capture_cleanup AFTER DELETE ON captures BEGIN
             INSERT OR IGNORE INTO media_unlink(path)
                 SELECT local_path FROM capture_media WHERE local_id=OLD.local_id AND local_path<>'';
             DELETE FROM capture_media WHERE local_id=OLD.local_id;
             DELETE FROM capture_voice_sessions WHERE local_id=OLD.local_id;
         END;",
    )?;
    Ok(())
}

// Called under the client's SQLite lock after commit. A failed cleanup leaves
// the queue intact and cannot turn an already committed edit into a failure.
pub(crate) fn drain(db: &Connection) {
    if !db.is_autocommit() {
        return;
    }
    let Some(dir) = db.path().and_then(|p| Path::new(p).parent()) else {
        return;
    };
    let Ok(mut stmt) = db.prepare_cached(
        "SELECT path FROM media_unlink
         WHERE NOT EXISTS (SELECT 1 FROM capture_media WHERE local_path=media_unlink.path)
         AND NOT EXISTS (SELECT 1 FROM afterthoughts,json_each(draft,'$.images') AS image
           WHERE json_extract(image.value,'$.local_path')=media_unlink.path)",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return;
    };
    let paths: Vec<_> = rows.flatten().collect();
    if paths.is_empty() {
        return;
    }
    let Ok(base) = dir.canonicalize() else {
        return;
    };
    let media = base.join("media");
    for path in paths {
        match unlink(&media, Path::new(&path)) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(_) => continue,
        }
        let _ = db.execute("DELETE FROM media_unlink WHERE path=?", [path]);
    }
}

fn unlink(media: &Path, path: &Path) -> io::Result<()> {
    // Native stores flat files under the database's media directory. Resolve the
    // parent only, so a final symlink can never cause its target to be unlinked.
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && parent.canonicalize()? == media
    {
        fs::remove_file(media.join(name))?;
    }
    Ok(())
}
