//! Media image upload, presigned read, and fragment attachment binding (`fragment_media`).
use super::*;
use axum::extract::Multipart;
use std::sync::Mutex;
use std::time::Instant;

pub(crate) const MAX_IMAGE_BYTES: usize = 15 << 20;
pub(crate) const MAX_FRAGMENT_IMAGES: usize = 9;
const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_MAX_ENTRIES: usize = 64;
const CACHE_MAX_ENTRY_BYTES: usize = 8 << 20;
const CACHE_MAX_TOTAL_BYTES: usize = 64 << 20;

/// Short-lived bounded in-memory cache of `(mime_type, base64)` populated on `POST /media/images`
/// so immediate `POST /fragments` LLM enrichment avoids a redundant COS GET round-trip.
#[derive(Default)]
pub(crate) struct ImageBase64Cache {
    entries: Mutex<HashMap<String, (String, String, Instant)>>,
}

impl ImageBase64Cache {
    pub(crate) fn insert(&self, media_id: String, mime_type: String, b64: String) {
        if b64.len() > CACHE_MAX_ENTRY_BYTES {
            return;
        }
        let Ok(mut map) = self.entries.lock() else {
            return;
        };
        let now = Instant::now();
        map.retain(|_, (_, _, at)| now.duration_since(*at) < CACHE_TTL);
        let mut total_bytes: usize = map.values().map(|(_, data, _)| data.len()).sum();
        while map.len() >= CACHE_MAX_ENTRIES || total_bytes + b64.len() > CACHE_MAX_TOTAL_BYTES {
            let Some(oldest) = map
                .iter()
                .min_by_key(|(_, (_, _, at))| *at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some((_, data, _)) = map.remove(&oldest) {
                total_bytes = total_bytes.saturating_sub(data.len());
            }
        }
        map.insert(media_id, (mime_type, b64, now));
    }

    pub(crate) fn remove(&self, media_id: &str) {
        if let Ok(mut map) = self.entries.lock() {
            map.remove(media_id);
        }
    }

    pub(crate) fn get(&self, media_id: &str) -> Option<(String, String)> {
        let Ok(mut map) = self.entries.lock() else {
            return None;
        };
        let now = Instant::now();
        let entry = map.get(media_id)?;
        if now.duration_since(entry.2) >= CACHE_TTL {
            map.remove(media_id);
            return None;
        }
        Some((entry.0.clone(), entry.1.clone()))
    }
}

pub fn routes() -> Router<App> {
    Router::new()
        .route(
            "/media/images",
            post(upload_image).layer(DefaultBodyLimit::max(16 << 20)),
        )
        .route("/media/{id}", get(fetch_media))
}

fn sniff_image(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(("image/png", "png"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return Some(("image/gif", "gif"));
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if matches!(brand, b"heic" | b"heix" | b"hevc" | b"mif1" | b"msf1") {
            return Some(("image/heic", "heic"));
        }
    }
    None
}

async fn upload_image(
    State(app): State<App>,
    Extension(Account(account_id)): User,
    form: std::result::Result<Multipart, axum::extract::multipart::MultipartRejection>,
) -> Result<Response> {
    let Some(storage) = app.storage.clone() else {
        return Err(detail(503, "Media storage unavailable"));
    };
    let missing = || {
        issue(
            "body",
            "file",
            "missing",
            "Field required",
            V::Null,
            V::Null,
        )
    };
    let mut form = form.map_err(|_| missing())?;
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut width: Option<i32> = None;
    let mut height: Option<i32> = None;

    while let Some(mut field) = form.next_field().await.map_err(|_| invalid())? {
        match field.name() {
            Some("file") => {
                let mut buf = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(|_| invalid())? {
                    if buf.len() + chunk.len() > MAX_IMAGE_BYTES {
                        return Err(detail(413, "Image file is too large"));
                    }
                    buf.extend_from_slice(&chunk);
                }
                if buf.is_empty() {
                    return Err(detail(400, "Empty image file"));
                }
                file_bytes = Some(buf);
            }
            Some("width") => {
                if let Ok(text) = field.text().await {
                    width = text.trim().parse::<i32>().ok().filter(|&v| v > 0);
                }
            }
            Some("height") => {
                if let Ok(text) = field.text().await {
                    height = text.trim().parse::<i32>().ok().filter(|&v| v > 0);
                }
            }
            _ => (),
        }
    }

    let bytes = file_bytes.ok_or_else(missing)?;
    let (mime_type, ext) =
        sniff_image(&bytes).ok_or_else(|| detail(415, "Unsupported image format"))?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let size_bytes = bytes.len() as i64;
    let media_id = id();
    let object_key = storage.object_key("img", &account_id, &media_id, ext);
    let cached_b64 = {
        use base64::{Engine, engine::general_purpose::STANDARD};
        STANDARD.encode(&bytes)
    };

    // Reserve cleanup before PUT so cancellation or a crash cannot lose the key.
    sqlx::query("INSERT INTO media_cleanup(object_key, uploading, retry_at) VALUES ($1, true, now() + interval '1 hour')")
        .bind(&object_key).execute(&app.db).await?;
    let result = async {
        storage
            .put_object(&object_key, bytes, mime_type)
            .await
            .map_err(|err| {
                tracing::error!(media_id = %media_id, error = %err, "media_image_upload_failed");
                detail(502, "Failed to store image")
            })?;
        app.write(&account_id, async |db| {
            // A worker that already claimed an expired upload owns the key permanently.
            sqlx::query(
                "DELETE FROM media_cleanup WHERE object_key=$1 AND uploading RETURNING object_key",
            )
            .bind(&object_key)
            .fetch_one(&mut *db)
            .await?;
            sqlx::query(
                "INSERT INTO fragment_media (
                id, account_id, fragment_id, kind, object_key, mime_type,
                size_bytes, sha256, width, height, sort_order, created_at
            ) VALUES ($1, $2, NULL, 'image', $3, $4, $5, $6, $7, $8, 0, $9)",
            )
            .bind(&media_id)
            .bind(&account_id)
            .bind(&object_key)
            .bind(mime_type)
            .bind(size_bytes)
            .bind(&digest)
            .bind(width)
            .bind(height)
            .bind(Utc::now())
            .execute(&mut *db)
            .await?;
            Ok(())
        })
        .await
    }
    .await;
    if let Err(err) = result {
        // A lost COMMIT acknowledgement can also report an error. Only a surviving
        // reservation may be cleaned up.
        if let Err(e) = sqlx::query("UPDATE media_cleanup SET uploading=false, retry_at=now() WHERE object_key=$1 AND uploading")
            .bind(&object_key).execute(&app.db).await {
            tracing::warn!(error = %e, "media_cleanup_reschedule_failed");
        }
        return Err(err);
    }
    app.image_cache
        .insert(media_id.clone(), mime_type.to_owned(), cached_b64);

    let url = storage.presigned_get(&object_key);
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": media_id,
            "url": url,
            "mime_type": mime_type,
            "size_bytes": size_bytes,
            "width": width,
            "height": height,
        })),
    )
        .into_response())
}

