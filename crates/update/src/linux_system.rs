//! Updates for the DEB and RPM without administrator rights.
//!
//! The package manager owns `/opt/zuse`, so an update goes into the person's
//! own data folder, and the installed copy continues in it when it starts
//! ([`continue_in_update`]). The menu entry, `/usr/bin/zuse` and the service
//! keep pointing at `/opt/zuse`: removing the package removes Zuse, and a
//! newer package takes over from older updates.

use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;

use super::release::release_identity;
use super::{InstallKind, Manifest, UpdateBlocker, parse_version};

const PACKAGE: &str = "/opt/zuse";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPackage {
    /// What the package manager installed.
    package: PathBuf,
    /// `<data home>/zuse/system`: one folder per version, plus downloads.
    updates: PathBuf,
}

pub(super) fn detect(exe: &Path, home: Option<&Path>) -> Option<InstallKind> {
    if super::PackageManager::detect() == Some(super::PackageManager::Aur) {
        return None;
    }
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/share")))?;
    SystemPackage::of(exe, Path::new(PACKAGE), &data_home).map(InstallKind::LinuxSystem)
}

/// Run the newest update in place of this process when the DEB or RPM copy
/// was started. Returns when there is none. One that cannot start is removed,
/// so that the service doesn't restart for it again and again.
pub fn continue_in_update() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let Some(InstallKind::LinuxSystem(system)) = detect(&exe, home.as_deref()) else {
        return;
    };
    let Some(next) = system.update_for(&exe) else {
        return;
    };
    // The launchers of the installed copy name its own browser files.
    let assets = |root: &Path| root.join("libexec/web").into_os_string();
    let own = assets(&system.package);
    let arguments = std::env::args_os().skip(1).map(|argument| {
        if argument == own {
            next.with_file_name("web").into_os_string()
        } else {
            argument
        }
    });
    let error = std::process::Command::new(&next).args(arguments).exec();
    eprintln!("Could not start {}: {error}", next.display());
    if let Some(copy) = next.parent().and_then(Path::parent) {
        let _ = std::fs::remove_dir_all(copy);
    }
}

impl SystemPackage {
    /// `exe` belongs to the installed package, or to one of its updates.
    fn of(exe: &Path, package: &Path, data_home: &Path) -> Option<Self> {
        let libexec = exe.parent()?;
        let package_libexec = package.join("libexec").canonicalize().ok()?;
        let updates = if libexec == package_libexec {
            data_home.join("zuse/system")
        } else {
            let updates = libexec.parent()?.parent()?;
            if !libexec.ends_with("libexec") || !updates.ends_with("zuse/system") {
                return None;
            }
            updates.to_owned()
        };
        // With `sudo`, the data folder can still be the other account's, whose
        // programs must not run as root.
        only_ours(&updates).then(|| Self {
            package: package.to_owned(),
            updates,
        })
    }

    pub(super) fn blocker(&self) -> Option<UpdateBlocker> {
        let existing = self.updates.ancestors().find(|path| path.is_dir())?;
        (!super::dir_writable(existing)).then(|| UpdateBlocker::NotWritable(existing.to_owned()))
    }

    pub(super) async fn stage(
        &self,
        edge_url: &str,
        manifest: &Manifest,
    ) -> anyhow::Result<PathBuf> {
        let staged = super::linux::stage(edge_url, manifest, &self.updates).await?;
        super::prune_stale_stages(&self.updates, &manifest.version);
        Ok(staged)
    }

    /// Staging verified the package on the same disk, so one rename installs it.
    pub(super) fn apply(&self, staged: &Path) -> anyhow::Result<()> {
        let version = release_identity(&staged.join("libexec/zuse"))
            .context("the staged update has no version")?;
        let destination = self.updates.join(&version);
        if !destination.join("libexec/zuse").is_file() {
            let _ = std::fs::remove_dir_all(&destination);
            std::fs::rename(staged, &destination)
                .with_context(|| format!("installing {}", destination.display()))?;
        }
        self.clean_up();
        Ok(())
    }

    pub(super) fn launcher(&self) -> PathBuf {
        self.package.join("bin/zuse")
    }

    pub(super) fn executable(&self) -> PathBuf {
        self.package.join("libexec/zuse")
    }

    pub(super) fn installed_version(&self) -> Option<String> {
        let packaged = release_identity(&self.executable())?;
        Some(match self.newest() {
            Some((version, _)) if version > parse_version(&packaged)? => version.to_string(),
            _ => packaged,
        })
    }

    /// Each copy takes about half a gigabyte. Keep the newest and those a
    /// process, such as the background service, still runs from.
    pub(super) fn clean_up(&self) {
        super::prune_stale_stages(&self.updates, "");
        let packaged =
            release_identity(&self.executable()).and_then(|version| parse_version(&version));
        let newest = self
            .newest()
            .filter(|(version, _)| packaged.as_ref().is_none_or(|packaged| version > packaged));
        let running = running_programs();
        for (_, copy) in self.copies() {
            let keep = newest.as_ref().is_some_and(|(_, newest)| *newest == copy)
                || running.iter().any(|program| program.starts_with(&copy));
            if !keep {
                let _ = std::fs::remove_dir_all(&copy);
            }
        }
    }

