//! The machine-wide policy an administrator puts on a computer.
//!
//! This is the only place that finds, checks and reads it. Everything else
//! holds a [`Policy`] and asks what is allowed right now:
//!
//! ```text
//! place (file, managed preferences, registry) ─▶ can people here change it? ─▶ refused
//!        └─▶ entries ─▶ rules, and what is wrong with them ─▶ [`Policy::current`]
//! ```
//!
//! A policy only ever takes something away. One that can't be read at all
//! applies with every rule at its strictest; one that an ordinary user could
//! have written doesn't count, and says so.
mod document;
#[cfg(any(unix, test))]
mod formats;
mod place;
#[cfg(windows)]
mod registry;

use document::Document;
pub use place::Place;
use place::Read;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::watch;
use zuse_protocol::managed_policy::{Capability, ManagedPolicy, PolicyState, Problem, Rules};

/// How often the policy is read again.
const REREAD: Duration = Duration::from_secs(30);
/// A changed policy counts once it reads the same twice, this far apart, so
/// one that is still being written never applies half.
const SETTLE: Duration = Duration::from_secs(2);

/// Rules handed over by the Zuse that started this one: the Windows app to
/// the engine it runs inside a Linux distribution. They only ever add to
/// this computer's own, so whoever sets it can restrict nobody but themselves.
const HANDED_OVER: &str = "ZUSE_POLICY_FROM_HOST";

/// The policy in force, shared by everything in this process.
#[derive(Clone, Debug)]
pub struct Policy(Arc<watch::Sender<Arc<ManagedPolicy>>>);

impl Default for Policy {
    /// No policy: everything is allowed.
    fn default() -> Self {
        Self::fixed(ManagedPolicy::default())
    }
}

impl Policy {
    /// This computer's policy, kept current for as long as the process runs.
    pub fn machine() -> Self {
        static MACHINE: OnceLock<Policy> = OnceLock::new();
        MACHINE
            .get_or_init(|| {
                let place = Place::of_this_computer();
                let policy = Self::fixed(load(&place));
                let kept = policy.clone();
                if let Err(error) = std::thread::Builder::new()
                    .name("zuse-policy".into())
                    .spawn(move || {
                        loop {
                            std::thread::sleep(REREAD);
                            kept.reread(&place);
                        }
                    })
                {
                    tracing::warn!(%error, "policy changes won't be noticed until Zuse restarts");
                }
                policy
            })
            .clone()
    }

    /// A policy that is `value` until [`Self::replace`].
    pub fn fixed(value: ManagedPolicy) -> Self {
        Self(Arc::new(watch::channel(Arc::new(value)).0))
    }

    pub fn current(&self) -> Arc<ManagedPolicy> {
        self.0.borrow().clone()
    }

    /// The policy now, then each change of it.
    pub fn watch(&self) -> watch::Receiver<Arc<ManagedPolicy>> {
        self.0.subscribe()
    }

    /// Resolves with the reason once `capability` isn't allowed, which may be
    /// right away.
    pub async fn forbidden(&self, capability: Capability) -> String {
        let mut changes = self.watch();
        loop {
            if let Err(reason) = changes.borrow_and_update().require(capability) {
                return reason;
            }
            if changes.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
    }

    pub fn replace(&self, value: ManagedPolicy) {
        self.0.send_if_modified(|current| {
            let changed = **current != value;
            if changed {
                log(&value);
                *current = Arc::new(value);
            }
            changed
        });
    }

    fn reread(&self, place: &Place) {
        let mut found = load(place);
        while found != *self.current() {
            std::thread::sleep(SETTLE);
            let again = load(place);
            if again == found {
                self.replace(found);
                return;
            }
            found = again;
        }
    }

    /// The environment that gives an engine started from here these rules as
    /// well, when there are any.
    pub fn handover(&self) -> Option<(&'static str, String)> {
        let policy = self.current();
        if policy.rules.is_empty() {
            return None;
        }
        let json = serde_json::to_vec(&*policy).expect("a policy is plain data");
        // Plain ASCII letters: it crosses `wsl.exe` and a Linux command line.
        Some((
            HANDED_OVER,
            json.iter().map(|b| format!("{b:02x}")).collect(),
        ))
    }
}

/// Read the policy at `place` once, as `zuse policy` does.
pub fn load(place: &Place) -> ManagedPolicy {
    let policy = read(place);
    match std::env::var(HANDED_OVER) {
        Ok(handed) => with_handed_over(policy, &handed),
        Err(_) => policy,
    }
}

fn read(place: &Place) -> ManagedPolicy {
    let source = place.to_string();
    match place.read() {
        Read::Missing => ManagedPolicy {
            source,
            ..Default::default()
        },
        Read::Untrusted(message) => ManagedPolicy {
            state: PolicyState::Refused,
            source,
            problems: vec![Problem {
                rule: None,
                message,
            }],
            ..Default::default()
        },
        Read::Unreadable(message) => ManagedPolicy {
            state: PolicyState::Applied,
            source,
            rules: Rules::strictest(),
            problems: vec![Problem {
                rule: None,
                message: format!("{message} Until then every rule applies at its strictest."),
            }],
            ..Default::default()
        },
        Read::Entries(entries) => {
            let Document {
                organization,
                rules,
                problems,
            } = Document::parse(entries);
            ManagedPolicy {
                state: PolicyState::Applied,
                source,
                organization,
                rules,
                problems,
            }
        }
    }
}

fn with_handed_over(own: ManagedPolicy, handed: &str) -> ManagedPolicy {
    let bytes: Option<Vec<u8>> = (0..handed.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(handed.get(at..at + 2)?, 16).ok())
        .collect();
    let host: ManagedPolicy = bytes
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| ManagedPolicy {
            state: PolicyState::Applied,
            source: HANDED_OVER.into(),
            rules: Rules::strictest(),
            problems: vec![Problem {
                rule: None,
                message: "The policy of the computer that started this engine can’t be read. Until then every rule applies at its strictest.".into(),
            }],
            ..Default::default()
        });
    let source = if own.state == PolicyState::None {
        host.source
    } else {
        format!("{}, {}", host.source, own.source)
    };
    ManagedPolicy {
        state: PolicyState::Applied,
        source,
        organization: host.organization.or(own.organization),
        rules: host.rules.stricter(&own.rules),
        problems: [host.problems, own.problems].concat(),
    }
}