async fn fetch_media(
    State(app): State<App>,
    Extension(Account(account_id)): User,
    Path(media_id): Path<String>,
) -> Result<Response> {
    let Some(storage) = app.storage.as_ref() else {
        return Err(detail(503, "Media storage unavailable"));
    };
    let object_key: Option<String> = app
        .db(async |db| {
            Ok(sqlx::query_scalar(
                "SELECT object_key FROM fragment_media WHERE id = $1 AND account_id = $2",
            )
            .bind(&media_id)
            .bind(&account_id)
            .fetch_optional(&mut *db)
            .await?)
        })
        .await?;
    let Some(object_key) = object_key else {
        return Err(detail(404, "Media not found"));
    };
    let url = storage.presigned_get(&object_key);
    Ok((StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, url)]).into_response())
}

pub(crate) async fn bind_to_fragment(
    db: &mut PgConnection,
    account_id: &str,
    fragment_id: &str,
    media_ids: &[String],
) -> Result<()> {
    let mut unique: Vec<&str> = Vec::with_capacity(media_ids.len());
    for raw in media_ids {
        let id = raw.trim();
        if !id.is_empty() && !unique.contains(&id) {
            unique.push(id);
        }
    }
    if unique.len() > MAX_FRAGMENT_IMAGES {
        return Err(detail(422, "Too many images attached to one fragment"));
    }
    for (idx, media_id) in unique.into_iter().enumerate() {
        let updated = sqlx::query(
            "UPDATE fragment_media
             SET fragment_id = $1, sort_order = $2
             WHERE id = $3 AND account_id = $4 AND (fragment_id IS NULL OR fragment_id = $1)",
        )
        .bind(fragment_id)
        .bind(idx as i32)
        .bind(media_id)
        .bind(account_id)
        .execute(&mut *db)
        .await?
        .rows_affected();
        if updated != 1 {
            return Err(detail(422, "Invalid or unavailable media attachment"));
        }
    }
    Ok(())
}

