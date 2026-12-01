//! Personal attention: whether a conversation, Zapper or cloud workspace
//! currently asks for the user's attention. It is independent of execution,
//! archive and issue state; quiet targets keep running, they just leave the
//! sidebar and stop producing human-facing alerts.
//!
//! One atomic policy value per stable target lives in the per-user registry
//! (`preferences` rows keyed by [`AttentionTarget::registry_id`]). A missing
//! row means Active. Snooze expiry is derived from time; nothing ever writes
//! when a deadline passes, so a timer can never undo a later Settle or a
//! replacement snooze.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::zappers::Zapper;
use crate::{Chat, Session};

/// Engine/device capability for attention preferences.
pub const CAPABILITY: &str = "thread-attention.v1";

/// Ancestry walks never exceed this many hops.
const MAX_HOPS: usize = 128;

/// A stable identity that can carry an attention policy.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AttentionTarget {
    /// The root conversation of a thread; every tab shares it.
    Thread { thread_id: String },
    /// A Zapper captain, independent of its current coordinator conversation.
    Zapper {
        home_device_id: String,
        zapper_id: String,
    },
    /// A cloud workspace catalog entry (never a synthetic local chat).
    CloudWorkspace { workspace_id: String },
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
}

impl AttentionTarget {
    pub fn thread(id: impl Into<String>) -> Self {
        Self::Thread {
            thread_id: id.into(),
        }
    }

    pub fn zapper(zapper: &Zapper) -> Self {
        Self::Zapper {
            home_device_id: zapper.config.home_device_id.clone(),
            zapper_id: zapper.id.clone(),
        }
    }

    /// Registry row id. Deterministic: field order is fixed by the enum.
    pub fn registry_id(&self) -> String {
        format!(
            "attention:{}",
            serde_json::to_string(self).expect("attention target serializes")
        )
    }

    pub fn from_registry_id(id: &str) -> Option<Self> {
        let target: Self = serde_json::from_str(id.strip_prefix("attention:")?).ok()?;
        (target.validate().is_ok() && target.registry_id() == id).then_some(target)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let ok = match self {
            Self::Thread { thread_id } => valid_id(thread_id),
            Self::Zapper {
                home_device_id,
                zapper_id,
            } => valid_id(home_device_id) && valid_id(zapper_id),
            Self::CloudWorkspace { workspace_id } => valid_id(workspace_id),
        };
        ok.then_some(()).ok_or("Invalid attention target")
    }
}

/// The stored, atomic policy. One enum value means `until` exists exactly
/// when the mode is snoozed; split fields can never contradict each other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AttentionPolicy {
    Active {
        change_id: String,
    },
    Settled {
        change_id: String,
    },
    Snoozed {
        change_id: String,
        /// UTC deadline after which the target returns to Active.
        #[ts(type = "string")]
        #[schemars(with = "String")]
        until: DateTime<Utc>,
        /// Legacy ordering input from earlier builds: when the snooze was
        /// chosen, on the choosing client's clock. Consulted only when the
        /// per-host urgent markers are absent (see [`AttentionView::woken`]);
        /// new choices leave it out. Snoozes with neither only end at
        /// `until`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(type = "string | null", optional)]
        #[schemars(with = "Option<String>")]
        since: Option<DateTime<Utc>>,
        /// The latest urgent-event marker (`Session::last_urgent_at`, at
        /// millisecond precision) the choosing client had seen from each
        /// session host, keyed by host device id; `null` when it had that
        /// host's sessions but none carried a marker. A host missing from the
        /// map is one the chooser had seen nothing from. Each host's markers
        /// are compared only with that host's own recorded marker, never with
        /// another clock, so a question, approval or failure the chooser had
        /// not seen wakes the snooze and one it had seen stays parked.
        /// Captured once when the choice is made and immutable afterwards
        /// (retries, queued sends and lost-reply resends carry it unchanged).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(type = "Record<string, string | null> | null", optional)]
        #[schemars(with = "Option<BTreeMap<String, Option<String>>>")]
        seen_urgent: Option<BTreeMap<String, Option<DateTime<Utc>>>>,
    },
}

/// Upper bound on [`AttentionPolicy::Snoozed::seen_urgent`] hosts.
pub const MAX_SEEN_URGENT_HOSTS: usize = 256;

