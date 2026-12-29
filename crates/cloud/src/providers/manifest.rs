//! What each provider adapter is, stated once. Code outside `providers/` asks
//! the manifest instead of comparing provider ids. A manifest is static: it
//! needs no API key or live adapter, so callers holding only a `ProviderId`
//! or a database provider string can query it.
use zuse_protocol::cloud_computers::ProviderId;

/// Where the managed runtime lives on a computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachineLayout {
    /// Installed as root: a `zuse` task user, /usr/local, sudo.
    Root,
    /// No root: the base installs under the task user's home directory.
    Home { dir: &'static str },
}

/// How a computer's first runtime start happens after allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstStart {
    /// The base snapshot resumes with the runtime already running.
    SnapshotResume,
    /// The runtime unit is disabled in the base; the worker starts it inside
    /// the computer once the provider reports the disk ready. Retained disks
    /// resume the same way.
    GuestStart,
}

/// A root Python script the fresh boot command runs before the verified
/// loader, given `wait_seconds` as its one argument. It must print nothing
/// when the machine is ready, so the helper's receipt stays the only output,
/// and answer like a not-ready loader while it is still waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootstrapPrelude {
    pub script: &'static str,
    pub wait_seconds: u32,
}

/// Whether a managed base or cache artifact carries a provider version binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactBinding {
    /// Every artifact is bound; a binding names the build it pins, and that
    /// name starts with `name_prefix`.
    Required {
        name_prefix: &'static str,
    },
    Forbidden,
}

/// How an account's user image is built on this provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageStrategy {
    /// A builder computer's disk is saved as a snapshot.
    Snapshot,
    /// A paused builder is the image; computers fork it.
    PausedFork,
    /// No user image builder: computers start from the managed base.
    None,
}

/// How a provider prepares project caches.
#[derive(Debug, PartialEq, Eq)]
pub struct ProjectPreparation {
    /// The error when preparation is on (or still owns operations here) but
    /// the managed connection has no config for this provider.
    pub not_configured: &'static str,
}

/// One setting a provider connection takes. The managed connection (our own
/// provider accounts) reads each field from the worker environment variable
/// `env`.
#[derive(Debug, PartialEq, Eq)]
pub struct ConfigField {
    pub name: &'static str,
    /// What a person connecting an account sees above the field.
    pub label: &'static str,
    pub env: &'static str,
    /// Credentials: never logged, returned to clients or passed to guests.
    pub secret: bool,
    /// Unset or empty means the provider is not configured.
    pub required: bool,
    /// Deploy preflight error when the managed connection has its required
    /// fields but not this one.
    pub managed_preflight: Option<&'static str>,
}
impl ConfigField {
    pub const fn api_key(env: &'static str) -> Self {
        Self {
            name: API_KEY,
            label: "API key",
            env,
            secret: true,
            required: true,
            managed_preflight: None,
        }
    }
    pub const fn optional(name: &'static str, label: &'static str, env: &'static str) -> Self {
        Self {
            name,
            label,
            env,
            secret: false,
            required: false,
            managed_preflight: None,
        }
    }
    pub const fn required(name: &'static str, label: &'static str, env: &'static str) -> Self {
        Self {
            required: true,
            ..Self::optional(name, label, env)
        }
    }
}

/// The config field every provider has.
pub const API_KEY: &str = "api_key";

#[derive(Debug, PartialEq, Eq)]
pub struct ProviderManifest {
    pub id: ProviderId,
    /// The provider's name as people know it.
    pub label: &'static str,
    /// The provider's page where a person makes the key this asks for.
    pub keys_url: &'static str,
    /// What a connection to this provider needs.
    pub config: &'static [ConfigField],
    pub layout: MachineLayout,
    /// Can park a computer with its memory kept (memory sleep).
    pub memory_sleep: bool,
    pub first_start: FirstStart,
    /// The initial runtime bootstrap mode a managed base on this provider may
    /// declare, if any.
    pub initial_bootstrap: Option<&'static str>,
    /// Runs before the loader in every fresh boot command, if any.
    pub bootstrap_prelude: Option<BootstrapPrelude>,
    pub artifact_binding: ArtifactBinding,
    pub images: ImageStrategy,
    /// Project caches are prepared on this provider, if at all.
    pub project_preparation: Option<ProjectPreparation>,
    /// The provider can end a running computer mid-task unless kept alive
    /// (`Provider::keep_running`).
    pub running_limit: bool,
    /// `Provider::apply_size` can bring an existing machine to its plan size,
    /// so launch checks the guest's own CPU and memory against its plan.
    pub applies_size: bool,
    /// Workspaces on this provider run on the provider controller even when
    /// their row predates `rustProviderControllerVersion` (the first
    /// provider, whose rows were written before that version existed).
    pub legacy_controller: bool,
    /// The worker's archive recovery capture (`runtime/recovery.rs`) may run
    /// on this provider's computers. Prized is off: the recovery eligibility
    /// list predates the Prized adapter and was never widened to it, and its
    /// capture path is unverified there.
    pub archive_recovery: bool,
}
impl ProviderManifest {
    /// A plain sandbox: root, disk kept across a sleep, nothing else. A
    /// driver states only where it differs, with struct update syntax.
    pub const fn sandbox(
        id: ProviderId,
        label: &'static str,
        keys_url: &'static str,
        config: &'static [ConfigField],
    ) -> Self {
        Self {
            id,
            label,
            keys_url,
            config,
            layout: MachineLayout::Root,
            memory_sleep: false,
            first_start: FirstStart::SnapshotResume,
            initial_bootstrap: None,
            bootstrap_prelude: None,
            artifact_binding: ArtifactBinding::Forbidden,
            images: ImageStrategy::None,
            project_preparation: None,
            running_limit: false,
            applies_size: false,
            legacy_controller: false,
            archive_recovery: false,
        }
    }
    pub fn guest_start(&self) -> bool {
        self.first_start == FirstStart::GuestStart
    }
    pub fn requires_artifact_binding(&self) -> bool {
        matches!(self.artifact_binding, ArtifactBinding::Required { .. })
    }
    pub fn home_layout(&self) -> bool {
        matches!(self.layout, MachineLayout::Home { .. })
    }
    pub fn field(&self, name: &str) -> Option<&'static ConfigField> {
        self.config.iter().find(|field| field.name == name)
    }
}

