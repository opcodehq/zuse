//! Automation templates use the same live launch catalog as interactive cloud tasks.
use super::*;
pub(super) struct Form {
    pub id: String,
    pub revision: i64,
    pub name: Entity<TextInput>,
    pub message: Entity<TextInput>,
    pub branch: Entity<TextInput>,
    pub schedule: Entity<TextInput>,
    pub external: Entity<TextInput>,
    pub channel: Entity<TextInput>,
    pub project: String,
    pub provider: String,
    pub size: String,
    pub agent: String,
    pub model: String,
    pub connection: Option<String>,
    pub task_template: Value,
    pub trigger: &'static str,
}
impl Form {
    pub fn new(window: &mut Window, cx: &mut Context<TeamCard>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            revision: 0,
            name: cx.new(|cx| TextInput::new("Automation name", window, cx)),
            message: cx.new(|cx| TextInput::multiline("Instructions for each run", window, cx)),
            branch: cx
                .new(|cx| TextInput::new("Repository base branch (for example main)", window, cx)),
            schedule: cx.new(|cx| TextInput::new("UTC cron, for example 0 9 * * 1-5", window, cx)),
            external: cx
                .new(|cx| TextInput::new("External workspace ID or event name", window, cx)),
            channel: cx.new(|cx| TextInput::new("Linear team ID", window, cx)),
            project: String::new(),
            provider: String::new(),
            size: String::new(),
            agent: String::new(),
            model: String::new(),
            connection: None,
            task_template: json!({"runtimeMode":"approval-required"}),
            trigger: "on-demand",
        }
    }
    fn body(&self, cx: &App, enabled: bool) -> Result<Value, String> {
        let text = |field: &Entity<TextInput>| field.read(cx).value(cx).trim().to_owned();
        let name = text(&self.name);
        let message = text(&self.message);
        let branch = text(&self.branch);
        if name.is_empty()
            || message.is_empty()
            || branch.is_empty()
            || self.project.is_empty()
            || self.provider.is_empty()
            || self.agent.is_empty()
            || self.model.is_empty()
            || self.connection.is_none()
        {
            return Err("Choose a project, computer, agent, model and connection; add a name, base branch and instructions.".into());
        }
        let trigger = match self.trigger {
            "cron" => json!({"kind":"cron","expression":text(&self.schedule)}),
            "event" => json!({"kind":"event","name":text(&self.external)}),
            "linear" => {
                json!({"kind":"linear","organization":text(&self.external),"team":text(&self.channel)})
            }
            _ => json!({"kind":"on-demand"}),
        };
        let mut task = self.task_template.clone();
        let fields = json!({"projectId":self.project,"providerId":self.provider,"sizeId":if self.size.is_empty(){None}else{Some(&self.size)},"baseRef":branch,"agent":self.agent,"model":self.model,"agentConnectionId":self.connection,"firstMessage":message,"idempotencyKey":"automation-template"});
        for (key, value) in fields.as_object().unwrap() {
            task[key] = value.clone();
        }
        Ok(
            json!({"automationId":self.id,"expectedRevision":self.revision,"definition":{"name":name,"enabled":enabled,"trigger":trigger,"task":task}}),
        )
    }
}
impl TeamCard {
    pub(super) fn automation_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        super::style::section(
            "Automations",
            Some(
                crate::onboarding::look::note(
                    "Run project tasks on demand, on a schedule, or from an event.",
                )
                .into_any_element(),
            ),
            crate::onboarding::look::card(vec![self.automation_body(cx).into_any_element()]),
        )
        .into_any_element()
    }
    fn automation_body(&self, cx: &mut Context<Self>) -> Div {
        if !self.administration.contains_key(methods::CLOUD_CONTEXT)
            && !self
                .administration
                .contains_key(methods::CLOUD_WORKSPACE_AUTOMATIONS)
        {
            let loading = matches!(self.pending, Some((_, Kind::Admin(methods::CLOUD_CONTEXT))));
            return super::style::list_row(
                true,
                Some(crate::onboarding::look::glyph_tile("history").into_any_element()),
                "Workspace automations",
                "Load to see, run and edit what runs in this workspace.",
                Some(
                    super::style::secondary(
                        "automation-load",
                        if loading { "Loading…" } else { "Load" },
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.admin_request(methods::CLOUD_CONTEXT, json!({}), cx)
                    }))
                    .into_any_element(),
                ),
            );
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(crate::palette::rgb(crate::shell::MUTED))
            .child(
                button("automation-load", "Load automations").on_click(cx.listener(
                    |view, _, _, cx| view.admin_request(methods::CLOUD_CONTEXT, json!({}), cx),
                )),
            );
        let catalog = self.administration.get(methods::CLOUD_CONTEXT);
        if let Some(data) = self
            .administration
            .get(methods::CLOUD_WORKSPACE_AUTOMATIONS)
        {
            if data["workerEnabled"] == false {
                panel = panel.child(
                    "Automations can't run on this server. You can still save one turned off.",
                );
            }
            for (i, row) in data["automations"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let id = row["automationId"].as_str().unwrap_or("").to_owned();
                if row["canEdit"] == false {
                    let revision = row["revision"].as_i64().unwrap_or_default();
                    let mut controls =
                        div()
                            .flex()
                            .gap(px(8.))
                            .items_center()
                            .child(if row["enabled"] == true {
                                "Workspace automation"
                            } else {
                                "Disabled automation"
                            });
                    if row["canDisable"] == true {
                        controls = controls.child(crate::cloud_settings::kit::primary_button(
                            ("automation-admin-disable", i), "Disable", self.pending.is_none(),
                        ).on_click(cx.listener(move |view, _, _, cx| {
                            view.admin_request(methods::CLOUD_WORKSPACE_AUTOMATION_SAVE,
                                json!({"automationId":id,"expectedRevision":revision,"disable":true}), cx);
                        })));
                    }
                    panel = panel.child(controls);
                    continue;
                }
                let run_id = id.clone();
                let row_copy = row.clone();
                panel=panel.child(div().flex().flex_col().gap(px(5.)).child(format!("{} · {} · revision {}",row["definition"]["name"].as_str().unwrap_or("Automation"),if row["enabled"]==true{"Enabled"}else{"Disabled"},row["revision"]))
                    .child(button(("automation-edit",i),"Edit template").on_click(cx.listener(move|view,_,window,cx|view.edit_automation(&row_copy,window,cx))))
                    .child(button(("automation-runs",i),"Run history").on_click(cx.listener(move|view,_,_,cx|view.admin_request(methods::CLOUD_WORKSPACE_AUTOMATION_RUNS,json!({"automationId":id}),cx))))
                    .when(matches!(row["definition"]["trigger"]["kind"].as_str(),Some("on-demand"|"event")),|el|el.child(button(("automation-run",i),"Run now").on_click(cx.listener(move|view,_,_,cx|{
                        let intent=json!({"automationId":run_id});
                        let key=match view.admin_intents.get(methods::CLOUD_WORKSPACE_AUTOMATION_TRIGGER){Some((previous,key))if previous==&intent=>key.clone(),_=>uuid::Uuid::new_v4().to_string()};
                        view.admin_intents.insert(methods::CLOUD_WORKSPACE_AUTOMATION_TRIGGER,(intent,key.clone()));
                        view.admin_request(methods::CLOUD_WORKSPACE_AUTOMATION_TRIGGER,json!({"automationId":run_id,"eventId":key,"payload":{}}),cx);
                    })))));
            }
        }
        if let Some(data) = self
            .administration
            .get(methods::CLOUD_WORKSPACE_AUTOMATION_RUNS)
        {
            for run in data["runs"].as_array().into_iter().flatten() {
                panel = panel.child(format!(
                    "{} · {} · {}",
                    run["runId"].as_str().unwrap_or("Run"),
                    run["state"].as_str().unwrap_or("unknown"),
                    run["errorCode"].as_str().unwrap_or("")
                ));
            }
        }
        if let Some(data) = self
            .administration
            .get(methods::CLOUD_WORKSPACE_AUTOMATION_TRIGGER)
        {
            if let Some(id) = data["runId"].as_str() {
                panel = panel.child(format!(
                    "Run queued: {id}. Check run history for admission or failure."
                ));
            }
        }
        let Some(catalog) = catalog else {
            return panel;
        };
        panel = panel
            .child(
                button("automation-new", "New automation").on_click(cx.listener(
                    |view, _, window, cx| {
                        view.automation = Form::new(window, cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                s::field()
                    .border_color(s::card_border())
                    .flex_none()
                    .w_full()
                    .child(div().flex_1().min_w_0().child(self.automation.name.clone())),
            )
            .child(
                div()
                    .min_h(px(72.))
                    .p(px(8.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(crate::palette::rgb(crate::shell::BORDER))
                    .bg(s::card_bg())
                    .child(self.automation.message.clone()),
            )
            .child(
                s::field()
                    .border_color(s::card_border())
                    .flex_none()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.automation.branch.clone()),
                    ),
            )
            .child("Project");
        for (i, project) in catalog["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let id = project["projectId"].as_str().unwrap_or("").to_owned();
            let branch = project["defaultBranch"]
                .as_str()
                .unwrap_or("main")
                .to_owned();
            panel = panel.child(
                button(
                    ("automation-project", i),
                    format!(
                        "{}{}",
                        if self.automation.project == id {
                            "✓ "
                        } else {
                            ""
                        },
                        project["displayName"]
                            .as_str()
                            .or(project["name"].as_str())
                            .unwrap_or(&id)
                    ),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.automation.project = id.clone();
                    view.automation
                        .branch
                        .update(cx, |input, cx| input.set_value(branch.clone(), cx));
                    cx.notify();
                })),
            );
        }
        panel = panel.child("Computer and managed base");
        for (i, provider) in catalog["computerCapabilities"]["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let id = provider["id"].as_str().unwrap_or("").to_owned();
            if provider["configured"] != true || provider["managedBaseReady"] != true {
                continue;
            }
            let size = provider["sizes"][0]["id"].as_str().unwrap_or("").to_owned();
            panel = panel.child(
                button(
                    ("automation-computer", i),
                    format!(
                        "{}{} · managed base",
                        if self.automation.provider == id {
                            "✓ "
                        } else {
                            ""
                        },
                        id
                    ),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.automation.provider = id.clone();
                    view.automation.size = size.clone();
                    view.automation.agent.clear();
                    view.automation.model.clear();
                    view.automation.connection = None;
                    cx.notify();
                })),
            );
            if provider["id"] == self.automation.provider {
                for (j, size) in provider["sizes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let id = size["id"].as_str().unwrap_or("").to_owned();
                    panel = panel.child(
                        button(
                            ("automation-size", j),
                            format!(
                                "{}{}",
                                if self.automation.size == id {
                                    "✓ "
                                } else {
                                    ""
                                },
                                size["label"].as_str().unwrap_or(&id)
                            ),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.automation.size = id.clone();
                            cx.notify();
                        })),
                    );
                }
            }
        }
        let agents = catalog["providerAgentCatalogs"]
            .get(&self.automation.provider)
            .unwrap_or(&catalog["agentCatalog"]);
        panel = panel.child("Agent and model");
        for (i, agent) in agents["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let id = agent["id"].as_str().unwrap_or("").to_owned();
            panel = panel.child(
                button(
                    ("automation-agent", i),
                    format!(
                        "{}{}",
                        if self.automation.agent == id {
                            "✓ "
                        } else {
                            ""
                        },
                        agent["name"].as_str().unwrap_or(&id)
                    ),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.automation.agent = id.clone();
                    view.automation.model.clear();
                    view.automation.connection = None;
                    cx.notify();
                })),
            );
            if agent["id"] == self.automation.agent {
                for (j, model) in agent["models"].as_array().into_iter().flatten().enumerate() {
                    let id = model["id"].as_str().unwrap_or("").to_owned();
                    panel = panel.child(
                        button(
                            ("automation-model", j),
                            format!(
                                "{}{}",
                                if self.automation.model == id {
                                    "✓ "
                                } else {
                                    ""
                                },
                                model["name"].as_str().unwrap_or(&id)
                            ),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.automation.model = id.clone();
                            cx.notify();
                        })),
                    );
                }
            }
        }
        panel = panel.child("Model connection");
        for (i, connection) in catalog["agentConnections"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if connection["state"] != "connected"
                || connection["agent"].as_str()
                    != Some(match self.automation.agent.as_str() {
                        "claude-code" => "claude",
                        other => other,
                    })
            {
                continue;
            }
            let id = connection["connectionId"].as_str().unwrap_or("").to_owned();
            panel = panel.child(
                button(
                    ("automation-connection", i),
                    format!(
                        "{}{} · {}",
                        if self.automation.connection.as_deref() == Some(&id) {
                            "✓ "
                        } else {
                            ""
                        },
                        connection["accountLabel"].as_str().unwrap_or(&id),
                        connection["connectionScope"].as_str().unwrap_or("personal")
                    ),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.automation.connection = Some(id.clone());
                    cx.notify();
                })),
            );
        }
        panel =
            panel.child("Runs as you. It stops running if you leave the workspace or lose access.");
        panel = panel.child("Trigger");
        for kind in ["on-demand", "cron", "event", "linear"] {
            panel = panel.child(
                button(
                    SharedString::from(format!("automation-trigger-{kind}")),
                    format!(
                        "{}{}",
                        if self.automation.trigger == kind {
                            "✓ "
                        } else {
                            ""
                        },
                        kind
                    ),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.automation.trigger = kind;
                    cx.notify();
                })),
            );
        }
        if self.automation.trigger == "cron" {
            panel = panel.child(
                s::field()
                    .border_color(s::card_border())
                    .flex_none()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.automation.schedule.clone()),
                    ),
            );
        }
        if matches!(self.automation.trigger, "event" | "linear") {
            panel = panel.child(
                s::field()
                    .border_color(s::card_border())
                    .flex_none()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.automation.external.clone()),
                    ),
            );
        }
        if self.automation.trigger == "linear" {
            panel = panel
                .child(
                    s::field()
                        .border_color(s::card_border())
                        .flex_none()
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.automation.channel.clone()),
                        ),
                )
                .child("Your server admin has to set up a signed webhook for this source first.");
        }
        panel
            .child(
                button("automation-save", "Save and enable")
                    .on_click(cx.listener(|view, _, _, cx| view.save_automation(true, cx))),
            )
            .child(
                button("automation-save-disabled", "Save disabled")
                    .on_click(cx.listener(|view, _, _, cx| view.save_automation(false, cx))),
            )
    }
    fn save_automation(&mut self, enabled: bool, cx: &mut Context<Self>) {
        match self.automation.body(cx, enabled) {
            Ok(body) => self.admin_request(methods::CLOUD_WORKSPACE_AUTOMATION_SAVE, body, cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
    fn edit_automation(&mut self, row: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let d = &row["definition"];
        let task = &d["task"];
        let mut form = Form::new(window, cx);
        form.id = row["automationId"].as_str().unwrap_or("").into();
        form.revision = row["revision"].as_i64().unwrap_or(0);
        for (field, value) in [
            (&form.name, &d["name"]),
            (&form.message, &task["firstMessage"]),
            (&form.branch, &task["baseRef"]),
            (&form.schedule, &d["trigger"]["expression"]),
        ] {
            field.update(cx, |input, cx| {
                input.set_value(value.as_str().unwrap_or("").into(), cx)
            });
        }
        let trigger = &d["trigger"];
        form.trigger = match trigger["kind"].as_str() {
            Some("cron") => "cron",
            Some("event") => "event",
            Some("linear") => "linear",
            _ => "on-demand",
        };
        let external = match form.trigger {
            "event" => &trigger["name"],
            _ => &trigger["organization"],
        };
        let channel = if form.trigger == "slack" {
            &trigger["channel"]
        } else {
            &trigger["team"]
        };
        form.external.update(cx, |input, cx| {
            input.set_value(external.as_str().unwrap_or("").into(), cx)
        });
        form.channel.update(cx, |input, cx| {
            input.set_value(channel.as_str().unwrap_or("").into(), cx)
        });
        form.task_template = task.clone();
        form.project = task["projectId"].as_str().unwrap_or("").into();
        form.provider = task["providerId"].as_str().unwrap_or("").into();
        form.size = task["sizeId"].as_str().unwrap_or("").into();
        form.agent = task["agent"].as_str().unwrap_or("").into();
        form.model = task["model"].as_str().unwrap_or("").into();
        form.connection = task["agentConnectionId"].as_str().map(str::to_owned);
        self.automation = form;
        cx.notify();
    }
}