/// The per-host urgent watermarks a snooze chosen now records: for every
/// session host the client has rows for, the latest `last_urgent_at` it has
/// seen there (millisecond precision, the registry's), or `None` when none of
/// that host's sessions carries one. Hosts with invalid ids are left out, and
/// over [`MAX_SEEN_URGENT_HOSTS`] hosts with the oldest (or no) marker are
/// dropped first; a left-out host counts as unseen (any marker there wakes),
/// which errs toward alerting.
pub fn seen_urgent(sessions: &[Session]) -> BTreeMap<String, Option<DateTime<Utc>>> {
    let mut seen: BTreeMap<String, Option<DateTime<Utc>>> = BTreeMap::new();
    for session in sessions.iter().filter(|s| valid_id(&s.device_id)) {
        let marker = session.last_urgent_at.and_then(truncate_ms);
        let slot = seen.entry(session.device_id.clone()).or_default();
        *slot = (*slot).max(marker);
    }
    if seen.len() > MAX_SEEN_URGENT_HOSTS {
        let mut hosts: Vec<_> = seen.into_iter().collect();
        hosts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        hosts.truncate(MAX_SEEN_URGENT_HOSTS);
        seen = hosts.into_iter().collect();
    }
    seen
}

fn truncate_ms(at: DateTime<Utc>) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(at.timestamp_millis())
}

/// What a client shows right now, derived from a policy and the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionState {
    Active,
    Settled,
    Snoozed { until: DateTime<Utc> },
}

impl AttentionState {
    pub fn quiet(self) -> bool {
        !matches!(self, Self::Active)
    }
}

/// The user's requested mode, without mutation identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionRequest {
    Active,
    Settled,
    Snoozed(DateTime<Utc>),
}

impl AttentionRequest {
    /// The stored policy for this request, chosen with `sessions` in view: a
    /// snooze records the urgent events its chooser had seen (see
    /// [`seen_urgent`]) so only ones it had not seen wake it. Every new
    /// choice, including an Undo that restores a snooze, captures them anew.
    pub fn into_policy(self, change_id: String, sessions: &[Session]) -> AttentionPolicy {
        match self {
            Self::Active => AttentionPolicy::Active { change_id },
            Self::Settled => AttentionPolicy::Settled { change_id },
            Self::Snoozed(until) => AttentionPolicy::Snoozed {
                change_id,
                until,
                since: None,
                seen_urgent: Some(seen_urgent(sessions)),
            },
        }
    }
}

impl AttentionPolicy {
    pub fn change_id(&self) -> &str {
        match self {
            Self::Active { change_id }
            | Self::Settled { change_id }
            | Self::Snoozed { change_id, .. } => change_id,
        }
    }

    pub fn request(&self) -> AttentionRequest {
        match self {
            Self::Active { .. } => AttentionRequest::Active,
            Self::Settled { .. } => AttentionRequest::Settled,
            Self::Snoozed { until, .. } => AttentionRequest::Snoozed(*until),
        }
    }

    pub fn state(&self, now: DateTime<Utc>) -> AttentionState {
        match self {
            Self::Settled { .. } => AttentionState::Settled,
            Self::Snoozed { until, .. } if *until > now => {
                AttentionState::Snoozed { until: *until }
            }
            _ => AttentionState::Active,
        }
    }

    pub fn quiet(&self, now: DateTime<Utc>) -> bool {
        self.state(now).quiet()
    }

    /// Snooze deadline still ahead, for scheduling the next refresh.
    pub fn pending_deadline(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self {
            Self::Snoozed { until, .. } if *until > now => Some(*until),
            _ => None,
        }
    }
}