    /// The same program in an update newer than the installed package.
    fn update_for(&self, exe: &Path) -> Option<PathBuf> {
        if exe.parent()? != self.package.join("libexec").canonicalize().ok()? {
            return None;
        }
        let packaged = parse_version(&release_identity(exe)?)?;
        let (version, copy) = self.newest()?;
        let next = copy.join("libexec").join(exe.file_name()?);
        (version > packaged && next.is_file() && only_ours(&next)).then_some(next)
    }

    fn newest(&self) -> Option<(semver::Version, PathBuf)> {
        self.copies().max_by(|(a, _), (b, _)| a.cmp(b))
    }

    fn copies(&self) -> impl Iterator<Item = (semver::Version, PathBuf)> {
        std::fs::read_dir(&self.updates)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| Some((parse_version(entry.file_name().to_str()?)?, entry.path())))
    }
}

/// No other account but root can replace `path` or a folder above it.
fn only_ours(path: &Path) -> bool {
    // SAFETY: always succeeds and touches no memory.
    let us = unsafe { libc::geteuid() };
    let Some(existing) = path.ancestors().find_map(|path| path.canonicalize().ok()) else {
        return false;
    };
    existing.ancestors().all(|path| {
        std::fs::metadata(path).is_ok_and(|entry| entry.uid() == us || entry.uid() == 0)
    })
}

fn running_programs() -> Vec<PathBuf> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|process| std::fs::read_link(process.path().join("exe")).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Computer {
        _folder: tempfile::TempDir,
        package: PathBuf,
        data_home: PathBuf,
    }

    impl Computer {
        fn with_package(version: &str) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path().canonicalize().unwrap();
            let computer = Self {
                package: root.join("opt/zuse"),
                data_home: root.join("share"),
                _folder: folder,
            };
            copy(&computer.package, version);
            computer
        }

        fn system(&self) -> SystemPackage {
            SystemPackage::of(&self.installed(), &self.package, &self.data_home).unwrap()
        }

        fn installed(&self) -> PathBuf {
            self.package.join("libexec/zuse")
        }

        fn update(&self, version: &str) -> PathBuf {
            let staged = self.data_home.join("zuse/system/updates").join(version);
            copy(&staged.join("package"), version);
            self.system().apply(&staged.join("package")).unwrap();
            self.data_home.join("zuse/system").join(version)
        }
    }

    fn copy(package: &Path, version: &str) {
        std::fs::create_dir_all(package.join("libexec")).unwrap();
        for program in ["zuse", "zuse-server"] {
            std::fs::write(package.join("libexec").join(program), version).unwrap();
        }
        std::fs::write(
            package.join("libexec/release.json"),
            format!(r#"{{"version":"{version}"}}"#),
        )
        .unwrap();
    }

    #[test]
    fn the_installed_package_continues_in_its_newest_update() {
        let computer = Computer::with_package("1.0.0");
        let system = computer.system();
        assert_eq!(system.update_for(&computer.installed()), None);
        assert_eq!(system.installed_version().unwrap(), "1.0.0");

        let update = computer.update("1.10.0-preview.1");
        assert_eq!(
            system.update_for(&computer.installed()),
            Some(update.join("libexec/zuse"))
        );
        let server = computer.package.join("libexec/zuse-server");
        assert_eq!(
            system.update_for(&server),
            Some(update.join("libexec/zuse-server"))
        );
        assert_eq!(system.installed_version().unwrap(), "1.10.0-preview.1");

        // The update belongs to the package and starts nothing else.
        let updated = update.join("libexec/zuse");
        let running = SystemPackage::of(&updated, &computer.package, Path::new("/elsewhere"));
        assert_eq!(running, Some(system.clone()));
        assert_eq!(system.update_for(&updated), None);
    }

    #[test]
    fn a_newer_package_takes_over_and_older_updates_go() {
        let computer = Computer::with_package("1.0.0");
        let first = computer.update("1.1.0");
        let second = computer.update("1.2.0");
        assert!(!first.exists() && second.exists());

        copy(&computer.package, "1.2.0");
        let system = computer.system();
        assert_eq!(system.update_for(&computer.installed()), None);
        assert_eq!(system.installed_version().unwrap(), "1.2.0");
        system.clean_up();
        assert!(!second.exists());
    }

    #[test]
    fn a_copy_that_still_runs_stays() {
        let computer = Computer::with_package("1.0.0");
        let running = computer.update("1.1.0");
        let program = running.join("libexec/service");
        std::fs::copy("/bin/sleep", &program).unwrap();
        let mut process = std::process::Command::new(&program)
            .arg("60")
            .spawn()
            .unwrap();
        computer.update("1.2.0");
        let kept = running.exists();
        process.kill().unwrap();
        process.wait().unwrap();
        assert!(kept);
        computer.system().clean_up();
        assert!(!running.exists());
    }

    #[test]
    fn other_installations_are_not_this_package() {
        let computer = Computer::with_package("1.0.0");
        for exe in [
            "/usr/lib/zuse/libexec/zuse",
            "/home/alex/.local/share/zuse/packages/zuse-1.0.0/libexec/zuse",
            "/home/alex/zuse/target/debug/zuse",
        ] {
            let found = SystemPackage::of(Path::new(exe), &computer.package, &computer.data_home);
            assert_eq!(found, None, "{exe}");
        }
        // Without the package, an update left behind has nothing to follow.
        let update = computer.update("1.1.0").join("libexec/zuse");
        std::fs::remove_dir_all(&computer.package).unwrap();
        assert_eq!(
            SystemPackage::of(&update, &computer.package, &computer.data_home),
            None
        );
    }
}
