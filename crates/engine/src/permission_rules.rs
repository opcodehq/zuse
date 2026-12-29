//! Saved answers to approvals: exact ones and categories, for a project or one
//! chat. Evaluation and durable audit happen on the host.
mod grants;
mod operands;
mod shell;

use crate::{EngineError, new_id, now_ms, sessions::Covered};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use zuse_protocol::{SandboxLevel, permission::*};

type Result<T> = std::result::Result<T, EngineError>;

/// The posture an approval is decided under: the chat's access level plus
/// its plan-mode flag. Plan mode denies every escalation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunPosture {
    pub sandbox: SandboxLevel,
    pub plan: bool,
}
impl RunPosture {
    pub const PLAN: Self = Self {
        sandbox: SandboxLevel::WorkspaceWrite,
        plan: true,
    };
    pub fn of(request: &zuse_protocol::RunRequest) -> Self {
        Self {
            sandbox: request.sandbox,
            plan: request.plan,
        }
    }
}
impl From<SandboxLevel> for RunPosture {
    fn from(sandbox: SandboxLevel) -> Self {
        Self {
            sandbox,
            plan: false,
        }
    }
}
fn error(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(format!("permission rules: {e}"))
}

#[derive(Clone)]
pub struct PermissionRules {
    path: PathBuf,
}
impl PermissionRules {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().into(),
        }
    }
    fn db(&self) -> Result<Connection> {
        let db = Connection::open(&self.path).map_err(error)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(error)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS permission_rules (
            id TEXT PRIMARY KEY, project TEXT NOT NULL, chat TEXT NOT NULL,
            tool TEXT NOT NULL, input TEXT NOT NULL, effect TEXT NOT NULL,
            created INTEGER NOT NULL, updated INTEGER NOT NULL,
            UNIQUE(project,chat,tool,input));
            CREATE TABLE IF NOT EXISTS permission_audit (
            seq INTEGER PRIMARY KEY, project TEXT NOT NULL, at INTEGER NOT NULL,
            chat TEXT NOT NULL, tool TEXT NOT NULL, decision TEXT NOT NULL,
            source TEXT NOT NULL, rule_id TEXT, details TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS permission_audit_project ON permission_audit(project,seq DESC);",
        )
        .map_err(error)?;
        Ok(db)
    }
    pub fn snapshot(&self, project: &str, chat: &str) -> Result<PermissionSnapshot> {
        let db = self.db()?;
        let mut statement = db.prepare("SELECT id,project,chat,tool,input,effect,created,updated FROM permission_rules WHERE project=? AND (chat='' OR chat=?) ORDER BY updated DESC,id").map_err(error)?;
        let rules = statement
            .query_map(params![project, chat], |r| {
                let chat: String = r.get(2)?;
                let input: String = r.get(4)?;
                let effect: String = r.get(5)?;
                Ok(PermissionRule {
                    id: r.get(0)?,
                    project: r.get(1)?,
                    chat_id: (!chat.is_empty()).then_some(chat),
                    tool: r.get(3)?,
                    input: serde_json::from_str(&input).unwrap_or_default(),
                    effect: stored_effect(&effect),
                    created_at: r.get(6)?,
                    updated_at: r.get(7)?,
                })
            })
            .map_err(error)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(error)?;
        let mut statement = db.prepare("SELECT at,chat,tool,decision,source,rule_id,details FROM permission_audit WHERE project=? ORDER BY seq DESC LIMIT 100").map_err(error)?;
        let activity = statement
            .query_map([project], |r| {
                Ok(PermissionAudit {
                    at: r.get(0)?,
                    chat_id: r.get(1)?,
                    tool: r.get(2)?,
                    decision: r.get(3)?,
                    source: r.get(4)?,
                    rule_id: r.get(5)?,
                    details: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
                })
            })
            .map_err(error)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(error)?;
        Ok(PermissionSnapshot {
            project: project.into(),
            rules,
            activity,
            running_access: None,
        })
    }
    /// Allow exactly this action from now on.
    pub fn save(&self, project: &str, chat: Option<&str>, approval: &ToolApproval) -> Result<()> {
        let rule = (rule_tool(approval).to_owned(), rule_input(approval));
        self.save_rules(project, chat, approval, &[rule])
    }
    /// Allow whole categories from now on, as the answer to `approval`.
    pub fn save_grants(
        &self,
        project: &str,
        chat: Option<&str>,
        approval: &ToolApproval,
        grants: &[PermissionGrant],
    ) -> Result<()> {
        let rules = grants
            .iter()
            .map(|grant| {
                Ok((
                    GRANT_TOOL.into(),
                    serde_json::to_value(grant).map_err(error)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        self.save_rules(project, chat, approval, &rules)
    }
    fn save_rules(
        &self,
        project: &str,
        chat: Option<&str>,
        approval: &ToolApproval,
        rules: &[(String, serde_json::Value)],
    ) -> Result<()> {
        if forced(approval) {
            return Err(error("This action requires approval each time"));
        }
        let mut db = self.db()?;
        let tx = db.transaction().map_err(error)?;
        let at = now_ms();
        for (tool, input) in rules {
            let rule_id: String = tx.query_row("INSERT INTO permission_rules(id,project,chat,tool,input,effect,created,updated) VALUES (?,?,?,?,?,'allow',?,?) ON CONFLICT(project,chat,tool,input) DO UPDATE SET effect='allow',updated=excluded.updated RETURNING id", params![new_id(),project,chat.unwrap_or(""),tool,input_key(input),at,at], |r| r.get(0)).map_err(error)?;
            audit(
                &tx,
                project,
                chat.unwrap_or(""),
                &approval.tool,
                "allow",
                "rule saved",
                Some(&rule_id),
                serde_json::json!({"chatScope":chat,"inputHash":input_hash(&approval.input)}),
            )?;
        }
        tx.commit().map_err(error)
    }
    pub fn edit(
        &self,
        project: &str,
        owner_chat: &str,
        id: &str,
        effect: RuleEffect,
        chat_only: bool,
    ) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction().map_err(error)?;
        let tool:String=tx.query_row("SELECT tool FROM permission_rules WHERE project=? AND id=? AND (chat='' OR chat=?)",params![project,id,owner_chat],|r|r.get(0)).map_err(error)?;
        tx.execute(
            "UPDATE permission_rules SET effect=?,chat=?,updated=? WHERE id=?",
            params![
                match effect {
                    RuleEffect::Allow => "allow",
                    RuleEffect::Ask => "ask",
                    RuleEffect::Deny => "deny",
                },
                if chat_only { owner_chat } else { "" },
                now_ms(),
                id
            ],
        )
        .map_err(error)?;
        audit(
            &tx,
            project,
            owner_chat,
            &tool,
            &format!("{effect:?}"),
            "rule edited",
            Some(id),
            serde_json::json!({"chatScope":if chat_only {Some(owner_chat)}else{None},"effect":effect}),
        )?;
        tx.commit().map_err(error)
    }
    pub fn remove(&self, project: &str, chat: &str, id: &str) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction().map_err(error)?;
        let tool:String=tx.query_row("SELECT tool FROM permission_rules WHERE project=? AND id=? AND (chat='' OR chat=?)",params![project,id,chat],|r|r.get(0)).map_err(error)?;
        tx.execute("DELETE FROM permission_rules WHERE id=?", [id])
            .map_err(error)?;
        audit(
            &tx,
            project,
            chat,
            &tool,
            "removed",
            "rule removed",
            Some(id),
            serde_json::json!({"requestedBy":chat}),
        )?;
        tx.commit().map_err(error)
    }
    /// Records an approval the engine gave by itself: `source` says why.
    fn record_engine(
        &self,
        project: &str,
        chat: &str,
        approval: &ToolApproval,
        source: &str,
    ) -> Result<()> {
        audit(
            &self.db()?,
            project,
            chat,
            &approval.tool,
            "allow",
            source,
            None,
            serde_json::json!({"inputHash": input_hash(&approval.input)}),
        )
    }
    /// None means ask.
    pub fn decide(
        &self,
        project: &str,
        chat: &str,
        mode: impl Into<RunPosture>,
        approval: &ToolApproval,
    ) -> Result<Option<bool>> {
        let mode = mode.into();
        let db = self.db()?;
        let (decision, source, rule) = evaluate(&db, project, chat, mode, approval)?;
        audit(
            &db,
            project,
            chat,
            &approval.tool,
            match decision {
                Some(true) => "allow",
                Some(false) => "deny",
                None => "ask",
            },
            source,
            rule.as_deref(),
            serde_json::json!({"sandbox":mode.sandbox,"plan":mode.plan,"inputHash":input_hash(&approval.input)}),
        )?;
        Ok(decision)
    }
    /// Whether a rule allows this by now. Leaves no record.
    pub(crate) fn covers(
        &self,
        project: &str,
        chat: &str,
        mode: RunPosture,
        approval: &ToolApproval,
    ) -> Result<bool> {
        let (decision, ..) = evaluate(&self.db()?, project, chat, mode, approval)?;
        Ok(decision == Some(true))
    }
    pub fn record_answer(
        &self,
        project: &str,
        chat: &str,
        approval: &ToolApproval,
        allowed: bool,
        mode: RunPosture,
    ) -> Result<()> {
        audit(
            &self.db()?,
            project,
            chat,
            &approval.tool,
            if allowed { "allow" } else { "deny" },
            "user answer",
            None,
            serde_json::json!({"sandbox":mode.sandbox,"plan":mode.plan,"inputHash":input_hash(&approval.input)}),
        )
    }
}
fn stored_effect(effect: &str) -> RuleEffect {
    match effect {
        "allow" => RuleEffect::Allow,
        "deny" => RuleEffect::Deny,
        _ => RuleEffect::Ask,
    }
}
/// The decision, why, and the rule behind it. An exact rule goes before a
/// category, and a rule of the chat before one of the project.
fn evaluate(
    db: &Connection,
    project: &str,
    chat: &str,
    mode: RunPosture,
    approval: &ToolApproval,
) -> Result<(Option<bool>, &'static str, Option<String>)> {
    if mode.plan {
        return Ok((Some(false), "plan mode ceiling", None));
    }
    if forced(approval) {
        return Ok((None, "forced prompt", None));
    }
    let exact: Option<(String, String)> = db.query_row(
        "SELECT id,effect FROM permission_rules WHERE project=? AND (chat='' OR chat=?) AND tool=? AND input=? ORDER BY (chat<>'') DESC LIMIT 1",
        params![project,chat,rule_tool(approval),input_key(&rule_input(approval))],
        |r|Ok((r.get(0)?,r.get(1)?)),
    ).optional().map_err(error)?;
    let settled = match exact {
        Some((id, effect)) => Some((id, stored_effect(&effect))),
        None => {
            let mut statement = db.prepare("SELECT id,chat,input,effect FROM permission_rules WHERE project=? AND (chat='' OR chat=?) AND tool=?").map_err(error)?;
            let rows = statement
                .query_map(params![project, chat, GRANT_TOOL], |r| {
                    let (chat, input): (String, String) = (r.get(1)?, r.get(2)?);
                    let effect: String = r.get(3)?;
                    // A category a newer version saved covers nothing here.
                    let grant = serde_json::from_str(&input).ok();
                    let id = r.get(0)?;
                    Ok(grant.map(|grant| grants::GrantRule {
                        id,
                        grant,
                        effect: stored_effect(&effect),
                        in_chat: !chat.is_empty(),
                    }))
                })
                .map_err(error)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(error)?;
            let rules: Vec<_> = rows.into_iter().flatten().collect();
            grants::decide(approval, &rules).map(|rule| (rule.id.clone(), rule.effect))
        }
    };
    Ok(match settled {
        Some((id, effect)) => (
            match effect {
                RuleEffect::Allow => Some(true),
                RuleEffect::Deny => Some(false),
                RuleEffect::Ask => None,
            },
            "saved rule",
            Some(id),
        ),
        None => (None, "approval required", None),
    })
}
fn approval_payload(input: &serde_json::Value) -> &serde_json::Value {
    if input.get("harness").is_some() && input.get("cwd").is_some() && input.get("input").is_some()
    {
        &input["input"]
    } else {
        input
    }
}
fn file_body_fields(approval: &ToolApproval) -> Option<&'static [&'static str]> {
    let (path, fields): (&str, &'static [&'static str]) = match approval.tool.as_str() {
        "claude:Write" | "claude:Edit" | "claude:MultiEdit" => (
            "file_path",
            &[
                "content",
                "old_string",
                "new_string",
                "replace_all",
                "edits",
            ],
        ),
        "zuse:write_file" | "zuse:edit_file" | "zuse:multi_edit" => (
            "path",
            &[
                "content",
                "old_string",
                "new_string",
                "replace_all",
                "edits",
                "expected_hash",
            ],
        ),
        "pi:write" | "pi:edit" => ("path", &["content", "oldText", "newText"]),
        _ => return None,
    };
    approval_payload(&approval.input)
        .get(path)
        .and_then(serde_json::Value::as_str)?;
    Some(fields)
}
fn rule_tool(approval: &ToolApproval) -> &str {
    if file_body_fields(approval).is_some() {
        match approval.tool.split(':').next() {
            Some("claude") => "claude:file-write",
            Some("zuse") => "zuse:file-write",
            Some("pi") => "pi:file-write",
            _ => &approval.tool,
        }
    } else {
        &approval.tool
    }
}
/// Known schemas grant a file target or command, while retaining all other context.
/// Unclassified tools keep their complete input, including ACP tool kind.
fn rule_input(approval: &ToolApproval) -> serde_json::Value {
    let mut input = approval.input.clone();
    let wrapped = input.get("harness").is_some()
        && input.get("cwd").is_some()
        && input.get("input").is_some();
    let payload = if wrapped {
        input.get_mut("input").unwrap()
    } else {
        &mut input
    };
    let fields = file_body_fields(approval).or_else(|| {
        let command = payload.get("command")?;
        if !(command.is_string()
            || command.as_array().is_some_and(|parts| {
                !parts.is_empty() && parts.iter().all(serde_json::Value::is_string)
            }))
        {
            return None;
        }
        match approval.tool.as_str() {
            "claude:Bash" | "pi:bash" => Some(&["description", "timeout", "timeout_ms"]),
            "codex:item/commandExecution/requestApproval" => Some(&["reason"]),
            _ => None,
        }
    });
    if let (Some(fields), Some(payload)) = (fields, payload.as_object_mut()) {
        for field in fields {
            payload.remove(*field);
        }
    }
    input
}
pub(crate) fn declared_escalation(input: &serde_json::Value) -> bool {
    match input {
        serde_json::Value::Object(fields) => fields.iter().any(|(key, value)| match key.as_str() {
            "dangerouslyDisableSandbox" | "dangerously_disable_sandbox" if value == true => true,
            "sandbox_permissions" | "sandboxPermissions" if value == "require_escalated" => true,
            "additionalPermissions" | "grantRoot" | "networkApprovalContext"
                if !value.is_null() =>
            {
                true
            }
            "kind" if value == "switch_mode" || value == "switchMode" => true,
            _ => declared_escalation(value),
        }),
        serde_json::Value::Array(values) => values.iter().any(declared_escalation),
        _ => false,
    }
}