/// Mutation identity: an opaque, caller-minted id.
pub fn valid_change_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// Validate a new policy against the clock.
pub fn validate_policy(policy: &AttentionPolicy, now: DateTime<Utc>) -> Result<(), &'static str> {
    if !valid_change_id(policy.change_id()) {
        return Err("Invalid attention change ID");
    }
    if let AttentionPolicy::Snoozed {
        until,
        since,
        seen_urgent,
        ..
    } = policy
    {
        if *until <= now {
            return Err("Snooze deadline must be in the future");
        }
        if since.is_some_and(|since| since > *until) {
            return Err("Snooze start must precede its deadline");
        }
        // Markers come from other hosts' clocks: only their shape is checked.
        if let Some(seen) = seen_urgent
            && (seen.len() > MAX_SEEN_URGENT_HOSTS || !seen.keys().all(|host| valid_id(host)))
        {
            return Err("Invalid snooze urgency markers");
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttentionEntry {
    pub target: AttentionTarget,
    pub policy: AttentionPolicy,
}

fn required<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}

/// Present but nullable. `#[schemars(required)]` alone renders an `Option`
/// as its non-null inner schema, rejecting the `null` Serde accepts.
fn nullable_string(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": ["string", "null"] })
}

/// One attention mutation. `expectedChangeId` is required (null = the caller
/// observed no policy): a stale Undo, a retry after a newer choice, or a
/// change made on another device after the caller looked is rejected rather
/// than overwriting newer intent. Re-sending the identical change is a no-op.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttentionChange {
    pub target: AttentionTarget,
    pub policy: AttentionPolicy,
    #[serde(deserialize_with = "required")]
    #[ts(type = "string | null")]
    #[schemars(required, schema_with = "nullable_string")]
    pub expected_change_id: Option<String>,
}

/// JSON schema of [`AttentionChange`] for the public control surface.
pub fn change_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(AttentionChange))
        .expect("attention schema serializes")
}

/// Rejection reason when a change's precondition does not hold.
pub const CONFLICT_MESSAGE: &str = "Attention changed on another device; refresh and try again";

/// What a conversation is to a Zapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ZapperRole {
    /// A coordinator conversation (current or earlier) of the captain.
    Captain,
    /// A thread the Zapper started or adopted.
    Worker,
}

/// Trusted link from a conversation to its Zapper, projected into the user's
/// registry by the engines that hold the authoritative records (the captain's
/// home for its coordinators, workers and issue threads; a worker host for
/// the revision-checked binding it was handed). It lets every client resolve
/// captain inheritance when the captain's home is offline, without guessing
/// from conversation ids or reusing `parentChatId`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ZapperBinding {
    pub chat_id: String,
    pub home_device_id: String,
    pub zapper_id: String,
    pub role: ZapperRole,
}

impl ZapperBinding {
    pub const REGISTRY_PREFIX: &str = "zapperBinding:";

    pub fn registry_id(chat_id: &str) -> String {
        format!("{}{chat_id}", Self::REGISTRY_PREFIX)
    }

    pub fn captain(&self) -> AttentionTarget {
        AttentionTarget::Zapper {
            home_device_id: self.home_device_id.clone(),
            zapper_id: self.zapper_id.clone(),
        }
    }

    pub fn valid(&self) -> bool {
        valid_id(&self.chat_id) && self.captain().validate().is_ok()
    }
}

pub fn binding_for<'a>(bindings: &'a [ZapperBinding], chat_id: &str) -> Option<&'a ZapperBinding> {
    bindings.iter().find(|b| b.chat_id == chat_id)
}

/// Every binding the authoritative Zapper records imply for captains homed on
/// `device_id`: coordinator conversations (current and earlier), current
/// workers, and threads still linked to an issue.
pub fn home_bindings(zappers: &[Zapper], device_id: &str) -> Vec<ZapperBinding> {
    let mut out: Vec<ZapperBinding> = Vec::new();
    for z in zappers
        .iter()
        .filter(|z| z.config.home_device_id == device_id)
    {
        let bind = |chat_id: &str, role| ZapperBinding {
            chat_id: chat_id.to_owned(),
            home_device_id: z.config.home_device_id.clone(),
            zapper_id: z.id.clone(),
            role,
        };
        let captains = std::iter::once(&z.coordinator_chat_id)
            .chain(&z.previous_coordinator_chats)
            .map(|c| bind(c, ZapperRole::Captain));
        let workers = z
            .workers
            .iter()
            .map(|w| w.chat_id.as_str())
            .chain(
                z.issues
                    .iter()
                    .flat_map(|i| i.threads.iter().map(String::as_str)),
            )
            .map(|c| bind(c, ZapperRole::Worker));
        for binding in captains.chain(workers) {
            if binding.valid() && !out.iter().any(|b| b.chat_id == binding.chat_id) {
                out.push(binding);
            }
        }
    }
    out
}