fn log(policy: &ManagedPolicy) {
    tracing::info!(
        state = ?policy.state,
        source = %policy.source,
        problems = policy.problems.len(),
        "the computer's policy changed"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocking(source: &str, capability: Capability) -> ManagedPolicy {
        ManagedPolicy {
            state: PolicyState::Applied,
            source: source.into(),
            rules: Rules {
                blocked: vec![capability],
                ..Rules::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn a_change_reaches_everyone_who_holds_the_policy() {
        let policy = Policy::default();
        let mut seen = policy.clone().watch();
        assert!(!seen.has_changed().unwrap());
        policy.replace(ManagedPolicy::default());
        assert!(!seen.has_changed().unwrap(), "nothing changed");
        policy.replace(blocking("here", Capability::Sharing));
        assert!(!seen.borrow_and_update().rules.allows(Capability::Sharing));
    }

    #[tokio::test]
    async fn whoever_needs_something_hears_when_it_is_forbidden() {
        let policy = Policy::default();
        let waiting = {
            let policy = policy.clone();
            tokio::spawn(async move { policy.forbidden(Capability::RemoteAccess).await })
        };
        policy.replace(blocking("here", Capability::Sharing));
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished());
        policy.replace(blocking("here", Capability::RemoteAccess));
        let reason = waiting.await.unwrap();
        assert!(reason.contains("remote access"), "{reason}");
        assert_eq!(policy.forbidden(Capability::RemoteAccess).await, reason);
    }

    #[test]
    fn a_policy_handed_over_adds_to_the_computers_own() {
        let host = Policy::fixed(blocking("windows", Capability::Sharing));
        let (_, handed) = host.handover().unwrap();
        let own = blocking("linux", Capability::UsageData);
        let both = with_handed_over(own, &handed);
        assert_eq!(both.source, "windows, linux");
        assert_eq!(
            both.rules.blocked,
            [Capability::Sharing, Capability::UsageData]
        );
        let alone = with_handed_over(ManagedPolicy::default(), &handed);
        assert_eq!(alone.source, "windows");
        assert_eq!(alone.rules.blocked, [Capability::Sharing]);
        assert_eq!(Policy::default().handover(), None);
    }

    #[test]
    fn a_policy_handed_over_that_cant_be_read_is_strict() {
        for broken in ["zz", "7b", "é", "1"] {
            let policy = with_handed_over(ManagedPolicy::default(), broken);
            assert_eq!(policy.rules, Rules::strictest(), "{broken}");
            assert_eq!(policy.problems.len(), 1);
        }
    }

    /// What the docs offer for each system is one and the same policy, and
    /// uses every rule.
    #[test]
    fn the_samples_in_the_docs_are_sound() {
        let samples = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/docs/public/managed-policy"
        );
        let sample = |name: &str| std::fs::read(format!("{samples}/{name}")).unwrap();
        let json = Document::parse(formats::json(&sample("policy.json")).unwrap());
        assert_eq!(json.problems, []);
        assert!(json.organization.is_some());
        assert!(json.rules.allowed_agents.is_some() && json.rules.allowed_models.is_some());
        assert!(json.rules.max_access.is_some());
        assert_eq!(json.rules.blocked, Capability::ALL);

        let profile: plist::Dictionary =
            plist::from_bytes(&sample("zuse-policy.mobileconfig")).unwrap();
        assert_eq!(profile["PayloadScope"].as_string(), Some("System"));
        let payload = &profile["PayloadContent"].as_array().unwrap()[0];
        assert_eq!(
            payload.as_dictionary().unwrap()["PayloadType"].as_string(),
            Some("sh.zuse.app")
        );
        let mut managed = Vec::new();
        payload.to_writer_xml(&mut managed).unwrap();
        assert_eq!(Document::parse(formats::plist(&managed).unwrap()), json);

        // These two can only be tried on Windows; here, that no rule is missing.
        let text = |name| String::from_utf8(sample(name)).unwrap();
        for rule in document::names() {
            assert!(text("Zuse.admx").contains(&format!("valueName=\"{rule}\"")));
            assert!(text("en-US/Zuse.adml").contains(&format!("id=\"{rule}_Explain\"")));
            assert!(text("zuse-policy.ps1").contains(&format!("New-ItemProperty $key {rule} ")));
        }
    }
}