fn input_key(input: &serde_json::Value) -> String {
    fn canonical(input: &serde_json::Value) -> serde_json::Value {
        match input {
            serde_json::Value::Object(fields) => {
                let mut keys: Vec<_> = fields.keys().collect();
                keys.sort();
                serde_json::Value::Object(
                    keys.into_iter()
                        .map(|key| (key.clone(), canonical(&fields[key])))
                        .collect(),
                )
            }
            serde_json::Value::Array(values) => {
                serde_json::Value::Array(values.iter().map(canonical).collect())
            }
            value => value.clone(),
        }
    }
    canonical(input).to_string()
}
fn input_hash(input: &serde_json::Value) -> String {
    format!("{:x}", Sha256::digest(input_key(input).as_bytes()))
}

fn audit(
    db: &Connection,
    project: &str,
    chat: &str,
    tool: &str,
    decision: &str,
    source: &str,
    rule: Option<&str>,
    details: serde_json::Value,
) -> Result<()> {
    db.execute("INSERT INTO permission_audit(project,at,chat,tool,decision,source,rule_id,details) VALUES (?,?,?,?,?,?,?,?)",params![project,now_ms(),chat,tool,decision,source,rule,details.to_string()]).map_err(error)?;
    Ok(())
}
/// Persistent grants cannot silence credential, private, or plan-exit prompts.
pub fn forced(approval: &ToolApproval) -> bool {
    approval.force_prompt
        || declared_escalation(&approval.input)
        || grants::touches_credentials(approval)
}

