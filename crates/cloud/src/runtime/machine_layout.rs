//! Where the managed runtime lives on a computer, per provider. Most bases
//! install as root (a `zuse` task user, /usr/local, sudo). Prized has no root:
//! its base installs under /home/prized/.zuse and is driven by one entry
//! point, `zuse-launch`, which also restarts the supervisor after a cold boot.
use crate::providers::manifest::MachineLayout;
use zuse_protocol::cloud_computers::ProviderId;

const HOME_ROOT: &str = "/home/prized/.zuse";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    Root,
    Home,
}
impl Layout {
    pub(crate) fn for_provider(provider: ProviderId) -> Self {
        match crate::providers::manifest::manifest(provider).layout {
            MachineLayout::Home { .. } => Self::Home,
            MachineLayout::Root => Self::Root,
        }
    }
    pub(crate) fn runtime_binary(self) -> &'static str {
        match self {
            Self::Root => "/usr/local/bin/zuse-cloud-runtime",
            Self::Home => "/home/prized/.zuse/bin/zuse-cloud-runtime",
        }
    }
    pub(crate) fn image_manifest(self) -> &'static str {
        match self {
            Self::Root => "/opt/zuse/preparation/status/manifest.json",
            Self::Home => "/home/prized/.zuse/preparation/status/manifest.json",
        }
    }
    /// Uploaded boot credential, before it is moved into place.
    pub(crate) fn staged_boot(self, operation: &str) -> String {
        match self {
            Self::Root => format!("/tmp/zuse-rust-boot-{operation}"),
            Self::Home => format!("{HOME_ROOT}/boot/zuse-rust-boot-{operation}"),
        }
    }
    pub(crate) fn boot_file(self, operation: &str) -> String {
        match self {
            Self::Root => format!("/var/lib/zuse/workspace/rust-boot-{operation}"),
            // The supervisor accepts boot credentials only in its status folder.
            Self::Home => format!("{HOME_ROOT}/status/rust-boot-{operation}"),
        }
    }
    /// Shell lines that move the staged credential into place, privately.
    pub(crate) fn install_boot(self, staged: &str, boot: &str) -> String {
        match self {
            Self::Root => format!(
                "sudo -n install -o zuse -g zuse -m 600 {staged} {boot}\nsudo -n rm -- {staged}\n"
            ),
            Self::Home => format!(
                "mkdir -p -m 700 {HOME_ROOT}/status\ninstall -m 600 {staged} {boot}\nrm -- {staged}\n"
            ),
        }
    }
    /// Prefix for running a command as the task user with an environment.
    pub(crate) fn run_as_task(self) -> &'static str {
        match self {
            Self::Root => "sudo -n -u zuse env",
            Self::Home => "env",
        }
    }
    pub(crate) fn launcher(self) -> &'static str {
        match self {
            Self::Root => "/usr/local/lib/zuse/launch-rust-runtime",
            Self::Home => "/home/prized/.zuse/lib/zuse-launch",
        }
    }
    /// Where the recovery launcher keeps each operation's status files.
    pub(crate) fn recovery_status_root(self) -> &'static str {
        match self {
            Self::Root => "/var/lib/zuse/recovery",
            Self::Home => "/home/prized/.zuse/recovery",
        }
    }
    /// Recovery launcher with the environment its layout needs.
    pub(crate) fn recovery_launcher(self) -> &'static str {
        match self {
            Self::Root => "/usr/local/lib/zuse/launch-rust-recovery",
            Self::Home => {
                "ZUSE_USER_DATA=/home/prized/.zuse-data ZUSE_RECOVERY_STATUS_ROOT=/home/prized/.zuse/recovery /home/prized/.zuse/lib/launch-rust-recovery"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_root_is_the_manifest_home_dir() {
        assert_eq!(
            crate::providers::manifest::manifest(ProviderId::Prized).layout,
            MachineLayout::Home { dir: HOME_ROOT }
        );
        for id in ProviderId::ALL {
            let expected = if id == ProviderId::Prized {
                Layout::Home
            } else {
                Layout::Root
            };
            assert_eq!(Layout::for_provider(id), expected);
        }
    }
}
