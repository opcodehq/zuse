//! Where each system keeps a machine's policy, and whether the people who use
//! the machine could have written it.
use crate::document::Entries;
use std::fmt;
#[cfg(unix)]
use std::path::{Path, PathBuf};

/// The macOS preferences domain, and the bundle a profile is written for.
#[cfg(unix)]
const DOMAIN: &str = "sh.zuse.app";
/// No policy is anywhere near this long.
#[cfg(unix)]
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, PartialEq)]
pub(crate) enum Read {
    Missing,
    /// Someone who isn't an administrator could have written it.
    Untrusted(String),
    Unreadable(String),
    Entries(Entries),
}

#[derive(Clone, Debug)]
pub struct Place(Kind);

#[derive(Clone, Debug)]
enum Kind {
    #[cfg(unix)]
    File {
        path: PathBuf,
        format: Format,
        /// Folders are checked from the file up to this one.
        root: PathBuf,
        /// The only account that may own them.
        owner: u32,
    },
    #[cfg(windows)]
    Registry(crate::registry::Key),
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Format {
    Json,
    Plist,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            #[cfg(unix)]
            Kind::File { path, .. } => path.display().fmt(f),
            #[cfg(windows)]
            Kind::Registry(key) => key.fmt(f),
        }
    }
}

impl Place {
    pub fn of_this_computer() -> Self {
        // A development build can read one somebody made up. A release never
        // does: whatever a person can point elsewhere is a way around it.
        #[cfg(unix)]
        if cfg!(debug_assertions)
            && let Some(root) = std::env::var_os("ZUSE_POLICY_ROOT")
        {
            // SAFETY: no preconditions.
            return Self::under(root, unsafe { libc::geteuid() });
        }
        #[cfg(unix)]
        return Self::under("/", 0);
        #[cfg(windows)]
        Self(Kind::Registry(crate::registry::Key::of_this_computer()))
    }

    /// This system's place in the file system below `root`, where `owner` is
    /// the account to trust.
    #[cfg(unix)]
    pub fn under(root: impl Into<PathBuf>, owner: u32) -> Self {
        let root = root.into();
        let (path, format) = if cfg!(target_os = "macos") {
            (
                format!("Library/Managed Preferences/{DOMAIN}.plist"),
                Format::Plist,
            )
        } else {
            ("etc/zuse/policy.json".to_owned(), Format::Json)
        };
        Self(Kind::File {
            path: root.join(path),
            format,
            root,
            owner,
        })
    }

    pub(crate) fn read(&self) -> Read {
        match &self.0 {
            #[cfg(unix)]
            Kind::File {
                path,
                format,
                root,
                owner,
            } => file(path, *format, root, *owner),
            #[cfg(windows)]
            Kind::Registry(key) => key.read(),
        }
    }
}

#[cfg(unix)]
fn file(path: &Path, format: Format, root: &Path, owner: u32) -> Read {
    use std::io::{ErrorKind, Read as _};
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Read::Missing,
        _ => {}
    }
    let unreadable =
        |error: &dyn fmt::Display| Read::Unreadable(format!("It can’t be read: {error}."));
    // Open first, so what is checked is what is read.
    let opened = std::fs::File::open(path).and_then(|file| Ok((path.canonicalize()?, file)));
    let (real, file) = match opened {
        Ok(opened) => opened,
        Err(error) => return unreadable(&error),
    };
    // Where a link points matters as much as where it is.
    for path in [path, real.as_path()] {
        if let Some(writable) = writable_part(path, root, owner) {
            return Read::Untrusted(format!(
                "People who use this computer can change {}, so this policy doesn’t count. Only an administrator may be able to write to it.",
                writable.display()
            ));
        }
    }
    let mut bytes = Vec::new();
    match file.take(MAX_BYTES + 1).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 > MAX_BYTES => return unreadable(&"it is too large"),
        Ok(_) => {}
        Err(error) => return unreadable(&error),
    }
    let parsed = match format {
        Format::Json => crate::formats::json(&bytes),
        Format::Plist => crate::formats::plist(&bytes),
    };
    parsed.map_or_else(|error| unreadable(&error), Read::Entries)
}