impl crate::sessions::SessionsEngine {
    pub fn permission_rules(&self) -> PermissionRules {
        PermissionRules::new(self.permission_rules_path())
    }
    pub(crate) fn prepare_permission_input(
        &self,
        chat: &str,
        run: &str,
        questions: &mut Vec<zuse_protocol::UserInputQuestion>,
    ) -> Vec<zuse_protocol::UserInputAnswer> {
        let context = self.permission_context(chat, Some(run));
        let mut answers = Vec::new();
        questions.retain_mut(|question| {
            question.approval_prompt = question.approval.as_ref().map(|approval| ApprovalPrompt {
                persistent_allowed: false,
                choices: Vec::new(),
                action: PermissionAction::from_tool_input(&approval.tool, &approval.input),
                allow_label: approval.allow_label.clone(),
                deny_label: approval.deny_label.clone(),
            });
            let Some(approval) = question.approval.as_mut() else {
                return true;
            };
            let Some((project, cwd, mode)) = &context else {
                answers.push(zuse_protocol::UserInputAnswer {
                    question_id: question.id.clone(),
                    labels: vec![approval.deny_label.clone()], attachments: Vec::new(),
                });
                return false;
            };
            let Some(harness) = self.permission_harness(chat, run) else {
                answers.push(zuse_protocol::UserInputAnswer { question_id: question.id.clone(), labels: vec![approval.deny_label.clone()], attachments: Vec::new(), });
                return false;
            };
            // The host's own preparation step, run exactly as it was given,
            // is no decision for anyone in any chat.
            let preparation = !mode.plan
                && !approval.force_prompt
                && !declared_escalation(&approval.input)
                && self.runtime_command(&approval.tool, &approval.input);
            // One policy for every Intern chat, its threads' computers too.
            let routine = self.intern_chat(chat)
                && crate::interns::autonomy::engine_approves(&harness, *mode, approval);
            let plain = self.intern_chat(chat).then(|| crate::interns::autonomy::plain_question(approval)).flatten();
            // An agent can still ask with full access: the user said yes to
            // everything. Only what the agent itself holds back is left.
            let full_access = mode.sandbox == SandboxLevel::DangerFullAccess
                && !mode.plan
                && !approval.force_prompt;
            approval.input = serde_json::json!({"harness":harness,"cwd":cwd,"input":approval.input});
            let source = if preparation {
                "Runtime preparation"
            } else if routine {
                "Intern routine work"
            } else {
                "Full access"
            };
            // Approved only once it is on record; otherwise it asks as usual.
            if (preparation || routine || full_access)
                && self
                    .permission_rules()
                    .record_engine(project, chat, approval, source)
                    .inspect_err(|err| tracing::warn!(%err, "Approval could not be recorded"))
                    .is_ok()
            {
                answers.push(zuse_protocol::UserInputAnswer {
                    question_id: question.id.clone(),
                    labels: vec![approval.allow_label.clone()], attachments: Vec::new(),
                });
                return false;
            }
            // Provider labels must not impersonate the host's persistence choices.
            if question.options.iter().any(|label| label.starts_with(ALLOW_CHAT) || label.starts_with(ALLOW_PROJECT)) {
                approval.force_prompt = true;
            }
            // What an Intern still asks about is hard to take back, so its
            // owner decides it every time.
            if self.intern_chat(chat) {
                approval.force_prompt = true;
            }
            // Persist through this host, using one-time choices on the provider wire.
            question.options.retain(|label| label == &approval.allow_label || label == &approval.deny_label);
            let decision = self
                .permission_rules()
                .decide(project, chat, *mode, approval);
            match decision {
                Ok(Some(allowed)) => {
                    let allowed = allowed && self.permission_context(chat, Some(run)).is_some_and(|(_, _, current)| current == *mode);
                    answers.push(zuse_protocol::UserInputAnswer {
                        question_id: question.id.clone(),
                        labels: vec![if allowed {
                            approval.allow_label.clone()
                        } else {
                            approval.deny_label.clone()
                        }], attachments: Vec::new(),
                    });
                    false
                }
                Ok(None) => {
                    if let Some(plain) = plain {
                        question.question = plain;
                    }
                    if !forced(approval)
                        && !question.multi_select
                        && question.options.contains(&approval.allow_label)
                        && question.options.contains(&approval.deny_label)
                    {
                        let choices: Vec<_> = grants::choices(approval)
                            .into_iter()
                            .map(|(choice, _)| choice)
                            .chain([GrantChoice::exact()])
                            .collect();
                        for choice in &choices {
                            question
                                .options
                                .extend([choice.chat_label.clone(), choice.project_label.clone()]);
                        }
                        if let Some(prompt) = question.approval_prompt.as_mut() {
                            prompt.persistent_allowed = true;
                            prompt.choices = choices;
                        }
                    }
                    true
                }
                Err(err) => {
                    // Without a working audit store, never grant an unaudited action.
                    tracing::error!(%err,"Permission evaluation failed; declining action");
                    self.permission_failure(chat,run,"Could not read or audit approval rules. The action was declined. Open Saved permission rules to retry.");
                    answers.push(zuse_protocol::UserInputAnswer {
                        question_id: question.id.clone(),
                        labels: vec![approval.deny_label.clone()], attachments: Vec::new(),
                    });
                    false
                }
            }
        });
        answers
    }
    pub(crate) fn finish_permission_input(
        &self,
        chat: &str,
        run: &str,
        questions: &[zuse_protocol::UserInputQuestion],
        answers: Vec<zuse_protocol::UserInputAnswer>,
    ) -> Vec<zuse_protocol::UserInputAnswer> {
        let mut normalized = Vec::with_capacity(questions.len());
        let mut saved_for = None;
        for question in questions {
            let Some(approval) = &question.approval else {
                normalized.extend(
                    answers
                        .iter()
                        .filter(|answer| answer.question_id == question.id)
                        .cloned(),
                );
                continue;
            };
            let mut matching = answers
                .iter()
                .filter(|answer| answer.question_id == question.id);
            let labels = matching
                .next()
                .map(|answer| answer.labels.as_slice())
                .unwrap_or(&[]);
            let unambiguous = matching.next().is_none();
            let mut allowed = false;
            if let Some((project, _, mode)) = self.permission_context(chat, Some(run)) {
                if !mode.plan && unambiguous && labels.len() == 1 {
                    let label = &labels[0];
                    if label == &approval.allow_label {
                        allowed = true;
                    } else if label == &approval.deny_label {
                        allowed = false;
                    } else if question.options.contains(label)
                        && !forced(approval)
                        && let Some(saved) =
                            self.save_lasting_answer(&project, chat, approval, label)
                    {
                        match saved {
                            Ok(()) => {
                                allowed = true;
                                saved_for = Some(project.clone());
                            }
                            Err(err) => {
                                tracing::error!(%err, "Could not save approval rule; declining action");
                                self.permission_failure(chat, run,
                                    "Could not save the permission rule. The action was declined. Open Saved permission rules to retry.");
                            }
                        }
                    }
                }
                if let Err(err) = self
                    .permission_rules()
                    .record_answer(&project, chat, approval, allowed, mode)
                {
                    tracing::error!(%err, "Could not audit approval; declining action");
                    self.permission_failure(
                        chat,
                        run,
                        "Could not record the approval decision. The action was declined.",
                    );
                    allowed = false;
                }
                allowed &= self
                    .permission_context(chat, Some(run))
                    .is_some_and(|(_, _, current)| current == mode);
            }
            normalized.push(zuse_protocol::UserInputAnswer {
                question_id: question.id.clone(),
                labels: vec![if allowed {
                    approval.allow_label.clone()
                } else {
                    approval.deny_label.clone()
                }],
                attachments: Vec::new(),
            });
        }
        if let Some(project) = saved_for {
            self.answer_covered_prompts(Covered::In(&project));
        }
        normalized
    }

    /// Save what a lasting answer covers. None when `label` is no such answer.
    fn save_lasting_answer(
        &self,
        project: &str,
        chat: &str,
        approval: &ToolApproval,
        label: &str,
    ) -> Option<Result<()>> {
        let rules = self.permission_rules();
        let scope = |choice: &GrantChoice| {
            if label == choice.chat_label {
                Some(Some(chat))
            } else {
                (label == choice.project_label).then_some(None)
            }
        };
        if let Some(scope) = scope(&GrantChoice::exact()) {
            return Some(rules.save(project, scope, approval));
        }
        grants::choices(approval)
            .into_iter()
            .find_map(|(choice, grants)| Some((scope(&choice)?, grants)))
            .map(|(scope, grants)| rules.save_grants(project, scope, approval, &grants))
    }
}

#[cfg(test)]
mod tests;
