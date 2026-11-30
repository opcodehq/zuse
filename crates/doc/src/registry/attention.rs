//! Durable attention preferences: one atomic `policy` field per stable target
//! in the user's `preferences` rows, plus the worker sidebar mode. Separate
//! from chat/session rows, so chat upserts, execution and archive writes can
//! never clobber a choice (and vice versa).
use super::*;
use zuse_protocol::attention::{CONFLICT_MESSAGE, validate_policy};
use zuse_protocol::zappers::Zapper;
use zuse_protocol::{
    AttentionChange, AttentionEntry, AttentionPolicy, AttentionTarget, AttentionView,
    WorkerSidebarMode, ZapperBinding,
};

pub const WORKER_SIDEBAR_MODE_ID: &str = "workerSidebarMode";

/// Preference rows that a push decision for a session depends on.
pub(super) fn gates_notifications(op: &RowOp) -> bool {
    op.kind == KIND_PREFERENCES
        && (op.id == WORKER_SIDEBAR_MODE_ID
            || op.id.starts_with("attention:")
            || op.id.starts_with(ZapperBinding::REGISTRY_PREFIX))
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttentionError {
    #[error("{0}")]
    Invalid(&'static str),
    /// The caller's precondition no longer holds (stale Undo, replay after a
    /// newer choice, or a change made elsewhere since the caller looked).
    #[error("{}", CONFLICT_MESSAGE)]
    Conflict,
}

/// What a successful change did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionOutcome {
    Written,
    /// The identical change was already applied (a retried request).
    AlreadyApplied,
}

impl RegistryDoc {
    pub fn attention_preferences(&self) -> Vec<AttentionEntry> {
        let mut entries: Vec<_> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter_map(|row| {
                let target = AttentionTarget::from_registry_id(&row.id)?;
                let policy = serde_json::from_value(row.fields.get("policy")?.clone()).ok()?;
                Some(AttentionEntry { target, policy })
            })
            .collect();
        entries.sort_by_cached_key(|e| e.target.registry_id());
        entries
    }

    pub fn attention_policy(&self, target: &AttentionTarget) -> Option<AttentionPolicy> {
        let row = self.overlay_row(KIND_PREFERENCES, &target.registry_id())?;
        serde_json::from_value(row.fields.get("policy")?.clone()).ok()
    }

    pub fn worker_sidebar_mode(&self) -> WorkerSidebarMode {
        self.overlay_row(KIND_PREFERENCES, WORKER_SIDEBAR_MODE_ID)
            .and_then(|row| serde_json::from_value(row.fields.get("mode")?.clone()).ok())
            .unwrap_or_default()
    }

    pub fn set_worker_sidebar_mode(&mut self, mode: WorkerSidebarMode) {
        if self.worker_sidebar_mode() == mode {
            return;
        }
        self.observe_sidebar_row(KIND_PREFERENCES, WORKER_SIDEBAR_MODE_ID);
        self.write(
            KIND_PREFERENCES,
            WORKER_SIDEBAR_MODE_ID,
            OpKind::Upsert,
            fields([("mode", json!(mode))]),
        );
    }

    /// Apply one conditional change. The caller validates that the target
    /// exists in its scope; this checks identity, deadline and precondition.
    pub fn change_attention(
        &mut self,
        change: &AttentionChange,
        now: DateTime<Utc>,
    ) -> Result<AttentionOutcome, AttentionError> {
        change.target.validate().map_err(AttentionError::Invalid)?;
        if !zuse_protocol::attention::valid_change_id(change.policy.change_id()) {
            return Err(AttentionError::Invalid("Invalid attention change ID"));
        }
        let current = self.attention_policy(&change.target);
        // A retried request is a no-op even after its snooze expired.
        if current.as_ref() == Some(&change.policy) {
            return Ok(AttentionOutcome::AlreadyApplied);
        }
        if current.as_ref().map(AttentionPolicy::change_id) != change.expected_change_id.as_deref()
            || current
                .as_ref()
                .is_some_and(|p| p.change_id() == change.policy.change_id())
        {
            return Err(AttentionError::Conflict);
        }
        validate_policy(&change.policy, now).map_err(AttentionError::Invalid)?;
        self.write_attention(&change.target, &change.policy);
        Ok(AttentionOutcome::Written)
    }

    fn write_attention(&mut self, target: &AttentionTarget, policy: &AttentionPolicy) {
        let key = target.registry_id();
        // Order after every clock already observed on this row, including a
        // device whose wall clock runs ahead of ours.
        self.observe_sidebar_row(KIND_PREFERENCES, &key);
        self.write(
            KIND_PREFERENCES,
            &key,
            OpKind::Upsert,
            fields([("policy", json!(policy))]),
        );
    }

    /// Return a quiet target to Active: explicit Reopen/unarchive, or a human
    /// message the engine accepted. Automatic traffic never calls this.
    /// Returns whether anything was written.
    pub fn reopen_attention(&mut self, target: &AttentionTarget, now: DateTime<Utc>) -> bool {
        if !self.attention_policy(target).is_some_and(|p| p.quiet(now)) {
            return false;
        }
        let hlc = self.next_hlc();
        let change_id: String = format!("reopen-{hlc}")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .take(128)
            .collect();
        self.write_attention(target, &AttentionPolicy::Active { change_id });
        true
    }

    /// Remove a deleted target's policy. Writes nothing when none is stored.
    /// A deleted captain also drops the bindings that point at it.
    pub fn delete_attention(&mut self, target: &AttentionTarget) -> bool {
        let mut keys = Vec::new();
        let key = target.registry_id();
        if self.overlay_row(KIND_PREFERENCES, &key).is_some() {
            keys.push(key);
        }
        if matches!(target, AttentionTarget::Zapper { .. }) {
            keys.extend(
                self.zapper_bindings()
                    .into_iter()
                    .filter(|b| &b.captain() == target)
                    .map(|b| ZapperBinding::registry_id(&b.chat_id)),
            );
        }
        if keys.is_empty() {
            return false;
        }
        let keys: Vec<(&str, &str)> = keys
            .iter()
            .map(|k| (KIND_PREFERENCES, k.as_str()))
            .collect();
        self.delete_row_ops(&keys);
        true
    }

    /// Trusted conversation→Zapper links (see [`ZapperBinding`]).
    pub fn zapper_bindings(&self) -> Vec<ZapperBinding> {
        let mut bindings: Vec<ZapperBinding> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter_map(|row| {
                let chat_id = row.id.strip_prefix(ZapperBinding::REGISTRY_PREFIX)?;
                let binding: ZapperBinding =
                    serde_json::from_value(row.fields.get("binding")?.clone()).ok()?;
                (binding.chat_id == chat_id && binding.valid()).then_some(binding)
            })
            .collect();
        bindings.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
        bindings
    }

    /// Project bindings from an authoritative source. Only conversations that
    /// exist get one, and only missing or changed bindings are written, so a
    /// steady catalog costs nothing. Returns whether anything was written.
    pub fn sync_zapper_bindings(&mut self, bindings: &[ZapperBinding]) -> bool {
        let missing = self.missing_zapper_bindings(bindings);
        let wrote = !missing.is_empty();
        for binding in missing {
            let key = ZapperBinding::registry_id(&binding.chat_id);
            self.observe_sidebar_row(KIND_PREFERENCES, &key);
            self.write(
                KIND_PREFERENCES,
                &key,
                OpKind::Upsert,
                fields([("binding", json!(binding))]),
            );
        }
        wrote
    }

    /// The bindings [`Self::sync_zapper_bindings`] would write.
    pub fn missing_zapper_bindings<'b>(
        &self,
        bindings: &'b [ZapperBinding],
    ) -> Vec<&'b ZapperBinding> {
        let current = self.zapper_bindings();
        bindings
            .iter()
            .filter(|b| {
                b.valid() && !current.contains(b) && self.row_exists(KIND_CHATS, &b.chat_id)
            })
            .collect()
    }

    /// Drop a deleted conversation's thread policy and binding.
    pub(super) fn delete_chat_attention(&mut self, chat_id: &str) {
        self.delete_attention(&AttentionTarget::thread(chat_id));
        let key = ZapperBinding::registry_id(chat_id);
        if self.overlay_row(KIND_PREFERENCES, &key).is_some() {
            self.delete_row_ops(&[(KIND_PREFERENCES, &key)]);
        }
    }

    /// The stable target a conversation's attention belongs to, resolved with
    /// the live captain catalog this engine has, the synced bindings and the
    /// stored captain policies (the same resolver every client uses).
    pub fn chat_attention_target(
        &self,
        chat_id: &str,
        zappers: &[Zapper],
    ) -> Option<AttentionTarget> {
        let chats = self.read_chats().ok()?;
        let entries = self.attention_preferences();
        let bindings = self.zapper_bindings();
        AttentionView {
            chats: &chats,
            zappers,
            entries: &entries,
            bindings: &bindings,
            worker_mode: WorkerSidebarMode::default(),
        }
        .target(chat_id)
    }

    /// Return a conversation's stable target to Active (accepted human message
    /// or explicit restore). Returns whether anything was written.
    pub fn reopen_chat_attention(
        &mut self,
        chat_id: &str,
        zappers: &[Zapper],
        now: DateTime<Utc>,
    ) -> bool {
        self.chat_attention_target(chat_id, zappers)
            .is_some_and(|target| self.reopen_attention(&target, now))
    }
}
