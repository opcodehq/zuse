//! Display labels, independent of the account and connection used to run a chat.
use crate::EngineError;
use std::{collections::HashMap, io::Write, path::Path, sync::Mutex};
use unicode_segmentation::UnicodeSegmentation;

pub(crate) fn list(directory: &Path) -> Result<HashMap<String, String>, EngineError> {
    match std::fs::read(directory.join("picker-labels.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| EngineError::Other(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn set(
    directory: &Path,
    key: &str,
    label: &str,
) -> Result<HashMap<String, String>, EngineError> {
    let label = label.trim();
    if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control)
        || label.len() > 64 || label.graphemes(true).count() > 2
        || label.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    {
        return Err(EngineError::Other("Choose one or two letters or a symbol for the account label.".into()));
    }
    static WRITE: Mutex<()> = Mutex::new(());
    let _guard = WRITE
        .lock()
        .map_err(|_| EngineError::Other("Account labels are unavailable.".into()))?;
    let mut labels = list(directory)?;
    if label.is_empty() {
        labels.remove(key);
    } else {
        labels.insert(key.into(), label.into());
    }
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&serde_json::to_vec(&labels).map_err(|e| EngineError::Other(e.to_string()))?)?;
    file.as_file().sync_all()?;
    file.persist(directory.join("picker-labels.json"))
        .map_err(|e| EngineError::from(e.error))?;
    Ok(labels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_persist_per_device_and_reset_without_changing_account_identity() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for (key, label) in [
            ("codex/personal", "P"),
            ("codex/work", "👩‍💻"),
            ("cliproxyapi", "PX"),
        ] {
            set(a.path(), key, label).unwrap();
        }
        assert_eq!(list(a.path()).unwrap()["codex/work"], "👩‍💻");
        assert!(list(b.path()).unwrap().is_empty());
        for label in ["ABC", "A\nB", "A\u{202e}"] {
            assert!(set(a.path(), "codex/work", label).is_err());
        }
        let labels = set(a.path(), "codex/work", "").unwrap();
        assert!(!labels.contains_key("codex/work"));
        assert_eq!(labels["codex/personal"], "P");
        assert_eq!(labels["cliproxyapi"], "PX");
    }
}
