//! Which package manager installed this copy, and who updates it.
//!
//! - **Homebrew**: the cask declares `auto_updates`, so Zuse keeps updating
//!   itself. `brew upgrade` compares the installed app's version and skips one
//!   that is already current, so either may go first.
//! - **AUR**: pacman owns the files, so only pacman may replace them.
//! - **npm**: the `zusehq` CLI package manages its own cached binary under
//!   `~/.zuse/npm-cli`, so npm updates it.
//!
//! Each is recognized from its own on-disk record, which keeps the answer right
//! for packages someone else maintains. winget isn't here: it runs Zuse's
//! Setup, so its copies update like any other that Setup installed.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    Homebrew,
    Aur,
    Npm,
}

impl PackageManager {
    /// The package manager that installed the running executable.
    pub fn detect() -> Option<Self> {
        static DETECTED: std::sync::OnceLock<Option<PackageManager>> = std::sync::OnceLock::new();
        *DETECTED.get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            if is_npm_install(&exe) {
                return Some(Self::Npm);
            }
            match std::env::consts::OS {
                "macos" => ["/opt/homebrew/Caskroom/zuse", "/usr/local/Caskroom/zuse"]
                    .iter()
                    .any(|caskroom| in_caskroom(Path::new(caskroom), &exe))
                    .then_some(Self::Homebrew),
                "linux" => {
                    owned_by_pacman(Path::new("/var/lib/pacman/local"), &exe).then_some(Self::Aur)
                }
                _ => None,
            }
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Homebrew => "Homebrew",
            Self::Aur => "pacman",
            Self::Npm => "npm",
        }
    }

    /// The command that installs `version`. `None` when Zuse installs it
    /// itself, and for previews, which package managers don't carry.
    pub fn update_command(self, version: &str) -> Option<&'static str> {
        let stable = super::parse_version(version).is_some_and(|version| version.pre.is_empty());
        self.command().filter(|_| stable)
    }

    /// The command this package manager updates Zuse with, or `None` when Zuse
    /// updates itself.
    pub fn command(self) -> Option<&'static str> {
        match self {
            Self::Homebrew => None,
            Self::Aur => Some("yay -Syu zuse-bin"),
            Self::Npm => Some("npm install -g zusehq@latest"),
        }
    }
}

/// The npm `zusehq` wrapper unpacks the CLI archive beside a marker file.
fn is_npm_install(exe: &Path) -> bool {
    let Ok(exe) = exe.canonicalize() else {
        return false;
    };
    let Some(bin) = exe.parent() else {
        return false;
    };
    let Some(package) = bin.parent() else {
        return false;
    };
    bin.file_name().is_some_and(|name| name == "bin")
        && package.join(".installed-by-zuse-npm").is_file()
}

/// Homebrew leaves a link to the installed app in the cask's directory, one
/// per version: `Caskroom/zuse/<version>/Zuse.app`.
fn in_caskroom(caskroom: &Path, exe: &Path) -> bool {
    let Ok(exe) = exe.canonicalize() else {
        return false;
    };
    std::fs::read_dir(caskroom)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|version| version.path().join("Zuse.app").canonicalize().ok())
        .any(|bundle| exe.starts_with(bundle))
}

/// pacman lists the files of each installed package, without the leading
/// slash, in `<database>/<name>-<version>-<release>/files`.
fn owned_by_pacman(database: &Path, exe: &Path) -> bool {
    let Some(file) = exe.to_str().map(|exe| exe.trim_start_matches('/')) else {
        return false;
    };
    std::fs::read_dir(database)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|package| {
            package
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("zuse-"))
        })
        .filter_map(|package| std::fs::read_to_string(package.path().join("files")).ok())
        .any(|files| files.lines().any(|line| line == file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_stable_release_has_a_package_manager_command() {
        let command = PackageManager::Aur.command();
        assert!(command.is_some());
        assert_eq!(PackageManager::Aur.update_command("0.31.0"), command);
        assert_eq!(PackageManager::Aur.update_command("0.31.0-preview.1"), None);
        assert_eq!(PackageManager::Aur.update_command("not a version"), None);
        assert_eq!(PackageManager::Homebrew.update_command("0.31.0"), None);
        assert_eq!(
            PackageManager::Npm.update_command("0.31.0"),
            Some("npm install -g zusehq@latest")
        );
        assert_eq!(PackageManager::Npm.update_command("0.31.0-preview.1"), None);
    }

    #[test]
    fn npm_install_is_recognized_by_its_marker_file() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("zuse");
        std::fs::write(&exe, "").unwrap();
        assert!(!is_npm_install(&exe));
        std::fs::write(root.path().join(".installed-by-zuse-npm"), "0.31.0\n").unwrap();
        assert!(is_npm_install(&exe));
    }

    #[cfg(unix)]
    #[test]
    fn pacman_owns_exactly_the_files_it_lists() {
        let database = tempfile::tempdir().unwrap();
        let package = database.path().join("zuse-bin-0.30.2-1");
        std::fs::create_dir(&package).unwrap();
        std::fs::write(
            package.join("files"),
            "%FILES%\nopt/\nopt/zuse/\nopt/zuse/libexec/zuse\n",
        )
        .unwrap();
        let owned = |exe: &str| owned_by_pacman(database.path(), Path::new(exe));
        assert!(owned("/opt/zuse/libexec/zuse"));
        // A second copy in the home folder still updates itself.
        assert!(!owned(
            "/home/alex/.local/share/zuse/packages/zuse-0.30.2/libexec/zuse"
        ));
        assert!(!owned("/opt/zuse/libexec/zuse-relay"));
        assert!(!owned_by_pacman(
            &database.path().join("missing"),
            Path::new("/opt/zuse/libexec/zuse")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn homebrew_is_recognized_by_its_link_to_the_running_app() {
        let root = tempfile::tempdir().unwrap();
        let exe_in = |applications: &str| {
            let macos = root
                .path()
                .join(applications)
                .join("Zuse.app/Contents/MacOS");
            std::fs::create_dir_all(&macos).unwrap();
            std::fs::write(macos.join("zuse"), "").unwrap();
            macos.join("zuse")
        };
        let installed = exe_in("Applications");
        let another = exe_in("Downloads");
        let caskroom = root.path().join("Caskroom/zuse");
        std::fs::create_dir_all(caskroom.join("0.30.2")).unwrap();
        std::fs::create_dir_all(caskroom.join(".metadata")).unwrap();
        assert!(!in_caskroom(&caskroom, &installed));
        std::os::unix::fs::symlink(
            root.path().join("Applications/Zuse.app"),
            caskroom.join("0.30.2/Zuse.app"),
        )
        .unwrap();
        assert!(in_caskroom(&caskroom, &installed));
        assert!(!in_caskroom(&caskroom, &another));
    }
}
