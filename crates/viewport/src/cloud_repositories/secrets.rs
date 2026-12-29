//! Secret values are write-only; setup recipes contain opaque selected references.
use super::*;
mod sheet;

/// What the Variables overlay shows: the add sheet, an edit dialog or a
/// delete confirmation. Secrets are keyed by id, plain variables by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Overlay {
    Add {
        one_by_one: bool,
        secret: bool,
    },
    EditSecret {
        id: String,
        name: String,
        revision: i64,
        replace: bool,
    },
    EditVariable {
        name: String,
    },
    DeleteSecret {
        id: String,
        name: String,
        revision: i64,
    },
    DeleteVariable {
        name: String,
    },
}
pub(super) struct SecretsView {
    project: Option<String>,
    rows: Vec<Value>,
    name: Entity<TextInput>,
    value: Entity<TextInput>,
    /// Plain-text value for variables (secrets use the masked `value`).
    plain: Entity<TextInput>,
    paste: Entity<TextInput>,
    overlay: Option<Overlay>,
    revealed: std::collections::BTreeSet<String>,
    pub error: Option<String>,
    notice: Option<String>,
    /// The Personal tab: the caller's own secrets, delivered only to the
    /// chats they start and preferred over shared ones with the same name.
    pub(super) personal: bool,
    /// Owners, admins and developers may change shared secrets.
    pub(super) can_edit_shared: bool,
    /// Personal secrets exist in workspaces once the server supports them.
    pub(super) personal_available: bool,
}
impl SecretsView {
    pub fn new(window: &mut Window, cx: &mut Context<RepositoryPanel>) -> Self {
        let name = cx.new(|cx| TextInput::new("NAME, such as NPM_TOKEN", window, cx));
        let value = cx.new(|cx| TextInput::password("Value", window, cx));
        let plain = cx.new(|cx| TextInput::new("Value", window, cx).with_sensitive_text());
        let paste = cx.new(|cx| {
            TextInput::script(
                "Paste your .env here\n\nDATABASE_URL=postgres://…\nNPM_TOKEN=npm_…",
                window,
                cx,
            )
        });
        for input in [&name, &value, &plain, &paste] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
        }
        Self {
            project: None,
            rows: vec![],
            name,
            value,
            plain,
            paste,
            overlay: None,
            revealed: Default::default(),
            error: None,
            notice: None,
            personal: false,
            can_edit_shared: true,
            personal_available: false,
        }
    }
    /// `personal` or `shared`, for saves and for which rows the tab shows.
    pub(super) fn scope(&self) -> &'static str {
        if self.personal { "personal" } else { "shared" }
    }
    /// Rows of the current tab. Rows without a scope are shared.
    pub(super) fn in_scope(&self, row: &Value) -> bool {
        (row["scope"].as_str() == Some("personal")) == self.personal
    }
    pub fn reset(&mut self, cx: &mut Context<RepositoryPanel>) {
        self.project = None;
        self.rows.clear();
        self.overlay = None;
        self.revealed.clear();
        self.error = None;
        self.notice = None;
        self.personal = false;
        self.can_edit_shared = true;
        self.personal_available = false;
        for input in [&self.name, &self.value, &self.plain, &self.paste] {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
    }
}
impl RepositoryPanel {
    pub(super) fn load_workload_secrets(&mut self, project: String, cx: &mut Context<Self>) {
        if self.secrets.project.as_ref() != Some(&project) {
            self.secrets.reset(cx);
            self.secrets.project = Some(project.clone());
        }
        self.call(
            "secret-list",
            methods::CLOUD_PROJECT_SECRETS,
            json!({"projectId":project}),
            cx,
        );
    }
    pub(super) fn receive_workload_secrets(
        &mut self,
        kind: &str,
        data: Value,
        cx: &mut Context<Self>,
    ) {
        self.secrets.error = None;
        if kind == "secret-list" {
            if let Some(rows) = data["secrets"].as_array() {
                self.secrets.rows = rows.clone();
                self.secrets.can_edit_shared = data["canEditShared"].as_bool().unwrap_or(true);
                self.secrets.personal_available = data["personalAvailable"] == true;
                if !self.secrets.personal_available {
                    self.secrets.personal = false;
                }
            } else {
                self.secrets.error = Some(
                    "Secret metadata could not be verified. Reload before changing it.".into(),
                );
            }
        } else if let Some(id) = data["secretId"].as_str() {
            let mut metadata = self
                .secrets
                .rows
                .iter()
                .find(|row| row["secretId"].as_str() == Some(id))
                .cloned()
                .unwrap_or_else(|| json!({}));
            if let (Some(metadata), Some(data)) = (metadata.as_object_mut(), data.as_object()) {
                metadata.extend(data.clone());
            }
            self.secrets
                .rows
                .retain(|row| row["secretId"].as_str() != Some(id));
            self.secrets.rows.push(metadata);
            self.secrets.notice = Some(
                if kind == "secret-revoke" {
                    "Secret deleted. Running computers keep any value they already received."
                } else if data["scope"] == "personal" {
                    "Secret saved. Chats you start in this repository will receive it."
                } else {
                    "Secret saved. New computers for this repository will receive it."
                }
                .into(),
            );
        } else {
            self.secrets.error = Some(
                "The result could not be verified. Reload secret metadata before retrying.".into(),
            );
        }
        cx.notify();
    }
    pub(super) fn select_secret_tab(&mut self, personal: bool, cx: &mut Context<Self>) {
        if self.secrets.personal != personal {
            self.secrets.personal = personal;
            self.secrets.overlay = None;
            self.secrets.error = None;
            self.secrets.notice = None;
            cx.notify();
        }
    }
    fn revoke_workload_secret(&mut self, id: String, revision: i64, cx: &mut Context<Self>) {
        let Some(project) = self.secrets.project.clone() else {
            return;
        };
        self.call(
            "secret-revoke",
            methods::CLOUD_PROJECT_SECRET_REVOKE,
            json!({"projectId":project,"secretId":id,"expectedRevision":revision}),
            cx,
        );
        cx.notify();
    }
}