/// Attaches presigned `media` arrays to one or more fragment JSON objects in a single batch query.
pub(crate) async fn attach_to_fragments(
    app: &App,
    db: &mut PgConnection,
    account_id: &str,
    items: &mut [V],
) -> Result<()> {
    let ids: Vec<String> = items
        .iter()
        .filter_map(|v| v["id"].as_str().map(str::to_owned))
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    type MediaRow = (String, String, String, String, Option<i32>, Option<i32>);
    let rows: Vec<MediaRow> = sqlx::query_as(
        "SELECT id, fragment_id, object_key, mime_type, width, height
         FROM fragment_media
         WHERE account_id = $1 AND fragment_id = ANY($2) AND kind = 'image'
         ORDER BY sort_order ASC, created_at ASC",
    )
    .bind(account_id)
    .bind(&ids)
    .fetch_all(&mut *db)
    .await?;

    let mut by_fragment: HashMap<String, Vec<V>> = HashMap::new();
    for (id, fragment_id, object_key, mime_type, width, height) in rows {
        let url = app
            .storage
            .as_ref()
            .map(|s| s.presigned_get(&object_key))
            .unwrap_or_else(|| format!("/api/v1/media/{id}"));
        by_fragment.entry(fragment_id).or_default().push(json!({
            "id": id,
            "url": url,
            "mime_type": mime_type,
            "width": width,
            "height": height,
        }));
    }

    for item in items {
        let fid = item["id"].as_str().unwrap_or_default();
        let media = by_fragment.remove(fid).unwrap_or_default();
        if let Some(obj) = item.as_object_mut() {
            obj.insert("media".into(), V::Array(media));
        }
    }
    Ok(())
}

/// Loads `(mime_type, base64_data)` pairs for multimodal LLM prompts:
/// hits the short-lived upload cache first (zero COS GET), falling back to COS origin read on miss.
pub(crate) async fn load_base64_for_fragment(
    app: &App,
    account_id: &str,
    fragment_id: &str,
) -> Result<Vec<(String, String)>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let rows: Vec<(String, String, String)> = app
        .db(async |db| {
            Ok(sqlx::query_as(
                "SELECT id, object_key, mime_type
                 FROM fragment_media
                 WHERE account_id = $1 AND fragment_id = $2 AND kind = 'image'
                 ORDER BY sort_order ASC, created_at ASC
                 LIMIT 9",
            )
            .bind(account_id)
            .bind(fragment_id)
            .fetch_all(&mut *db)
            .await?)
        })
        .await?;
    let mut encoded = Vec::with_capacity(rows.len());
    for (media_id, key, mime_type) in rows {
        if let Some(hit) = app.image_cache.get(&media_id) {
            encoded.push(hit);
            continue;
        }
        let Some(storage) = app.storage.as_ref() else {
            continue;
        };
        match storage.get_object(&key).await {
            Ok(bytes) if !bytes.is_empty() => {
                let b64 = STANDARD.encode(bytes);
                app.image_cache
                    .insert(media_id, mime_type.clone(), b64.clone());
                encoded.push((mime_type, b64));
            }
            Ok(_) => (),
            Err(err) => {
                tracing::warn!(object_key = %key, error = %err, "media_base64_origin_read_failed");
            }
        }
    }
    Ok(encoded)
}

pub(crate) async fn delete_for_fragment(
    db: &mut PgConnection,
    account_id: &str,
    fragment_id: &str,
) -> Result<Vec<String>> {
    let ids = sqlx::query_scalar(
        "WITH removed AS (
            DELETE FROM fragment_media WHERE account_id=$1 AND fragment_id=$2
            RETURNING id, object_key
         ), queued AS (
            INSERT INTO media_cleanup(object_key) SELECT object_key FROM removed
         )
         SELECT id FROM removed",
    )
    .bind(account_id)
    .bind(fragment_id)
    .fetch_all(db)
    .await?;
    Ok(ids)
}

pub(crate) async fn cleanup_loop(pool: sqlx::PgPool, storage: storage::MediaStorage) {
    loop {
        if let Err(err) = cleanup_batch(&pool, &storage).await {
            tracing::warn!(error = %err, "media_cleanup_failed");
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

pub(crate) async fn cleanup_batch(
    pool: &sqlx::PgPool,
    storage: &storage::MediaStorage,
) -> sqlx::Result<()> {
    // Claim in a single statement, without holding a connection across object storage I/O.
    let keys: Vec<String> = sqlx::query_scalar(
        "UPDATE media_cleanup SET uploading=false, retry_at=now() + interval '5 minutes'
         WHERE object_key IN (
             SELECT object_key FROM media_cleanup WHERE retry_at <= now()
             ORDER BY retry_at LIMIT 64 FOR UPDATE SKIP LOCKED
         ) RETURNING object_key",
    )
    .fetch_all(pool)
    .await?;
    for key in keys {
        if let Err(err) = storage.delete_object(&key).await {
            tracing::warn!(object_key = %key, error = %err, "media_cleanup_delete_failed");
            continue;
        }
        sqlx::query("DELETE FROM media_cleanup WHERE object_key=$1")
            .bind(key)
            .execute(pool)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_recognizes_common_image_magic_bytes() {
        assert_eq!(
            sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(("image/jpeg", "jpg"))
        );
        assert_eq!(
            sniff_image(b"\x89PNG\r\n\x1a\n0000"),
            Some(("image/png", "png"))
        );
        assert_eq!(sniff_image(b"RIFF1234WEBP"), Some(("image/webp", "webp")));
        assert_eq!(sniff_image(b"GIF89a"), Some(("image/gif", "gif")));
        assert_eq!(sniff_image(b"not an image"), None);
    }
}
