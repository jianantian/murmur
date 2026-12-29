//! Unified object storage for Murmur media (notes images & ASR audio backflow),
//! powered by `orchest-storage` (Tencent COS / Aliyun OSS).
use chrono::Utc;
use orchest_storage::{
    ObjectStore, ObjectStoreConfig, ObjectStoreDialect, ObjectStoreError, create_object_store,
};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub(crate) struct MediaStorage {
    store: Arc<dyn ObjectStore>,
    presign_ttl: Duration,
    key_prefix: String,
}

impl MediaStorage {
    /// Builds object storage from environment variables. Returns `None` when
    /// `MEDIA_STORAGE_BUCKET` is unset so local development without COS still runs.
    pub(crate) fn from_env() -> Result<Option<Self>, ObjectStoreError> {
        let bucket = super::env("MEDIA_STORAGE_BUCKET", "");
        if bucket.is_empty() {
            return Ok(None);
        }
        let dialect_raw = super::env("MEDIA_STORAGE_DIALECT", "cos").to_lowercase();
        let dialect = match dialect_raw.as_str() {
            "cos" | "tencent" | "tencent_cos" => ObjectStoreDialect::TencentCos,
            "oss" | "aliyun" | "aliyun_oss" => ObjectStoreDialect::AliyunOss,
            other => return Err(ObjectStoreError::UnsupportedDialect(other.to_owned())),
        };
        let endpoint = super::env("MEDIA_STORAGE_ENDPOINT", "");
        let access_key_id = super::env("MEDIA_STORAGE_ACCESS_KEY_ID", "");
        let access_key_secret = super::env("MEDIA_STORAGE_ACCESS_KEY_SECRET", "");
        let public_base = {
            let configured = super::env("MEDIA_STORAGE_PUBLIC_BASE", "");
            if !configured.is_empty() {
                configured
            } else {
                match dialect {
                    ObjectStoreDialect::TencentCos => {
                        format!("https://{bucket}.cos.{endpoint}.myqcloud.com")
                    }
                    ObjectStoreDialect::AliyunOss => format!("https://{bucket}.{endpoint}"),
                    _ => String::new(),
                }
            }
        };
        let presign_ttl = Duration::from_secs(
            super::number("MEDIA_PRESIGN_TTL_SECONDS", 900).clamp(60, 86_400) as u64,
        );
        let key_prefix = normalize_prefix(&super::env("MEDIA_STORAGE_PREFIX", ""));
        let store = create_object_store(ObjectStoreConfig {
            dialect,
            access_key_id,
            access_key_secret,
            bucket,
            endpoint,
            public_base,
        })?;
        Ok(Some(Self {
            store,
            presign_ttl,
            key_prefix,
        }))
    }

    #[cfg(test)]
    pub(crate) fn with_store(store: Arc<dyn ObjectStore>) -> Self {
        Self {
            store,
            presign_ttl: Duration::from_secs(900),
            key_prefix: String::new(),
        }
    }

    /// Generates an immutable, partition-friendly key:
    /// `[{MEDIA_STORAGE_PREFIX}/]{kind}/{account_id}/{YYYY}/{MM}/{id}.{ext}`
    pub(crate) fn object_key(&self, kind: &str, account_id: &str, id: &str, ext: &str) -> String {
        let now = Utc::now();
        let safe_account: String = account_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let base = format!(
            "{kind}/{safe_account}/{}/{}/{id}.{ext}",
            now.format("%Y"),
            now.format("%m"),
        );
        if self.key_prefix.is_empty() {
            base
        } else {
            format!("{}/{base}", self.key_prefix)
        }
    }

    pub(crate) async fn put_object(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<(), ObjectStoreError> {
        self.store.put_object(key, bytes, content_type).await
    }

    pub(crate) async fn get_object(&self, key: &str) -> Result<Vec<u8>, ObjectStoreError> {
        self.store.get_object(key).await
    }

    pub(crate) async fn delete_object(&self, key: &str) -> Result<(), ObjectStoreError> {
        self.store.delete_object(key).await
    }

    #[allow(dead_code)]
    pub(crate) fn presigned_get(&self, key: &str) -> String {
        self.store.presigned_url(key, self.presign_ttl)
    }
}

fn normalize_prefix(raw: &str) -> String {
    raw.trim()
        .trim_matches('/')
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_bucket_prefix() {
        assert_eq!(normalize_prefix(""), "");
        assert_eq!(normalize_prefix("/"), "");
        assert_eq!(normalize_prefix("/murmur/"), "murmur");
        assert_eq!(normalize_prefix(" /murmur//prod/ "), "murmur/prod");
    }

    #[tokio::test]
    #[ignore]
    async fn live_cos_roundtrip() {
        let _ = dotenvy::dotenv();
        let storage = MediaStorage::from_env()
            .expect("from_env")
            .expect("MEDIA_STORAGE_BUCKET must be set");
        let key = storage.object_key("_smoke", "check", &uuid::Uuid::new_v4().to_string(), "txt");
        let payload = b"murmur-cos-ok".to_vec();

        storage
            .put_object(&key, payload.clone(), "text/plain")
            .await
            .expect("put_object");
        let got = storage.get_object(&key).await.expect("get_object");
        assert_eq!(got, payload);

        let url = storage.presigned_get(&key);
        let resp = reqwest::get(&url).await.expect("presigned GET");
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(
            resp.bytes().await.expect("presigned bytes").as_ref(),
            payload.as_slice()
        );

        storage.delete_object(&key).await.expect("delete_object");
    }
}