pub fn policy_for<'a>(
    entries: &'a [AttentionEntry],
    target: &AttentionTarget,
) -> Option<&'a AttentionPolicy> {
    entries
        .iter()
        .find(|e| &e.target == target)
        .map(|e| &e.policy)
}

/// Follow `thread_id` from a conversation tab to the thread's root. Bounded
/// and cycle-safe; `None` for a missing chat or a broken graph (mutations on
/// such a graph must be rejected). Parent (worker/side-chat) ancestry is a
/// different relation and is not followed here.
pub fn thread_root<'a>(chat_id: &'a str, chats: &'a [Chat]) -> Option<&'a str> {
    let mut id = chat_id;
    let mut seen = HashSet::new();
    for _ in 0..MAX_HOPS {
        if !seen.insert(id) {
            return None;
        }
        let chat = chats.iter().find(|c| c.id == id)?;
        match chat.thread_id.as_deref() {
            Some(next) if next != id => id = next,
            _ => return Some(&chat.id),
        }
    }
    None
}

/// The Zapper whose captain conversation (current or historical) is `root`.
pub fn captain_of<'a>(root: &str, zappers: &'a [Zapper]) -> Option<&'a Zapper> {
    zappers.iter().find(|z| {
        z.coordinator_chat_id == root || z.previous_coordinator_chats.iter().any(|c| c == root)
    })
}

/// The Zapper that started or adopted the thread rooted at `root`, including
/// finished threads still linked to one of its issues.
pub fn worker_zapper<'a>(root: &str, zappers: &'a [Zapper]) -> Option<&'a Zapper> {
    zappers.iter().find(|z| {
        z.workers.iter().any(|w| w.chat_id == root)
            || z.issues.iter().any(|i| i.threads.iter().any(|t| t == root))
    })
}

/// A captain conversation's stable target when the captain itself is not in
/// view (it is hosted on another device): its stored policy, matched by the
/// `zapper-<id>-<n>` coordinator id shape and the conversation's host device.
pub fn stored_captain_target<'a>(
    root: &Chat,
    entries: &'a [AttentionEntry],
) -> Option<&'a AttentionTarget> {
    use crate::presentation::zapper_panel::zapper_thread_chat_id;
    use crate::zappers::{COORDINATOR_CHAT_PREFIX, legacy};
    if zapper_thread_chat_id(&root.id) {
        return None;
    }
    let rest = root
        .id
        .strip_prefix(COORDINATOR_CHAT_PREFIX)
        .or_else(|| root.id.strip_prefix(legacy::COORDINATOR_CHAT_PREFIX))?;
    entries.iter().map(|e| &e.target).find(|t| match t {
        AttentionTarget::Zapper {
            home_device_id,
            zapper_id,
        } => {
            home_device_id == &root.device_id
                && rest
                    .strip_prefix(zapper_id.as_str())
                    .and_then(|n| n.strip_prefix('-'))
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        }
        _ => false,
    })
}

/// Inputs every attention query needs.
#[derive(Clone, Copy)]
pub struct AttentionView<'a> {
    pub chats: &'a [Chat],
    pub zappers: &'a [Zapper],
    pub entries: &'a [AttentionEntry],
    pub bindings: &'a [ZapperBinding],
    /// Session rows, for waking a snooze on a new question, approval or
    /// failure ([`Self::woken`]). Empty means snoozes end only at `until`.
    pub sessions: &'a [Session],
}

impl<'a> AttentionView<'a> {
    pub fn new(
        chats: &'a [Chat],
        zappers: &'a [Zapper],
        preferences: &'a crate::SidebarPreferencesState,
    ) -> Self {
        Self {
            chats,
            zappers,
            entries: &preferences.attention,
            bindings: &preferences.zapper_bindings,
            sessions: &[],
        }
    }

    pub fn with_sessions(self, sessions: &'a [Session]) -> Self {
        Self { sessions, ..self }
    }

