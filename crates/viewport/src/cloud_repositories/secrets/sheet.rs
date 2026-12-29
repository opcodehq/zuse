//! Variables for one repository: plain variables (saved with its setup) and
//! encrypted secrets (write-only), with an add sheet that takes a pasted
//! `.env`, an edit dialog and a delete confirmation.
mod overlay;
use super::super::form;
use super::*;

/// A pasted `.env`, split into rows and the line numbers that weren't valid.
#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::cloud_repositories) struct ParsedEnv {
    pub rows: Vec<(String, String)>,
    pub skipped: Vec<usize>,
}

pub(in crate::cloud_repositories) fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 128
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `KEY=value` per line; blank lines and `#` comments are ignored, `export`
/// and matching quotes are stripped. A later duplicate replaces an earlier one.
pub(in crate::cloud_repositories) fn parse_env(text: &str) -> ParsedEnv {
    let mut out = ParsedEnv::default();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let Some((name, value)) = line.split_once('=') else {
            out.skipped.push(index + 1);
            continue;
        };
        let name = name.trim();
        let mut value = value.trim();
        for quote in ['"', '\''] {
            if value.len() >= 2 && value.starts_with(quote) && value.ends_with(quote) {
                value = &value[1..value.len() - 1];
            }
        }
        if !valid_name(name) {
            out.skipped.push(index + 1);
            continue;
        }
        out.rows.retain(|(existing, _)| existing != name);
        out.rows.push((name.to_owned(), value.to_owned()));
    }
    out
}

