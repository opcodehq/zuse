//! Object store stub: what the server keeps of a file, and nothing else.
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct Store(Mutex<BTreeMap<String, Vec<u8>>>);

impl Store {
    /// Objects whose key names this file.
    pub(super) fn holds(&self, asset: &str) -> bool {
        self.0.lock().unwrap().keys().any(|key| key.contains(asset))
    }
    pub(super) fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

#[async_trait::async_trait]
impl crate::objects::Objects for Store {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, crate::error::ApiError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), crate::error::ApiError> {
        self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
        Ok(())
    }
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, crate::error::ApiError> {
        self.0
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(prefix));
        Ok(true)
    }
    async fn delete_object(&self, key: &str) -> Result<(), crate::error::ApiError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
    fn presign(
        &self,
        request: crate::objects::Presign,
        key: &str,
        _now_ms: i64,
    ) -> Result<String, crate::error::ApiError> {
        Ok(match request {
            crate::objects::Presign::Get => format!("https://objects.test/{key}?get"),
            crate::objects::Presign::Put { length } => {
                format!("https://objects.test/{key}?put={length}")
            }
        })
    }
}
