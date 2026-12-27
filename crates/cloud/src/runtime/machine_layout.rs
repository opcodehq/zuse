//! Where the managed runtime lives on a computer, per provider, derived from
//! the manifest's layout. Most bases install as root (a `zuse` task user,
//! /usr/local, sudo). A home base (Prized) has no root: it installs under the
//! manifest's home directory and is driven by one entry point, `zuse-launch`,
//! which also restarts the supervisor after a cold boot.
use crate::providers::manifest::MachineLayout;
use zuse_protocol::cloud_computers::ProviderId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    Root,
    /// Everything under the manifest's home directory `dir`.
    Home {
        dir: &'static str,
    },
}
impl Layout {
    pub(crate) fn for_provider(provider: ProviderId) -> Self {
        match crate::providers::manifest::manifest(provider).layout {
            MachineLayout::Home { dir } => Self::Home { dir },
            MachineLayout::Root => Self::Root,
        }
    }
    pub(crate) fn runtime_binary(self) -> String {
        match self {
            Self::Root => "/usr/local/bin/zuse-cloud-runtime".into(),
            Self::Home { dir } => format!("{dir}/bin/zuse-cloud-runtime"),
        }
    }
    pub(crate) fn image_manifest(self) -> String {
        match self {
            Self::Root => "/opt/zuse/preparation/status/manifest.json".into(),
            Self::Home { dir } => format!("{dir}/preparation/status/manifest.json"),
        }
    }
    /// Uploaded boot credential, before it is moved into place.
    pub(crate) fn staged_boot(self, operation: &str) -> String {
        match self {
            Self::Root => format!("/tmp/zuse-rust-boot-{operation}"),
            Self::Home { dir } => format!("{dir}/boot/zuse-rust-boot-{operation}"),
        }
    }
    pub(crate) fn boot_file(self, operation: &str) -> String {
        match self {
            Self::Root => format!("/var/lib/zuse/workspace/rust-boot-{operation}"),
            // The supervisor accepts boot credentials only in its status folder.
            Self::Home { dir } => format!("{dir}/status/rust-boot-{operation}"),
        }
    }
    /// Shell lines that move the staged credential into place, privately.
    pub(crate) fn install_boot(self, staged: &str, boot: &str) -> String {
        match self {
            Self::Root => format!(
                "sudo -n install -o zuse -g zuse -m 600 {staged} {boot}\nsudo -n rm -- {staged}\n"
            ),
            Self::Home { dir } => format!(
                "mkdir -p -m 700 {dir}/status\ninstall -m 600 {staged} {boot}\nrm -- {staged}\n"
            ),
        }
    }
    /// Prefix for running a command as the task user with an environment.
    pub(crate) fn run_as_task(self) -> &'static str {
        match self {
            Self::Root => "sudo -n -u zuse env",
            Self::Home { .. } => "env",
        }
    }
    pub(crate) fn launcher(self) -> String {
        match self {
            Self::Root => "/usr/local/lib/zuse/launch-rust-runtime".into(),
            Self::Home { dir } => format!("{dir}/lib/zuse-launch"),
        }
    }
    /// Where the recovery launcher keeps each operation's status files.
    pub(crate) fn recovery_status_root(self) -> String {
        match self {
            Self::Root => "/var/lib/zuse/recovery".into(),
            Self::Home { dir } => format!("{dir}/recovery"),
        }
    }
    /// Recovery launcher with the environment its layout needs. User data
    /// sits beside the home install, in `{dir}-data`.
    pub(crate) fn recovery_launcher(self) -> String {
        match self {
            Self::Root => "/usr/local/lib/zuse/launch-rust-recovery".into(),
            Self::Home { dir } => format!(
                "ZUSE_USER_DATA={dir}-data ZUSE_RECOVERY_STATUS_ROOT={dir}/recovery {dir}/lib/launch-rust-recovery"
            ),
        }
    }
    /// Where certification uploads its check script (a home base accepts
    /// uploads only under its user's home). On disk: a new computer reboots to
    /// take its size, and an upload before `/tmp` is mounted again is lost.
    pub(crate) fn certification_script(self) -> String {
        match self {
            Self::Root => "/var/tmp/zuse-certification.sh".into(),
            Self::Home { dir } => format!("{dir}/boot/zuse-certification.sh"),
        }
    }
    pub(crate) fn harness_releases(self) -> String {
        match self {
            Self::Root => "/opt/zuse/harnesses/releases".into(),
            Self::Home { dir } => format!("{dir}/harnesses/releases"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paths follow the manifest's layout; the Prized paths are the ones its
    /// base installs.
    #[test]
    fn paths_follow_the_manifest_layout() {
        for id in ProviderId::ALL {
            let expected = match crate::providers::manifest::manifest(id).layout {
                MachineLayout::Root => Layout::Root,
                MachineLayout::Home { dir } => Layout::Home { dir },
            };
            assert_eq!(Layout::for_provider(id), expected);
        }
        let home = Layout::for_provider(ProviderId::Prized);
        assert_eq!(
            home.runtime_binary(),
            "/home/prized/.zuse/bin/zuse-cloud-runtime"
        );
        assert_eq!(
            home.image_manifest(),
            "/home/prized/.zuse/preparation/status/manifest.json"
        );
        assert_eq!(
            home.staged_boot("op"),
            "/home/prized/.zuse/boot/zuse-rust-boot-op"
        );
        assert_eq!(
            home.boot_file("op"),
            "/home/prized/.zuse/status/rust-boot-op"
        );
        assert_eq!(home.launcher(), "/home/prized/.zuse/lib/zuse-launch");
        assert_eq!(home.recovery_status_root(), "/home/prized/.zuse/recovery");
        assert_eq!(
            home.recovery_launcher(),
            "ZUSE_USER_DATA=/home/prized/.zuse-data ZUSE_RECOVERY_STATUS_ROOT=/home/prized/.zuse/recovery /home/prized/.zuse/lib/launch-rust-recovery"
        );
        assert_eq!(
            home.certification_script(),
            "/home/prized/.zuse/boot/zuse-certification.sh"
        );
        assert_eq!(
            home.harness_releases(),
            "/home/prized/.zuse/harnesses/releases"
        );
    }
}