fn kind_badge(secret: bool) -> Div {
    let base = div()
        .flex_none()
        .h(px(18.))
        .px(px(6.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM);
    if secret {
        base.bg(s::frame_bg())
            .text_color(palette::rgb(TEXT))
            .child("Secret")
    } else {
        base.bg(palette::tone(
            hsla(214. / 360., 0.6, 0.22, 1.),
            hsla(214. / 360., 0.9, 0.93, 1.),
        ))
        .text_color(palette::tone(
            hsla(214. / 360., 0.9, 0.68, 1.),
            hsla(214. / 360., 0.8, 0.42, 1.),
        ))
        .child("Variable")
    }
}

/// The value of a variable, once it is revealed or was just pasted. Without
/// one, dots stand for it.
fn value_text(value: Option<&str>) -> SensitiveText {
    match value {
        Some(value) => SensitiveText::value(value.to_owned()),
        None => SensitiveText::new("••••••••"),
    }
}

fn value_pill(text: SensitiveText, revealed: bool) -> Div {
    div()
        .flex_none()
        .h(px(28.))
        .w(px(if revealed { 200. } else { 112. }))
        .px(px(10.))
        .rounded(px(7.))
        .bg(s::frame_bg())
        .flex()
        .items_center()
        .justify_center()
        .font_family("Geist Mono")
        .text_size(px(11.5))
        .text_color(palette::rgb(if revealed { TEXT } else { MUTED }))
        .child(div().truncate().child(text))
}

impl RepositoryPanel {
    fn existing_secret_revision(&self, name: &str) -> i64 {
        self.secrets
            .rows
            .iter()
            .find(|row| row["name"] == name && row["revoked"] != true && self.secrets.in_scope(row))
            .and_then(|row| row["revision"].as_i64())
            .unwrap_or(0)
    }

    pub(in crate::cloud_repositories) fn open_variables(
        &mut self,
        overlay: Overlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.secrets.error = None;
        for input in [&self.secrets.name, &self.secrets.value, &self.secrets.paste] {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
        let value = match &overlay {
            Overlay::EditVariable { name } => self
                .environment
                .variables()
                .and_then(|vars| vars.get(name).cloned())
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.secrets
            .plain
            .update(cx, |input, cx| input.set_value(value, cx));
        let focus = match &overlay {
            Overlay::Add {
                one_by_one: false, ..
            } => Some(self.secrets.paste.focus_handle(cx)),
            Overlay::Add {
                one_by_one: true, ..
            } => Some(self.secrets.name.focus_handle(cx)),
            Overlay::EditVariable { .. } => Some(self.secrets.plain.focus_handle(cx)),
            _ => None,
        };
        self.secrets.overlay = Some(overlay);
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn close_variables(&mut self, cx: &mut Context<Self>) {
        self.secrets.overlay = None;
        self.secrets.error = None;
        cx.notify();
    }

    /// Rows the add sheet would save right now.
    fn pending_variables(&self, cx: &App) -> ParsedEnv {
        match self.secrets.overlay {
            Some(Overlay::Add {
                one_by_one: true,
                secret,
            }) => {
                let name = self.secrets.name.read(cx).value(cx).trim().to_owned();
                let value = if secret {
                    self.secrets.value.read(cx).value(cx)
                } else {
                    self.secrets.plain.read(cx).value(cx)
                };
                if name.is_empty() {
                    ParsedEnv::default()
                } else if valid_name(&name) {
                    ParsedEnv {
                        rows: vec![(name, value)],
                        skipped: vec![],
                    }
                } else {
                    ParsedEnv {
                        rows: vec![],
                        skipped: vec![1],
                    }
                }
            }
            Some(Overlay::Add { .. }) => parse_env(&self.secrets.paste.read(cx).value(cx)),
            _ => ParsedEnv::default(),
        }
    }

    fn submit_variables(&mut self, cx: &mut Context<Self>) {
        let Some(overlay) = self.secrets.overlay.clone() else {
            return;
        };
        let Some(project) = self.secrets.project.clone() else {
            return;
        };
        match overlay {
            Overlay::Add { secret, .. } => {
                // Personal values are always secrets; plain variables are
                // part of the shared setup.
                let secret = secret || self.secrets.personal;
                let scope = self.secrets.scope();
                let parsed = self.pending_variables(cx);
                if parsed.rows.is_empty() {
                    self.secrets.error = Some("Add at least one NAME=value line.".into());
                    cx.notify();
                    return;
                }
                if secret && parsed.rows.iter().any(|(_, v)| v.is_empty()) {
                    self.secrets.error = Some("Every secret needs a value.".into());
                    cx.notify();
                    return;
                }
                let count = parsed.rows.len();
                for (name, value) in parsed.rows {
                    if secret {
                        let revision = self.existing_secret_revision(&name);
                        self.call(
                            "secret-save",
                            methods::CLOUD_PROJECT_SECRET_SAVE,
                            json!({"projectId":project,"name":name,"value":value,"expectedRevision":revision,"scope":scope}),
                            cx,
                        );
                    } else if !self.environment.set_variable(&name, Some(value)) {
                        self.secrets.error =
                            Some("This repository's setup file manages its variables.".into());
                        cx.notify();
                        return;
                    }
                }
                self.secrets.notice = Some(if secret {
                    format!(
                        "Saving {count} secret{}…",
                        if count == 1 { "" } else { "s" }
                    )
                } else {
                    format!(
                        "Added {count} variable{}. Save changes to use them on new computers.",
                        if count == 1 { "" } else { "s" }
                    )
                });
            }
            Overlay::EditSecret {
                name,
                revision,
                replace,
                ..
            } => {
                if replace {
                    let value = self.secrets.value.read(cx).value(cx);
                    if value.is_empty() {
                        self.secrets.error = Some("Enter the new value.".into());
                        cx.notify();
                        return;
                    }
                    self.call(
                        "secret-save",
                        methods::CLOUD_PROJECT_SECRET_SAVE,
                        json!({"projectId":project,"name":name,"value":value,"expectedRevision":revision,"scope":self.secrets.scope()}),
                        cx,
                    );
                }
            }
            Overlay::EditVariable { name } => {
                let value = self.secrets.plain.read(cx).value(cx);
                self.environment.set_variable(&name, Some(value));
            }
            Overlay::DeleteSecret { id, revision, .. } => {
                self.revoke_workload_secret(id, revision, cx)
            }
            Overlay::DeleteVariable { name } => {
                self.environment.set_variable(&name, None);
                self.secrets.revealed.remove(&name);
            }
        }
        for input in [&self.secrets.value, &self.secrets.paste] {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
        self.close_variables(cx);
    }

    fn variable_row(
        &self,
        first: bool,
        name: &str,
        secret: bool,
        detail: String,
        value: Option<&str>,
        actions: Div,
    ) -> Div {
        let revealed = value.filter(|_| self.secrets.revealed.contains(name));
        row()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .py(px(11.))
            .when(!first, |v| {
                v.border_t_1().border_color(palette::rgb(BORDER))
            })
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        row()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_family("Geist Mono")
                                    .text_size(px(13.))
                                    .text_color(palette::rgb(TEXT))
                                    .truncate()
                                    .child(name.to_owned()),
                            )
                            .child(kind_badge(secret)),
                    )
                    .child(s::description_text(detail)),
            )
            .child(value_pill(value_text(revealed), revealed.is_some()))
            .child(actions)
    }

    pub(in crate::cloud_repositories) fn render_variables(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self
            .pending
            .values()
            .any(|pending| pending.kind.starts_with("secret-"));
        let managed = self.environment.repository_managed();
        let personal = self.secrets.personal;
        // Shared secrets: owners, admins and developers. Personal: yourself.
        let manage = personal || self.secrets.can_edit_shared;
        let edit_variables = self.environment.editable();
        let mut body = column();
        let mut count = 0;
        if let Some(vars) = self.environment.variables().filter(|_| !personal) {
            for (name, value) in vars {
                let reveal = name.clone();
                let edit = name.clone();
                let delete = name.clone();
                let shown = self.secrets.revealed.contains(name);
                let actions = row()
                    .gap(px(2.))
                    .child(
                        cs::icon_button(
                            SharedString::from(format!("reveal-variable-{name}")),
                            if shown { "eye-closed" } else { "eye" },
                            if shown {
                                format!("Hide {name}")
                            } else {
                                format!("Show {name}")
                            },
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.secrets.revealed.remove(&reveal) {
                                this.secrets.revealed.insert(reveal.clone());
                            }
                            cx.notify();
                        })),
                    )
                    .when(edit_variables && !managed, |v| {
                        v.child(
                            cs::icon_button(
                                SharedString::from(format!("edit-variable-{name}")),
                                "pen",
                                format!("Edit {name}"),
                                false,
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_variables(
                                        Overlay::EditVariable { name: edit.clone() },
                                        window,
                                        cx,
                                    )
                                },
                            )),
                        )
                        .child(
                            cs::icon_button(
                                SharedString::from(format!("delete-variable-{name}")),
                                "trash-bin-minimalistic",
                                format!("Delete {name}"),
                                false,
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_variables(
                                        Overlay::DeleteVariable {
                                            name: delete.clone(),
                                        },
                                        window,
                                        cx,
                                    )
                                },
                            )),
                        )
                    });
                body = body.child(self.variable_row(
                    count == 0,
                    name,
                    false,
                    "Plain text · saved with this repository's setup".into(),
                    Some(value),
                    actions,
                ));
                count += 1;
            }
        }
        for item in &self.secrets.rows {
            let (Some(id), Some(name), Some(revision)) = (
                item["secretId"].as_str(),
                item["name"].as_str(),
                item["revision"].as_i64(),
            ) else {
                continue;
            };
            if item["revoked"] == true || !self.secrets.in_scope(item) {
                continue;
            }
            let used = self.environment.secret_selected(id);
            let edit = Overlay::EditSecret {
                id: id.to_owned(),
                name: name.to_owned(),
                revision,
                replace: false,
            };
            let delete = Overlay::DeleteSecret {
                id: id.to_owned(),
                name: name.to_owned(),
                revision,
            };
            let actions = row()
                .gap(px(2.))
                .child(div().size(px(28.)))
                .when(manage, |v| {
                    v.child(
                        cs::icon_button(
                            SharedString::from(format!("edit-secret-{id}")),
                            "pen",
                            format!("Edit {name}"),
                            busy,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.open_variables(edit.clone(), window, cx)
                            },
                        )),
                    )
                    .child(
                        cs::icon_button(
                            SharedString::from(format!("revoke-secret-{id}")),
                            "trash-bin-minimalistic",
                            format!("Delete {name}"),
                            busy,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.open_variables(delete.clone(), window, cx)
                            },
                        )),
                    )
                });
            body = body.child(self.variable_row(
                count == 0,
                name,
                true,
                format!(
                    "Encrypted · version {revision}{}",
                    if personal {
                        " · only in chats you start"
                    } else if used {
                        " · available to setup commands"
                    } else {
                        ""
                    }
                ),
                None,
                actions,
            ));
            count += 1;
        }
        if count == 0 {
            body = body.child(form::empty(if personal {
                "No personal secrets yet."
            } else {
                "No shared variables yet."
            }));
        }
        if let Some(notice) = &self.secrets.notice {
            body = body.child(
                div()
                    .px(px(14.))
                    .pb(px(10.))
                    .child(form::message(notice, false)),
            );
        }
        if self.secrets.overlay.is_none() {
            if let Some(error) = &self.secrets.error {
                body = body.child(
                    div()
                        .px(px(14.))
                        .pb(px(10.))
                        .child(form::message(error, true)),
                );
            }
        }
        let scope = self.secrets.personal_available.then(|| {
            super::super::connections::segmented(
                "secret-scope",
                &[(false, "Shared"), (true, "Personal")],
                personal,
                true,
                cx,
                |this, personal, cx| this.select_secret_tab(personal, cx),
            )
        });
        let add = manage.then(|| {
            row()
                .gap(px(6.))
                .child(
                    cs::icon_label_button(
                        "open-env-paste",
                        "upload",
                        "Paste .env",
                        false,
                        busy,
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_variables(
                            Overlay::Add {
                                one_by_one: false,
                                secret: true,
                            },
                            window,
                            cx,
                        )
                    })),
                )
                .child(
                    cs::icon_label_button(
                        "open-add-variables",
                        "plus",
                        "Add variables",
                        true,
                        busy,
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_variables(
                            Overlay::Add {
                                one_by_one: true,
                                secret: true,
                            },
                            window,
                            cx,
                        )
                    })),
                )
        });
        let header_actions = (scope.is_some() || add.is_some()).then(|| {
            row()
                .items_center()
                .gap(px(8.))
                .when_some(scope, |v, scope| v.child(scope))
                .when_some(add, |v, add| v.child(add))
                .into_any_element()
        });
        let section = form::section(
            "Variables",
            if personal {
                "Personal: only chats you start receive these, and they win over shared secrets with the same name. Encrypted; agents never see the values."
            } else if self.secrets.personal_available {
                "Shared: every member's chats in this repository get these. Secrets are encrypted and can't be read back."
            } else {
                "Given to this repository's setup commands, services and agent. Secrets are encrypted and can't be read back."
            },
            header_actions,
            body,
        );
        match self.variables_overlay(window, cx) {
            Some(overlay) => section.child(overlay),
            None => section,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_env, valid_name};
    #[test]
    fn env_paste_parses_names_values_comments_quotes_and_bad_lines() {
        let parsed = parse_env(
            "# comment\nDATABASE_URL=postgres://u:p@h/db?x=1\nexport NPM_TOKEN=\"npm_abc\"\n\nbad line\n1BAD=x\nNODE_ENV='production'\nNPM_TOKEN=npm_new\n",
        );
        assert_eq!(
            parsed.rows,
            vec![
                ("DATABASE_URL".into(), "postgres://u:p@h/db?x=1".into()),
                ("NODE_ENV".into(), "production".into()),
                ("NPM_TOKEN".into(), "npm_new".into()),
            ]
        );
        assert_eq!(parsed.skipped, vec![5, 6]);
        assert!(valid_name("_A1") && !valid_name("A-B") && !valid_name(""));
    }
}