    fn quiet_target(&self, target: &AttentionTarget, now: DateTime<Utc>) -> bool {
        policy_for(self.entries, target).is_some_and(|p| self.policy_state(target, p, now).quiet())
    }

    /// Whether a conversation counts toward `target`: a tab of its thread,
    /// or (for a captain) a coordinator conversation or member thread.
    fn member_of(&self, chat_id: &str, target: &AttentionTarget) -> bool {
        let root = thread_root(chat_id, self.chats).unwrap_or(chat_id);
        match target {
            AttentionTarget::Thread { thread_id } => {
                root == thread_id && self.captain_target(root).is_none()
            }
            AttentionTarget::Zapper { .. } => {
                self.captain_target(root).as_ref() == Some(target)
                    || self.worker_captain(root).as_ref() == Some(target)
            }
            AttentionTarget::CloudWorkspace { .. } => false,
        }
    }

    /// When the first question, approval or failure that `policy` (a snooze
    /// stored for `target`) had not seen reached one of `target`'s
    /// conversations, if one did. With `seen_urgent`, each session's marker
    /// is ordered only against the chooser's marker for that session's own
    /// host (same clock, millisecond precision); a host absent from it is
    /// unseen, so any marker there counts. Only a legacy snooze without
    /// `seen_urgent` compares markers with its client-clock `since`. An event
    /// already seen when the snooze was chosen never counts; routine
    /// completions never do. A session keeps only its latest marker, so a
    /// later event on it replaces the earlier wake time this returns (the
    /// snooze stays woken, but the original wake time is not recoverable).
    pub fn woken(
        &self,
        target: &AttentionTarget,
        policy: &AttentionPolicy,
    ) -> Option<DateTime<Utc>> {
        let AttentionPolicy::Snoozed {
            since, seen_urgent, ..
        } = policy
        else {
            return None;
        };
        if since.is_none() && seen_urgent.is_none() {
            return None;
        }
        self.sessions
            .iter()
            .filter_map(|s| {
                let at = s.last_urgent_at?;
                let unseen = match seen_urgent {
                    Some(seen) => seen.get(&s.device_id).is_none_or(|seen| {
                        seen.is_none_or(|seen| at.timestamp_millis() > seen.timestamp_millis())
                    }),
                    None => since.is_some_and(|since| at > since),
                };
                (unseen && self.member_of(&s.chat_id, target)).then_some(at)
            })
            .min()
    }

    /// What `policy` (stored for `target`) shows now: its clock-derived state,
    /// except that a snooze woken by an unseen urgent event is Active.
    /// Derived only; nothing is written when a snooze wakes.
    pub fn policy_state(
        &self,
        target: &AttentionTarget,
        policy: &AttentionPolicy,
        now: DateTime<Utc>,
    ) -> AttentionState {
        let state = policy.state(now);
        if matches!(state, AttentionState::Snoozed { .. }) && self.woken(target, policy).is_some() {
            return AttentionState::Active;
        }
        state
    }

    /// The captain whose coordinator conversation `root` is: the live catalog,
    /// else the trusted synced binding, else the stored captain policy (for a
    /// captain hosted on a device that is offline right now).
    pub fn captain_target(&self, root: &str) -> Option<AttentionTarget> {
        if let Some(z) = captain_of(root, self.zappers) {
            return Some(AttentionTarget::zapper(z));
        }
        if let Some(b) = binding_for(self.bindings, root)
            && b.role == ZapperRole::Captain
        {
            return Some(b.captain());
        }
        let chat = self.chats.iter().find(|c| c.id == root)?;
        stored_captain_target(chat, self.entries).cloned()
    }

    /// The captain a worker thread rooted at `root` belongs to.
    pub fn worker_captain(&self, root: &str) -> Option<AttentionTarget> {
        if let Some(z) = worker_zapper(root, self.zappers) {
            return Some(AttentionTarget::zapper(z));
        }
        binding_for(self.bindings, root)
            .filter(|b| b.role == ZapperRole::Worker)
            .map(ZapperBinding::captain)
    }