/// The first of `path` and its folders that others than `owner` can change.
#[cfg(unix)]
fn writable_part<'a>(path: &'a Path, root: &Path, owner: u32) -> Option<&'a Path> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    // SAFETY: no preconditions.
    let ordinary = owner == 0 && unsafe { libc::geteuid() } != 0;
    path.ancestors()
        .take_while(|part| part.starts_with(root))
        .find(|part| {
            let Ok(meta) = std::fs::symlink_metadata(part) else {
                return true;
            };
            // A link has no permissions of its own; its target is checked too.
            let open = !meta.is_symlink() && meta.mode() & 0o022 != 0;
            // Access lists grant more than the mode says on some systems.
            let granted = ordinary && {
                std::ffi::CString::new(part.as_os_str().as_bytes())
                    // SAFETY: a valid, terminated path.
                    .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
            };
            meta.uid() != owner || open || granted
        })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    struct Computer(tempfile::TempDir);
    impl Computer {
        /// A computer whose administrator is whoever runs the test.
        fn with(policy: &[u8]) -> Self {
            let root = tempfile::tempdir().unwrap();
            let path = Self(root);
            std::fs::create_dir_all(path.path().parent().unwrap()).unwrap();
            std::fs::write(path.path(), policy).unwrap();
            for part in path.path().ancestors() {
                if part.starts_with(path.0.path()) {
                    path.mode(part, if part.is_dir() { 0o755 } else { 0o644 });
                }
            }
            path
        }
        fn root(&self) -> PathBuf {
            self.0.path().canonicalize().unwrap()
        }
        fn place(&self) -> Place {
            let root = self.root();
            let owner = std::fs::metadata(&root).unwrap().uid();
            Place::under(root, owner)
        }
        fn path(&self) -> PathBuf {
            self.place().to_string().into()
        }
        fn mode(&self, path: &Path, mode: u32) {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        fn read(&self) -> Read {
            self.place().read()
        }
    }

    fn sample() -> &'static [u8] {
        if cfg!(target_os = "macos") {
            br#"<plist version="1.0"><dict><key>sharing</key><false/></dict></plist>"#
        } else {
            br#"{"sharing":false}"#
        }
    }

    #[test]
    fn an_administrators_policy_counts() {
        let computer = Computer::with(sample());
        assert_eq!(
            computer.read(),
            Read::Entries(vec![("sharing".into(), json!(false))])
        );
        std::fs::remove_file(computer.path()).unwrap();
        assert_eq!(computer.read(), Read::Missing);
    }

    #[test]
    fn one_that_others_can_change_is_refused_by_name() {
        let computer = Computer::with(sample());
        let path = computer.path();
        let folder = path.parent().unwrap();
        for (part, mode, back) in [
            (path.as_path(), 0o666, 0o644),
            (&path, 0o664, 0o644),
            (folder, 0o777, 0o755),
            (folder.parent().unwrap(), 0o775, 0o755),
        ] {
            computer.mode(part, mode);
            match computer.read() {
                Read::Untrusted(why) => {
                    assert!(why.contains(&format!("{},", part.display())), "{why}");
                }
                other => panic!("{part:?}: {other:?}"),
            }
            computer.mode(part, back);
        }
        assert!(matches!(computer.read(), Read::Entries(_)));
    }

    #[test]
    fn one_that_belongs_to_somebody_else_is_refused() {
        let computer = Computer::with(sample());
        let root = computer.root();
        let owner = std::fs::metadata(&root).unwrap().uid();
        assert!(matches!(
            Place::under(root, owner + 1).read(),
            Read::Untrusted(_)
        ));
    }

    #[test]
    fn a_link_is_checked_where_it_points() {
        let computer = Computer::with(sample());
        let path = computer.path();
        let target = computer.root().join("elsewhere");
        std::fs::rename(&path, &target).unwrap();
        symlink(&target, &path).unwrap();
        assert!(matches!(computer.read(), Read::Entries(_)));
        computer.mode(&target, 0o666);
        assert!(matches!(computer.read(), Read::Untrusted(_)));
        std::fs::remove_file(&target).unwrap();
        assert!(matches!(computer.read(), Read::Unreadable(_)));
    }

    #[test]
    fn one_that_isnt_a_policy_cant_be_read() {
        for broken in [&b""[..], b"{", b"[]", b"{} {}", b"\xff\xfe"] {
            let computer = Computer::with(broken);
            assert!(matches!(computer.read(), Read::Unreadable(_)), "{broken:?}");
        }
        let computer = Computer::with(&vec![b' '; MAX_BYTES as usize + 1]);
        assert!(matches!(computer.read(), Read::Unreadable(_)));
    }

    #[test]
    fn a_folder_nobody_may_look_into_is_no_way_out() {
        let computer = Computer::with(sample());
        let folder = computer.path().parent().unwrap().to_owned();
        computer.mode(&folder, 0o000);
        let read = computer.read();
        computer.mode(&folder, 0o755);
        // Root looks anyway.
        if std::fs::metadata(computer.root()).unwrap().uid() != 0 {
            assert!(matches!(read, Read::Unreadable(_)), "{read:?}");
        }
    }
}
