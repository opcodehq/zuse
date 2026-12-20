//! Per-group metadata and one membership register per thread. Concurrent moves
//! can never place a thread in two groups, and group membership stays
//! orthogonal to Pinned / Active / Working / Snoozed / Settled.
use super::*;
use zuse_protocol::{
    MAX_THREAD_GROUPS, ThreadGroup, ThreadGroupChange, normalize_thread_group_color,
    normalize_thread_group_icon, normalize_thread_group_name, pin_order_key_between,
    section_insert_index, valid_pin_order_key, valid_thread_group_id,
    valid_thread_group_session_id,
};

const GROUPS: &str = "threadGroups";
const MEMBERS: &str = "threadGroupMembers";

impl RegistryDoc {
    pub(super) fn thread_groups(&self) -> Vec<ThreadGroup> {
        let mut rows = self.overlay_rows(GROUPS);
        rows.retain(|row| row.fields.get("deleted").and_then(Value::as_bool) != Some(true));
        rows.sort_by(|a, b| {
            a.fields
                .get("createdAt")
                .and_then(Value::as_str)
                .cmp(&b.fields.get("createdAt").and_then(Value::as_str))
                .then(a.id.cmp(&b.id))
        });
        rows.into_iter()
            .filter_map(|row| {
                let name = row.fields.get("name")?.as_str()?.to_owned();
                let icon = row
                    .fields
                    .get("icon")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let color = row
                    .fields
                    .get("color")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let session_ids = self
                    .thread_group_members(&row.id)
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect();
                Some(ThreadGroup {
                    id: row.id,
                    name,
                    icon,
                    color,
                    session_ids,
                })
            })
            .collect()
    }