    /// The stable target a chat's Snooze/Settle/Reopen acts on: its captain
    /// for coordinator conversations, else its thread root. `None` for a
    /// broken graph, or a coordinator conversation whose captain cannot be
    /// identified (never repurposed as a thread target).
    pub fn target(&self, chat_id: &str) -> Option<AttentionTarget> {
        let root = thread_root(chat_id, self.chats)?;
        if let Some(captain) = self.captain_target(root) {
            return Some(captain);
        }
        if coordinator_shaped(root) {
            return None;
        }
        Some(AttentionTarget::thread(root))
    }

    /// Whether a chat is (a tab of) a Zapper worker thread.
    pub fn is_worker(&self, chat_id: &str) -> bool {
        let root = thread_root(chat_id, self.chats).unwrap_or(chat_id);
        self.worker_captain(root).is_some()
            || crate::presentation::zapper_panel::zapper_thread_chat_id(root)
    }

    /// The explicit policy that silences `chat_id`, if any: its own thread or
    /// captain, the captain of a worker thread, or any parent conversation
    /// it hangs off. Bounded and cycle-safe.
    pub fn quiet_source(&self, chat_id: &str, now: DateTime<Utc>) -> Option<AttentionTarget> {
        let mut stack = vec![chat_id];
        let mut seen = HashSet::new();
        while let Some(id) = stack.pop() {
            if seen.len() >= MAX_HOPS || !seen.insert(id) {
                continue;
            }
            let root = thread_root(id, self.chats).unwrap_or(id);
            let own = self
                .captain_target(root)
                .unwrap_or_else(|| AttentionTarget::thread(root));
            if self.quiet_target(&own, now) {
                return Some(own);
            }
            if let Some(captain) = self.worker_captain(root)
                && self.quiet_target(&captain, now)
            {
                return Some(captain);
            }
            for chat in [id, root] {
                if let Some(parent) = self
                    .chats
                    .iter()
                    .find(|c| c.id == chat)
                    .and_then(|c| c.parent_chat_id.as_deref())
                {
                    stack.push(parent);
                }
            }
        }
        None
    }

    pub fn quiet(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        self.quiet_source(chat_id, now).is_some()
    }

    /// Every stable target whose policy can silence `chat_id` (the same walk
    /// as [`Self::quiet_source`], without stopping at the first quiet one).
    fn consulted_targets(&self, chat_id: &str) -> Vec<AttentionTarget> {
        let mut out = Vec::new();
        let mut stack = vec![chat_id];
        let mut seen = HashSet::new();
        while let Some(id) = stack.pop() {
            if seen.len() >= MAX_HOPS || !seen.insert(id) {
                continue;
            }
            let root = thread_root(id, self.chats).unwrap_or(id);
            out.push(
                self.captain_target(root)
                    .unwrap_or_else(|| AttentionTarget::thread(root)),
            );
            out.extend(self.worker_captain(root));
            for chat in [id, root] {
                if let Some(parent) = self
                    .chats
                    .iter()
                    .find(|c| c.id == chat)
                    .and_then(|c| c.parent_chat_id.as_deref())
                {
                    stack.push(parent);
                }
            }
        }
        out
    }

    /// The alert gate plus fingerprints of the attention inputs behind it.
    /// `policies` covers every consulted target's policy identity and the
    /// membership that decides which targets are consulted; `generation` adds each policy's time-derived quiet state.
    /// `since` is when the consulted snoozes stopped silencing the chat: per
    /// snooze, the earlier of just before the first unseen urgent event that
    /// woke it and its passed deadline (an event after the deadline is not a
    /// wake), then the latest of those across policies. Baselines use it as a
    /// boundary only when `policies` is unchanged (a pure expiry or wake).
    pub fn alert_gate(&self, chat_id: &str, now: DateTime<Utc>) -> crate::notifications::AlertGate {
        use std::hash::{Hash, Hasher};
        let mut policies = std::hash::DefaultHasher::new();
        let allowed = self.alerts(chat_id, now);
        let mut quiet_flags = Vec::new();
        let mut since: Option<DateTime<Utc>> = None;
        for target in self.consulted_targets(chat_id) {
            target.hash(&mut policies);
            match policy_for(self.entries, &target) {
                Some(policy) => {
                    policy.change_id().hash(&mut policies);
                    quiet_flags.push(self.policy_state(&target, policy, now).quiet());
                    if let AttentionPolicy::Snoozed { until, .. } = policy {
                        // The waking event itself may cue, hence 1 ms before.
                        let woke = self
                            .woken(&target, policy)
                            .filter(|woke| woke < until)
                            .map(|woke| woke - chrono::TimeDelta::milliseconds(1));
                        let expired = (*until <= now).then_some(*until);
                        let ended = match (woke, expired) {
                            (Some(woke), Some(expired)) => Some(woke.min(expired)),
                            (woke, expired) => woke.or(expired),
                        };
                        since = since.max(ended);
                    }
                }
                None => 0u8.hash(&mut policies),
            }
        }
        let policies = policies.finish();
        let mut generation = std::hash::DefaultHasher::new();
        (policies, quiet_flags).hash(&mut generation);
        crate::notifications::AlertGate {
            allowed,
            generation: generation.finish(),
            policies,
            since: allowed.then_some(since).flatten(),
        }
    }

