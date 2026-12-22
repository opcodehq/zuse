//! Exact attachment snapshots, owned by the host under the native root lease.
//! Paths are lookup keys only: restoring this file never opens an upload path.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashSet, VecDeque},
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
use zuse_harness::{Error, Image};

pub(super) const MAX_ENTRIES: usize = 64;
pub(super) const MAX_BYTES: usize = 64 * 1024 * 1024;
// Encoded bytes plus bounded path/JSON overhead.
const MAX_FILE_BYTES: u64 = (MAX_BYTES + 1024 * 1024) as u64;
/// File readers inspect the bytes themselves, so no type is claimed here.
pub(super) const FILE_TYPE: &str = "application/octet-stream";
pub(super) type Entries = VecDeque<(String, Image)>;
/// Images keep their own registry so older versions can still restore it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Image,
    File,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    #[serde(deserialize_with = "deserialize_entries")]
    entries: Entries,
}
fn deserialize_entries<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Entries, D::Error> {
    struct Bounded;
    impl<'de> serde::de::Visitor<'de> for Bounded {
        type Value = Entries;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("at most 64 authorized image snapshots")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut sequence: A,
        ) -> Result<Entries, A::Error> {
            let mut entries = Entries::new();
            while entries.len() < MAX_ENTRIES {
                match sequence.next_element()? {
                    Some(entry) => entries.push_back(entry),
                    None => return Ok(entries),
                }
            }
            if sequence.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::custom("too many image snapshots"));
            }
            Ok(entries)
        }
    }
    deserializer.deserialize_seq(Bounded)
}
fn invalid() -> Error {
    Error::paused("The saved attachment registry is invalid. Restore it before resuming.")
}
fn valid(kind: Kind, entries: &Entries) -> bool {
    let mut keys = HashSet::new();
    entries.len() <= MAX_ENTRIES
        && entries
            .iter()
            .map(|(_, image)| image.data.len())
            .sum::<usize>()
            <= MAX_BYTES
        && entries.iter().all(|(path, image)| {
            !path.is_empty()
                && path.len() <= 4096
                && keys.insert(path)
                && match kind {
                    Kind::Image => matches!(
                        image.media_type.as_str(),
                        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                    ),
                    Kind::File => image.media_type == FILE_TYPE,
                }
                && STANDARD.decode(&image.data).is_ok()
        })
}
pub(super) fn load(kind: Kind, path: &Path) -> Result<Entries, Error> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Entries::new()),
        Err(_) => return Err(invalid()),
    };
    let metadata = file.metadata().map_err(|_| invalid())?;
    if !metadata.is_file()
        || metadata.len() > MAX_FILE_BYTES
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid());
    }
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if manifest.version != 1 || !valid(kind, &manifest.entries) {
        return Err(invalid());
    }
    Ok(manifest.entries)
}
pub(super) fn save(kind: Kind, path: &Path, entries: &Entries) -> Result<(), Error> {
    if !valid(kind, entries) {
        return Err(invalid());
    }
    let parent = path.parent().ok_or(Error::Storage)?;
    let temporary = parent.join(format!(".image-attachments-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temporary)
            .map_err(|_| Error::Storage)?;
        serde_json::to_writer(
            &mut file,
            &Manifest {
                version: 1,
                entries: entries.clone(),
            },
        )
        .map_err(|_| Error::Storage)?;
        file.flush().map_err(|_| Error::Storage)?;
        if file.metadata().map_err(|_| Error::Storage)?.len() > MAX_FILE_BYTES {
            return Err(invalid());
        }
        file.sync_all().map_err(|_| Error::Storage)?;
        std::fs::rename(&temporary, path).map_err(|_| Error::Storage)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| Error::Storage)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_registry_restore_is_bounded_private_and_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("image-attachments.json");
        assert!(load(Kind::Image, &path).unwrap().is_empty());
        let entries = Entries::from([(
            "/uploads/a.png".into(),
            Image {
                media_type: "image/png".into(),
                data: STANDARD.encode(b"original bytes"),
                path: None,
            },
        )]);
        save(Kind::Image, &path, &entries).unwrap();
        assert_eq!(
            load(Kind::Image, &path).unwrap()[0].1.data,
            entries[0].1.data
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let excessive = Manifest {
            version: 1,
            entries: Entries::from(vec![entries[0].clone(); 65]),
        };
        std::fs::write(&path, serde_json::to_vec(&excessive).unwrap()).unwrap();
        assert!(load(Kind::Image, &path).is_err());
        std::fs::write(&path, b"not a registry").unwrap();
        assert!(load(Kind::Image, &path).is_err());
        std::fs::write(&path, br#"{"version":2,"entries":[]}"#).unwrap();
        assert!(load(Kind::Image, &path).is_err());
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert!(load(Kind::Image, &path).is_err());
        std::fs::remove_file(&path).unwrap();
        let outside = root.path().join("unrelated");
        std::fs::write(&outside, b"secret").unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(load(Kind::Image, &path).is_err());
    }
}