pub use super::drivers::MANIFESTS as ALL;

pub fn manifest(id: ProviderId) -> &'static ProviderManifest {
    ALL.into_iter()
        .find(|manifest| manifest.id == id)
        .expect("every provider has a driver")
}

/// The manifest for a stored provider string. Exact ids only: legacy aliases
/// such as `box` match nothing.
pub fn by_name(name: &str) -> Option<&'static ProviderManifest> {
    ALL.into_iter().find(|m| m.id.as_str() == name)
}

const fn image_provider_count() -> usize {
    let mut count = 0;
    let mut i = 0;
    while i < ALL.len() {
        if !matches!(ALL[i].images, ImageStrategy::None) {
            count += 1;
        }
        i += 1;
    }
    count
}

/// Providers with a user image builder, in [`ALL`] order.
pub const IMAGE_PROVIDERS: [ProviderId; image_provider_count()] = {
    let mut out = [ProviderId::Boxd; image_provider_count()];
    let mut n = 0;
    let mut i = 0;
    while i < ALL.len() {
        if !matches!(ALL[i].images, ImageStrategy::None) {
            out[n] = ALL[i].id;
            n += 1;
        }
        i += 1;
    }
    out
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_matches_ids_and_names() {
        assert_eq!(ALL.len(), ProviderId::ALL.len());
        for id in ProviderId::ALL {
            assert_eq!(manifest(id).id, id);
            assert_eq!(by_name(id.as_str()), Some(manifest(id)));
        }
        assert_eq!(by_name("box"), None);
        assert_eq!(by_name("BOXD"), None);
        assert_eq!(by_name(""), None);
    }

    #[test]
    fn table_matches_current_behavior() {
        use ProviderId::*;
        let layout = |id| manifest(id).layout;
        assert_eq!(layout(Boxd), MachineLayout::Root);
        assert_eq!(layout(Boat), MachineLayout::Root);
        assert_eq!(layout(E2b), MachineLayout::Root);
        assert_eq!(layout(Daytona), MachineLayout::Root);
        assert_eq!(
            layout(Prized),
            MachineLayout::Home {
                dir: "/home/prized/.zuse"
            }
        );
        let memory: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter(|id| manifest(*id).memory_sleep)
            .collect();
        assert_eq!(memory, [Boxd, E2b, Instabox, Blaxel, Morph]);
        let guest: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter(|id| manifest(*id).guest_start())
            .collect();
        assert_eq!(guest, [Boat]);
        assert_eq!(
            manifest(Boxd).initial_bootstrap,
            Some("stopped-memory-snapshot-v1")
        );
        assert_eq!(
            manifest(Boat).initial_bootstrap,
            Some("post-hydration-first-start-v1")
        );
        for id in ProviderId::ALL {
            if matches!(id, Boxd | Boat) {
                continue;
            }
            assert_eq!(manifest(id).initial_bootstrap, None);
        }
        let binding: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter(|id| manifest(*id).requires_artifact_binding())
            .collect();
        assert_eq!(binding, [E2b]);
        assert_eq!(IMAGE_PROVIDERS, [Boxd, Boat, Prized]);
        assert_eq!(manifest(Prized).images, ImageStrategy::PausedFork);
        let preparing: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter_map(|id| {
                Some((
                    id,
                    manifest(id).project_preparation.as_ref()?.not_configured,
                ))
            })
            .collect();
        assert_eq!(
            preparing,
            [(Boxd, "project_preparation_boxd_not_configured")]
        );
        let home: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter(|id| manifest(*id).home_layout())
            .collect();
        assert_eq!(home, [Prized]);
        let limited: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter(|id| manifest(*id).running_limit)
            .collect();
        assert_eq!(limited, [E2b, Prized, Instabox, Vercel]);
        let resized: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter(|id| manifest(*id).applies_size)
            .collect();
        assert_eq!(resized, [Boxd]);
        assert_eq!(
            manifest(E2b).artifact_binding,
            ArtifactBinding::Required {
                name_prefix: "zuse-e2b-stage-"
            }
        );
        let legacy: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter(|id| manifest(*id).legacy_controller)
            .collect();
        assert_eq!(legacy, [Boxd]);
        let recovery: Vec<_> = ProviderId::ALL
            .into_iter()
            .filter(|id| manifest(*id).archive_recovery)
            .collect();
        assert_eq!(recovery, [Boat, Boxd, E2b, Daytona]);
    }
}