    /// The chat's own displayed state (its target's policy, not inherited).
    pub fn own_state(&self, chat_id: &str, now: DateTime<Utc>) -> AttentionState {
        self.target(chat_id)
            .and_then(|t| policy_for(self.entries, &t).map(|p| self.policy_state(&t, p, now)))
            .unwrap_or(AttentionState::Active)
    }

    /// Whether a chat may take a row in sidebar routes (regular lists, pins,
    /// sections and projects). Detail views, search and Zapper views ignore
    /// this.
    pub fn sidebar_row(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        !self.quiet(chat_id, now)
    }

    /// The single human-alert gate (sounds, banners, badges, aggregate
    /// indicators). Callers keep advancing their notification baselines when
    /// this is false so nothing replays when attention returns.
    pub fn alerts(&self, chat_id: &str, now: DateTime<Utc>) -> bool {
        let Some(chat) = self.chats.iter().find(|c| c.id == chat_id) else {
            return false;
        };
        // Archived conversations, side chats, MCP-spawned children and voice
        // orchestrators never alert on their own, in either mode.
        if chat.archived || !chat.is_top_level() {
            return false;
        }
        if thread_root(chat_id, self.chats)
            .and_then(|root| self.chats.iter().find(|c| c.id == root))
            .is_some_and(|root| root.archived)
        {
            return false;
        }
        !self.quiet(chat_id, now)
    }

    /// Earliest snooze deadline still ahead: the one moment client state must
    /// be recomputed. Clients keep exactly one timer for it.
    pub fn next_deadline(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        next_deadline(self.entries, now)
    }
}

/// A coordinator-shaped conversation id (`zapper-<id>-<n>`, legacy `zot-…`)
/// that is not a worker thread id. Such a conversation belongs to a captain
/// and is never a thread target, even when the captain cannot be resolved.
pub fn coordinator_shaped(chat_id: &str) -> bool {
    crate::presentation::zapper_panel::zapper_chat_id(chat_id)
        && !crate::presentation::zapper_panel::zapper_thread_chat_id(chat_id)
}

/// The longest delay a client should arm a single timer for. Deadlines further
/// out are re-armed on wake; nothing is written either way.
pub const MAX_TIMER_DELAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// How long to sleep before re-reading the clock for `deadline`: never
/// negative, never longer than [`MAX_TIMER_DELAY`], so a far-future deadline
/// can neither overflow a platform timer nor an `Instant` addition.
pub fn timer_delay(deadline: DateTime<Utc>, now: DateTime<Utc>) -> std::time::Duration {
    (deadline - now)
        .to_std()
        .unwrap_or_default()
        .min(MAX_TIMER_DELAY)
}

pub fn next_deadline(entries: &[AttentionEntry], now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    entries
        .iter()
        .filter_map(|e| e.policy.pending_deadline(now))
        .min()
}

/// Whether a cloud workspace is quiet for this user.
pub fn cloud_workspace_quiet(
    entries: &[AttentionEntry],
    workspace_id: &str,
    now: DateTime<Utc>,
) -> bool {
    policy_for(
        entries,
        &AttentionTarget::CloudWorkspace {
            workspace_id: workspace_id.into(),
        },
    )
    .is_some_and(|p| p.quiet(now))
}

pub mod changes;

#[cfg(test)]
pub(crate) mod tests;