    fn thread_group_members(&self, group_id: &str) -> Vec<(String, Option<String>)> {
        let mut members: Vec<_> = self
            .overlay_rows(MEMBERS)
            .into_iter()
            .filter(|r| {
                r.fields
                    .get("groupId")
                    .and_then(Value::as_str)
                    .is_some_and(|gid| gid == group_id)
            })
            .map(|r| {
                let key = r
                    .fields
                    .get("orderKey")
                    .and_then(Value::as_str)
                    .filter(|key| valid_pin_order_key(key))
                    .filter(|_| r.clocks.get("orderKey") >= r.clocks.get("groupId"))
                    .map(str::to_owned);
                (r.id, key)
            })
            .collect();
        members.sort_by(|a, b| match (&a.1, &b.1) {
            (Some(x), Some(y)) => x.cmp(y).then(a.0.cmp(&b.0)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.0.cmp(&b.0),
        });
        members
    }

    fn place_in_thread_group(
        &mut self,
        group_id: &str,
        session_id: &str,
        after: &Option<String>,
        before: &Option<String>,
    ) -> Result<(String, String), DocError> {
        let mut members = self.thread_group_members(group_id);
        members.retain(|(id, _)| id != session_id);
        if members.iter().any(|(_, key)| key.is_none()) {
            let mut lower: Option<String> = None;
            for (id, key) in &mut members {
                let hlc = self.next_hlc();
                let next = pin_order_key_between(lower.as_deref(), None, &hlc)
                    .map_err(|e| DocError::Schema(e.into()))?;
                self.enqueue_ops(vec![RowOp {
                    kind: MEMBERS.into(),
                    id: id.clone(),
                    op: OpKind::Upsert,
                    set: Some(fields([("orderKey", json!(next))])),
                    hlc,
                    clocks: None,
                }]);
                *key = Some(next.clone());
                lower = Some(next);
            }
        }
        let ids: Vec<String> = members.iter().map(|(id, _)| id.clone()).collect();
        let index = section_insert_index(&ids, after, before);
        let lower = index
            .checked_sub(1)
            .and_then(|i| members.get(i))
            .and_then(|(_, key)| key.as_deref());
        let upper = members.get(index).and_then(|(_, key)| key.as_deref());
        let hlc = self.next_hlc();
        let key =
            pin_order_key_between(lower, upper, &hlc).map_err(|e| DocError::Schema(e.into()))?;
        Ok((key, hlc))
    }

    fn write_thread_group_placement(
        &mut self,
        session_id: &str,
        group_id: &str,
        after: &Option<String>,
        before: &Option<String>,
    ) -> Result<(), DocError> {
        self.observe_sidebar_row(MEMBERS, session_id);
        let (key, hlc) = self.place_in_thread_group(group_id, session_id, after, before)?;
        self.enqueue_ops(vec![RowOp {
            kind: MEMBERS.into(),
            id: session_id.into(),
            op: OpKind::Upsert,
            set: Some(fields([
                ("groupId", json!(group_id)),
                ("orderKey", json!(key)),
            ])),
            hlc,
            clocks: None,
        }]);
        Ok(())
    }

    fn clear_thread_group_membership(&mut self, session_id: &str) {
        self.observe_sidebar_row(MEMBERS, session_id);
        self.write(
            MEMBERS,
            session_id,
            OpKind::Upsert,
            fields([("groupId", json!(""))]),
        );
    }

    fn live_thread_group(&self, id: &str) -> bool {
        self.overlay_row(GROUPS, id)
            .is_some_and(|r| r.fields.get("deleted").and_then(Value::as_bool) != Some(true))
    }

    pub(super) fn change_thread_group(
        &mut self,
        change: &ThreadGroupChange,
    ) -> Result<(), DocError> {
        use ThreadGroupChange::*;
        self.initialize_sidebar_pins();
        match change {
            Create {
                id,
                name,
                icon,
                color,
                session_ids,
            } => {
                let Some(name) = normalize_thread_group_name(name) else {
                    return Err(DocError::Schema("Invalid thread group name".into()));
                };
                if !valid_thread_group_id(id)
                    || session_ids
                        .iter()
                        .any(|sid| !valid_thread_group_session_id(sid))
                {
                    return Err(DocError::Schema("Invalid thread group ID or member".into()));
                }
                if self.overlay_row(GROUPS, id).is_none() {
                    if self.thread_groups().len() >= MAX_THREAD_GROUPS {
                        return Err(DocError::Schema(
                            "You can create up to 200 thread groups".into(),
                        ));
                    }
                    let created = self.next_hlc();
                    let icon = normalize_thread_group_icon(icon.as_deref()).unwrap_or_default();
                    let color = normalize_thread_group_color(color.as_deref()).unwrap_or_default();
                    self.write(
                        GROUPS,
                        id,
                        OpKind::Upsert,
                        fields([
                            ("name", json!(name)),
                            ("icon", json!(icon)),
                            ("color", json!(color)),
                            ("deleted", json!(false)),
                            ("createdAt", json!(created)),
                        ]),
                    );
                }
                if self.live_thread_group(id) {
                    for sid in session_ids {
                        self.write_thread_group_placement(sid, id, &None, &None)?;
                    }
                }
            }
            Update {
                id,
                name,
                icon,
                color,
            } => {
                let Some(name) = normalize_thread_group_name(name) else {
                    return Err(DocError::Schema("Invalid thread group name".into()));
                };
                if !valid_thread_group_id(id) {
                    return Err(DocError::Schema("Invalid thread group ID".into()));
                }
                if self.live_thread_group(id) {
                    self.observe_sidebar_row(GROUPS, id);
                    let icon = normalize_thread_group_icon(icon.as_deref()).unwrap_or_default();
                    let color = normalize_thread_group_color(color.as_deref()).unwrap_or_default();
                    self.write(
                        GROUPS,
                        id,
                        OpKind::Upsert,
                        fields([
                            ("name", json!(name)),
                            ("icon", json!(icon)),
                            ("color", json!(color)),
                        ]),
                    );
                }
            }
            Dissolve { id } => {
                if !valid_thread_group_id(id) {
                    return Err(DocError::Schema("Invalid thread group ID".into()));
                }
                self.observe_sidebar_row(GROUPS, id);
                let members: Vec<String> = self
                    .thread_group_members(id)
                    .into_iter()
                    .map(|(sid, _)| sid)
                    .collect();
                for sid in members {
                    self.clear_thread_group_membership(&sid);
                }
                self.write(
                    GROUPS,
                    id,
                    OpKind::Upsert,
                    fields([("deleted", json!(true))]),
                );
            }
            Assign {
                session_id,
                group_id,
                after,
                before,
            } => {
                if !valid_thread_group_session_id(session_id)
                    || group_id
                        .as_ref()
                        .is_some_and(|gid| !valid_thread_group_id(gid))
                    || [after, before]
                        .into_iter()
                        .flatten()
                        .any(|anchor| !valid_thread_group_session_id(anchor))
                {
                    return Err(DocError::Schema("Invalid thread group membership".into()));
                }
                match group_id {
                    Some(gid) => {
                        if !self.live_thread_group(gid) {
                            return Err(DocError::Schema("Thread group no longer exists".into()));
                        }
                        self.write_thread_group_placement(session_id, gid, after, before)?;
                    }
                    None => {
                        self.clear_thread_group_membership(session_id);
                    }
                }
            }
        }
        Ok(())
    }
}
