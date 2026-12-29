//! The account's machine: what every cloud computer has before a repository
//! is checked out. Saved once, built into the account's image.
mod clouds;
mod personal;
use super::*;
use zuse_protocol::cloud_computers::*;

/// The machine's texts, closed to one line until edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MachineText {
    Setup,
    Instructions,
}

pub(super) struct MachineView {
    open_text: BTreeSet<MachineText>,
    version: Option<MachineVersion>,
    setup: Entity<TextInput>,
    instructions: Entity<TextInput>,
    /// The caller's own instructions in a workspace (added to the chats they
    /// start; theirs win over the workspace's).
    personal_instructions: Entity<TextInput>,
    /// The personal skill being edited: `Some(None)` adds one.
    skill_edit: Option<Option<usize>>,
    skill_name: Entity<TextInput>,
    skill_content: Entity<TextInput>,
    clouds: clouds::CloudsView,
    /// Personal instructions to save once the shared save lands, so the two
    /// replies never race.
    personal_draft: Option<String>,
    pub error: Option<String>,
    pub(super) notice: Option<String>,
    /// Refreshes the status while a build is waiting or running and the
    /// account feed is disconnected.
    pub(super) poll: Option<Task<()>>,
    /// Fallback reads since the last change, for the backoff.
    polls: u32,
    /// "Configure with an agent" opened the repository picker because the
    /// account had no repository: start the setup chat once one is added.
    pub(super) setup_after_add: bool,
    /// The first repository added for it, which the chat starts on.
    pub(super) setup_repository: Option<StartSetupChat>,
}

/// Asks the host to open a setup chat: a cloud chat on `repository` whose
/// agent configures the account's machine image.
#[derive(Clone, Debug)]
pub struct StartSetupChat {
    pub repository: super::FirstChatRepository,
    /// Drafted into the chat's composer: the first thing the agent is
    /// asked (onboarding's "read my repositories").
    pub prompt: Option<String>,
}

impl StartSetupChat {
    pub(super) fn on(project: &CloudProject) -> Self {
        Self {
            repository: super::FirstChatRepository {
                project_id: project.project_id.clone(),
                repository_identity: project.repository_identity.clone(),
                repository_url: project.repository_url.clone(),
                display_name: project.display_name.clone(),
                default_branch: project.default_branch.clone(),
            },
            prompt: None,
        }
    }
}

impl MachineView {
    pub fn new(window: &mut Window, cx: &mut Context<RepositoryPanel>) -> Self {
        let setup = cx.new(|cx| {
            TextInput::script(
                "curl -fsSL https://bun.sh/install | bash\nnpm i -g pnpm\nsudo apt-get install -y ripgrep",
                window,
                cx,
            )
        });
        let instructions = cx.new(|cx| {
            TextInput::script("Add instructions for every repository", window, cx).proportional()
        });
        let personal_instructions = cx.new(|cx| {
            TextInput::script("Add instructions for chats you start", window, cx).proportional()
        });
        let skill_name = cx.new(|cx| TextInput::new("skill-name", window, cx));
        let skill_content = cx.new(|cx| {
            TextInput::script(
                "---\nname: release-notes\ndescription: Writes release notes from merged PRs\n---\n\nSteps the agent follows…",
                window,
                cx,
            )
        });
        for input in [
            &setup,
            &instructions,
            &personal_instructions,
            &skill_name,
            &skill_content,
        ] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
        }
        Self {
            open_text: BTreeSet::new(),
            version: None,
            setup,
            instructions,
            personal_instructions,
            skill_edit: None,
            skill_name,
            skill_content,
            clouds: clouds::CloudsView::new(cx),
            personal_draft: None,

            error: None,
            notice: None,
            poll: None,
            polls: 0,
            setup_after_add: false,
            setup_repository: None,
        }
    }
    pub(super) fn stop_polling(&mut self) {
        self.poll = None;
        self.polls = 0;
    }
    fn waiting(&self) -> bool {
        self.version
            .as_ref()
            .is_some_and(|v| matches!(v.image_state.as_str(), "queued" | "building"))
    }
    pub fn reset(&mut self, cx: &mut Context<RepositoryPanel>) {
        self.version = None;
        self.open_text.clear();
        self.clouds = clouds::CloudsView::new(cx);
        self.error = None;
        self.notice = None;
        self.stop_polling();
        self.skill_edit = None;
        self.personal_draft = None;
        for input in [
            &self.setup,
            &self.instructions,
            &self.personal_instructions,
            &self.skill_name,
            &self.skill_content,
        ] {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
    }
    pub(super) fn version(&self) -> Option<&MachineVersion> {
        self.version.as_ref()
    }
    /// Owners, admins and developers in a workspace; always in a personal
    /// account. Decided by the server.
    pub(super) fn editable(&self) -> bool {
        self.version.as_ref().is_some_and(|v| v.can_edit)
    }
    pub(super) fn image_state(&self) -> Option<&str> {
        self.version.as_ref().map(|v| v.image_state.as_str())
    }
}

pub(super) fn image_copy(state: &str) -> (&'static str, &'static str, bool) {
    match state {
        "none" => (
            "Standard machine",
            "Computers start from Zuse's standard machine.",
            false,
        ),
        "queued" => (
            "Waiting to build",
            "Your machine image will be built from these settings. Until then, computers use the standard machine.",
            true,
        ),
        "building" => (
            "Building",
            "Computers keep using your previous image until this build is verified.",
            true,
        ),
        "ready" => (
            "Ready",
            "New computers start from your machine image.",
            false,
        ),
        "failed" => (
            "Build failed",
            "Computers keep using your last working image. Fix the setup script and save again.",
            true,
        ),
        _ => ("Unknown", "", true),
    }
}

/// What a successful save changes, and when: instructions, skills and files
/// reach new chats right away; the setup script only runs in a built image.
pub(super) fn saved_notice(recipe: &MachineRecipe) -> &'static str {
    let delivered = recipe.delivery(0).is_some();
    let scripted = !recipe.setup_script.trim().is_empty();
    match (delivered, scripted) {
        (false, false) => "Saved. Computers use the standard machine.",
        (true, false) => "Saved. New chats get your instructions, skills and files.",
        (false, true) => "Saved. Your setup script runs once your machine image is built.",
        (true, true) => {
            "Saved. New chats get your instructions, skills and files now; your setup script runs once your machine image is built."
        }
    }
}

/// What a running build is doing now.
pub(super) fn phase_copy(phase: &str) -> &'static str {
    match phase {
        "allocate" => "Starting a build machine",
        "setup" => "Running your setup script",
        "repositories" => "Adding repositories",
        "sanitize" => "Removing credentials and history",
        "capture" | "retire-builder" => "Saving the image",
        "verify" | "retire-verifier" => "Checking the image boots",
        "publish" => "Publishing",
        _ => "Working",
    }
}

/// Owner-facing text for a build error code.
pub(super) fn error_copy(code: &str) -> &'static str {
    match code {
        "user_image_setup_failed" => "The setup script exited with an error. Its output is below.",
        "user_image_setup_timeout" => {
            "The setup script ran past its time limit. Make it faster or raise the limit."
        }
        "user_image_setup_interrupted" => {
            "The build machine stopped while the script ran. Rebuild to try again."
        }
        "user_image_setup_network" => {
            "The build machine lost its network connection while the script ran. Zuse tries again automatically."
        }
        "user_image_runtime_files_changed" => {
            "The setup script changed Zuse's own runtime files. Leave /usr/local/bin/zuse-cloud-runtime and /usr/local/lib/zuse alone."
        }
        "user_image_runtime_started" => {
            "The setup script started Zuse's computer service. Don't start or restart zuse-runtime-supervisor."
        }
        "user_image_processes_running" => "Processes from the setup script would not stop.",
        "user_image_agent_profile_unsafe" => {
            "The setup script left an agent folder like ~/.codex unsafe, so agents would refuse it. Details are below."
        }
        "user_image_verification_failed" | "user_image_fresh_boot_rejected" => {
            "The built image didn't pass its boot check, so it was not used."
        }
        "user_image_build_deadline" => "The build took too long and was stopped.",
        "user_image_managed_base_retired" => {
            "Zuse's standard machine was updated during the build. A new build will start."
        }
        "user_image_managed_base_unavailable" | "user_image_provider_unavailable" => {
            "Waiting for build capacity."
        }
        "cloud_billing_period_missing" | "cloud_billing_hold" | "cloud_usage_hold" => {
            "Builds use cloud compute. Check your plan to build this image."
        }
        _ => "The build didn't finish. Rebuild to try again.",
    }
}

fn day(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%b %-d, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

impl RepositoryPanel {
    pub(super) fn load_machine(&mut self, cx: &mut Context<Self>) {
        self.call("machine-read", methods::CLOUD_MACHINE, json!({}), cx);
        self.load_clouds(cx);
    }
    /// "Configure with an agent": a setup chat on the account's first
    /// repository. A chat needs one, so without any the picker opens first
    /// and the chat starts once a repository is added.
    pub(super) fn configure_with_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_manage() {
            return;
        }
        if let Some(project) = self.projects.first() {
            cx.emit(StartSetupChat::on(project));
            return;
        }
        if !self.github_connected() {
            cx.emit(OpenPage(CloudPage::Repositories));
            return;
        }
        self.machine.setup_after_add = true;
        self.machine.setup_repository = None;
        self.open_palette(window, cx);
    }
    fn configure_button(&self, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        use crate::cloud_settings::kit;
        let enabled = self.can_manage() && !busy;
        kit::quiet_button("cloud-machine-configure-agent", "Set up with an agent")
            .when(!enabled, |b| b.opacity(0.5))
            .when(enabled, |b| {
                b.on_click(cx.listener(|this, _, window, cx| this.configure_with_agent(window, cx)))
            })
            .into_any_element()
    }
    pub(super) fn rebuild_machine(&mut self, cx: &mut Context<Self>) {
        if self.pending.values().any(|p| p.kind.starts_with("machine")) {
            return;
        }
        self.machine.error = None;
        self.machine.notice =
            Some("Rebuild queued. Running computers keep the image they started with.".into());
        self.call(
            "machine-rebuild",
            methods::CLOUD_MACHINE_REBUILD,
            json!({}),
            cx,
        );
        cx.notify();
    }
    pub(super) fn receive_machine(&mut self, data: Value, cx: &mut Context<Self>) {
        match serde_json::from_value::<MachineVersion>(data) {
            Ok(version) => {
                let saved = self
                    .machine
                    .version
                    .as_ref()
                    .is_some_and(|v| v.revision < version.revision);
                // A status read (a build hint, the image backstop) never
                // replaces what someone is typing; a save shows the saved text.
                let editing = !saved && self.machine_dirty(cx);
                if !editing {
                    self.machine.setup.update(cx, |input, cx| {
                        input.set_value(version.recipe.setup_script.clone(), cx)
                    });
                    self.machine.instructions.update(cx, |input, cx| {
                        input.set_value(version.recipe.instructions.clone(), cx)
                    });
                    self.machine.personal_instructions.update(cx, |input, cx| {
                        input.set_value(
                            version
                                .personal
                                .as_ref()
                                .map(|p| p.instructions.clone())
                                .unwrap_or_default(),
                            cx,
                        )
                    });
                }
                let readonly = !version.can_edit;
                for input in [&self.machine.setup, &self.machine.instructions] {
                    input.update(cx, |input, cx| input.set_readonly(readonly, cx));
                }
                let personal_saved = matches!(
                    (
                        self.machine.version.as_ref().and_then(|v| v.personal.as_ref()),
                        version.personal.as_ref()
                    ),
                    (Some(before), Some(after)) if before.revision < after.revision
                );
                if personal_saved {
                    self.machine.notice =
                        Some("Saved. Chats you start from now on get your instructions.".into());
                }
                if saved {
                    self.machine.notice = Some(saved_notice(&version.recipe).into());
                }
                let changed = self.machine.version.as_ref().is_none_or(|v| {
                    v.image_state != version.image_state || v.revision != version.revision
                });
                if changed {
                    self.machine.polls = 0;
                }
                self.machine.version = Some(version);
                self.machine.error = None;
                self.machine.poll = None;
                self.schedule_machine_poll(cx);
                self.schedule_image_check(cx);
                if let Some(draft) = self.machine.personal_draft.take() {
                    self.machine
                        .personal_instructions
                        .update(cx, |input, cx| input.set_value(draft, cx));
                    self.save_personal_machine(cx);
                }
            }
            Err(_) => {
                self.machine.error =
                    Some("Machine settings could not be verified. Reload before saving.".into())
            }
        }
        cx.notify();
    }
    /// Polls a waiting build only while the account feed is disconnected.
    pub(super) fn schedule_machine_poll(&mut self, cx: &mut Context<Self>) {
        if self.account_feed_live || !self.machine.waiting() {
            self.machine.stop_polling();
            return;
        }
        if self.machine.poll.is_some() {
            return;
        }
        let delay = fallback_delay(std::time::Duration::from_secs(10), self.machine.polls);
        self.machine.polls = self.machine.polls.saturating_add(1);
        self.machine.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.machine.poll = None;
                if !this.pending.values().any(|p| p.kind.starts_with("machine")) {
                    this.load_machine(cx);
                }
            });
        }));
    }
    pub(super) fn save_machine(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.machine.version.as_ref() else {
            return;
        };
        if self.pending.values().any(|p| p.kind.starts_with("machine")) {
            return;
        }
        let mut recipe = version.recipe.clone();
        recipe.setup_script = self.machine.setup.read(cx).value(cx);
        recipe.instructions = self.machine.instructions.read(cx).value(cx);
        if let Err(code) = recipe.validate() {
            self.machine.error = Some(match code {
                "machine_recipe_text_too_large" => {
                    "Keep the setup script and instructions under 64 KiB each.".into()
                }
                _ => "Check the machine settings and try again.".into(),
            });
            cx.notify();
            return;
        }
        self.machine.error = None;
        self.machine.notice = None;
        self.call(
            "machine-save",
            methods::CLOUD_MACHINE_SAVE,
            json!({"expectedRevision":version.revision,"recipe":recipe}),
            cx,
        );
        cx.notify();
    }
    /// Restore an earlier shared version as a new version.
    fn restore_machine(&mut self, revision: i64, cx: &mut Context<Self>) {
        let Some(version) = self.machine.version.as_ref() else {
            return;
        };
        if !version.can_edit || self.pending.values().any(|p| p.kind.starts_with("machine")) {
            return;
        }
        self.machine.error = None;
        self.machine.notice = None;
        self.call(
            "machine-restore",
            methods::CLOUD_MACHINE_SAVE,
            json!({"expectedRevision":version.revision,"recipe":version.recipe,"restoreRevision":revision}),
            cx,
        );
        cx.notify();
    }
    pub(super) fn machine_dirty(&self, cx: &App) -> bool {
        self.machine.version.as_ref().is_some_and(|v| {
            self.machine.setup.read(cx).value(cx).trim() != v.recipe.setup_script.trim()
                || self.machine.instructions.read(cx).value(cx).trim()
                    != v.recipe.instructions.trim()
        })
    }
    fn discard_machine(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.machine.version.clone() else {
            return;
        };
        self.machine.setup.update(cx, |input, cx| {
            input.set_value(version.recipe.setup_script.clone(), cx)
        });
        self.machine.instructions.update(cx, |input, cx| {
            input.set_value(version.recipe.instructions.clone(), cx)
        });
        let personal = version
            .personal
            .as_ref()
            .map(|p| p.instructions.clone())
            .unwrap_or_default();
        self.machine
            .personal_instructions
            .update(cx, |input, cx| input.set_value(personal, cx));
        self.machine.error = None;
        self.machine.notice = None;
        cx.notify();
    }
    /// The Machine page's save: the shared recipe (when you may edit it),
    /// then your own instructions once that reply lands.
    pub(super) fn save_machine_page(&mut self, cx: &mut Context<Self>) {
        if self.pending.values().any(|p| p.kind.starts_with("machine")) {
            return;
        }
        let shared = self.machine_dirty(cx) && self.machine.editable();
        let personal = self.personal_machine_dirty(cx);
        if shared {
            if personal {
                self.machine.personal_draft =
                    Some(self.machine.personal_instructions.read(cx).value(cx));
            }
            self.save_machine(cx);
        } else if personal {
            self.save_personal_machine(cx);
        }
    }
    fn open_skill(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let skill = index.and_then(|i| {
            self.machine
                .version
                .as_ref()
                .and_then(|v| v.personal.as_ref())
                .and_then(|p| p.skills.get(i).cloned())
        });
        let (name, content) = skill.map(|k| (k.name, k.content)).unwrap_or_default();
        self.machine
            .skill_name
            .update(cx, |input, cx| input.set_value(name, cx));
        self.machine
            .skill_content
            .update(cx, |input, cx| input.set_value(content, cx));
        self.machine.skill_edit = Some(index);
        self.machine.error = None;
        cx.notify();
    }
    fn save_skill(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.machine.skill_edit else {
            return;
        };
        let Some(mut skills) = self
            .machine
            .version
            .as_ref()
            .and_then(|v| v.personal.as_ref())
            .map(|p| p.skills.clone())
        else {
            return;
        };
        let name = self.machine.skill_name.read(cx).value(cx).trim().to_owned();
        let content = self.machine.skill_content.read(cx).value(cx);
        if name.is_empty() || content.trim().is_empty() {
            self.machine.error = Some("Give the skill a name and its SKILL.md.".into());
            cx.notify();
            return;
        }
        let skill = MachineSkill { name, content };
        match edit.filter(|i| *i < skills.len()) {
            Some(i) => skills[i] = skill,
            None => skills.push(skill),
        }
        self.save_personal_skills(skills, cx);
        if self.machine.error.is_none() {
            self.machine.skill_edit = None;
        }
    }
    fn remove_skill(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(mut skills) = self
            .machine
            .version
            .as_ref()
            .and_then(|v| v.personal.as_ref())
            .map(|p| p.skills.clone())
        else {
            return;
        };
        if index < skills.len() {
            skills.remove(index);
            self.machine.skill_edit = None;
            self.save_personal_skills(skills, cx);
        }
    }
    /// Where cloud computers run, what sizes they come in and when they sleep.
    fn machine_size(&self, cx: &mut Context<Self>) -> Div {
        use super::plan::{DEFAULT_MACHINE, LARGE_MACHINE, SLEEP_AFTER_MINUTES};
        use crate::cloud_settings::kit;
        let runs_on = self.runs_on_row(cx);
        let value = |text: String| Some(s::description_text(text).into_any_element());
        kit::section(
            "Computer",
            "",
            None,
            column()
                .child(kit::row_item(
                    runs_on.is_none(),
                    None,
                    "Size",
                    "You choose when you start a chat.",
                    value(format!("{DEFAULT_MACHINE}  or  {LARGE_MACHINE}")),
                ))
                .child(kit::row_item(
                    false,
                    None,
                    "Sleep",
                    "Uses no minutes while asleep. Wakes when you reply.",
                    value(format!("After {SLEEP_AFTER_MINUTES} quiet minutes")),
                ))
                .map(|rows| match runs_on {
                    Some(runs_on) => column().child(runs_on).child(rows),
                    None => rows,
                }),
        )
    }

    /// One editable text of the machine: a line saying what is in it, and
    /// the editor under it once opened. Unsaved text always stays in view.
    fn machine_text_row(
        &self,
        text: MachineText,
        title: &'static str,
        about: &'static str,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        use super::form;
        use crate::cloud_settings::kit;
        let (input, saved) = match text {
            MachineText::Setup => (
                &self.machine.setup,
                self.machine
                    .version
                    .as_ref()
                    .map(|v| &v.recipe.setup_script),
            ),
            MachineText::Instructions => (
                &self.machine.instructions,
                self.machine
                    .version
                    .as_ref()
                    .map(|v| &v.recipe.instructions),
            ),
        };
        let value = input.read(cx).value(cx);
        let dirty = saved.is_some_and(|saved| saved.trim() != value.trim());
        let open = dirty || self.machine.open_text.contains(&text);
        let summary = value
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with("#!"))
            .map(str::to_owned);
        let label = match (open, editable, summary.is_some()) {
            (true, ..) => "Done",
            (_, false, _) => "View",
            (_, _, true) => "Edit",
            _ => "Add",
        };
        let detail = if open {
            about.to_owned()
        } else {
            summary.unwrap_or_else(|| about.to_owned())
        };
        let toggle = (!dirty && (editable || !value.trim().is_empty())).then(|| {
            kit::quiet_button(SharedString::from(format!("cloud-machine-{text:?}")), label)
                .aria_label(SharedString::from(format!(
                    "{label} {}",
                    title.to_lowercase()
                )))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let open = &mut this.machine.open_text;
                    if !open.remove(&text) {
                        open.insert(text);
                        if editable {
                            let input = match text {
                                MachineText::Setup => &this.machine.setup,
                                MachineText::Instructions => &this.machine.instructions,
                            };
                            input.update(cx, |input, cx| input.focus(cx));
                        }
                    }
                    cx.notify();
                }))
                .into_any_element()
        });
        column()
            .child(
                s::row(false)
                    .flex_nowrap()
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(s::title_text(title))
                            .child(s::description_text(detail).truncate()),
                    )
                    .children(toggle),
            )
            .when(open, |v| {
                v.child(
                    div()
                        .px(px(kit::INSET))
                        .pb(px(kit::INSET))
                        .child(form::script_box(input.clone())),
                )
            })
    }

    fn machine_image_card(
        &self,
        version: &MachineVersion,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        use super::form;
        use crate::cloud_settings::kit;
        let (label, detail, _) = image_copy(&version.image_state);
        let build = version.image.as_ref();
        let detail: SharedString = match (version.image_state.as_str(), build) {
            ("building", Some(b)) => format!(
                "{}. Computers keep using your previous image until this build is verified.",
                phase_copy(b.phase.as_deref().unwrap_or_default())
            )
            .into(),
            ("queued", Some(b)) if b.error.is_some() => {
                error_copy(b.error.as_deref().unwrap_or_default()).into()
            }
            // Ready and standard images need no sentence; the pill says it.
            ("ready" | "none", _) => SharedString::default(),
            _ => detail.into(),
        };
        let built = match build {
            Some(b) if b.state == "ready" => b
                .built_at
                .map(|at| format!("Version {} · built {}", b.recipe_revision, day(at)))
                .unwrap_or_default(),
            _ => format!("Version {}", version.revision),
        };
        let detail = if detail.is_empty() {
            built.into()
        } else {
            detail
        };
        let mut body = column().child(kit::row_item(
            true,
            None,
            "Image",
            detail,
            Some(kit::status(label, image_tone(&version.image_state)).into_any_element()),
        ));
        if version.image_state == "building" {
            body = body.child(div().px(px(kit::INSET)).pb(px(12.)).child(kit::meter(
                build_fraction(build.and_then(|b| b.phase.as_deref()).unwrap_or_default()),
                6.,
            )));
        }
        if let Some(error) = version.image_error.as_deref() {
            body = body.child(
                div()
                    .px(px(kit::INSET))
                    .pb(px(12.))
                    .child(form::message(error_copy(error), true)),
            );
        }
        if let Some(log) = build
            .and_then(|b| b.log_excerpt.clone())
            .filter(|l| !l.is_empty())
        {
            body = body.child(
                div()
                    .mx(px(kit::INSET))
                    .mb(px(12.))
                    .p(px(10.))
                    .max_h(px(180.))
                    .overflow_hidden()
                    .rounded(px(6.))
                    .bg(s::frame_bg())
                    .child(form::mono(log)),
            );
        }
        if let Some(good) = &version.last_good_image {
            let line = match good.built_at {
                Some(at) => format!(
                    "New computers use your last working image: version {}, built {}.",
                    good.recipe_revision,
                    day(at)
                ),
                None => "New computers use your last working image.".into(),
            };
            body = body.child(div().px(px(kit::INSET)).pb(px(12.)).child(kit::help(line)));
        }
        // It builds by itself; a manual rebuild stays in the "…" menu.
        let rebuild = (version.image_state != "none" && version.can_edit).then(|| {
            self.overflow_menu(
                "cloud-machine-more".into(),
                "More image actions".into(),
                busy || version.image_state == "building",
                vec![super::presentation::MenuItem {
                    id: "cloud-machine-rebuild".into(),
                    glyph: "refresh",
                    label: "Rebuild now".into(),
                    danger: false,
                    run: std::rc::Rc::new(
                        |this: &mut RepositoryPanel,
                         _: &mut Window,
                         cx: &mut Context<RepositoryPanel>| {
                            this.rebuild_machine(cx)
                        },
                    ),
                }],
                cx,
            )
        });
        body = body
            .child(self.machine_text_row(
                MachineText::Setup,
                "Setup script",
                "Runs once with sudo when the image is built. Install what every repository needs.",
                version.can_edit,
                cx,
            ))
            .child(self.machine_text_row(
                MachineText::Instructions,
                if self.owner.as_ref().is_some_and(|o| o.1.is_some()) {
                    "Workspace instructions"
                } else {
                    "Instructions"
                },
                "Given to every agent in new chats, alongside the repository's AGENTS.md.",
                version.can_edit,
                cx,
            ));
        let recipe = &version.recipe;
        let extras: Vec<&str> = recipe
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .chain(recipe.files.iter().map(|file| file.path.as_str()))
            .collect();
        if !extras.is_empty() {
            body = body.child(kit::row_item(
                false,
                None,
                match (recipe.skills.is_empty(), recipe.files.is_empty()) {
                    (false, true) => "Skills",
                    (true, false) => "Files",
                    _ => "Skills and files",
                },
                extras.join(", "),
                None,
            ));
        }
        // Members without edit rights read the shared recipe; the pill says
        // why there is nothing to save.
        let view_only = (!version.can_edit).then(|| {
            row()
                .items_center()
                .gap(px(2.))
                .child(kit::pill("View only", kit::Tone::Neutral))
                .child(kit::info_tip("Setup is view only", READ_ONLY_NOTE))
        });
        let actions = row()
            .items_center()
            .gap(px(4.))
            .children(view_only)
            .when(self.can_manage(), |v| {
                v.child(self.configure_button(busy, cx))
            })
            .children(rebuild)
            .into_any_element();
        kit::section("Setup", "", Some(actions), body)
    }

    /// Every saved version, newest first. Restoring saves an earlier
    /// version again as a new one; nothing is rewritten.
    fn machine_history(
        &self,
        version: &MachineVersion,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        use super::presentation::MenuItem;
        use crate::cloud_settings::kit;
        if version.history.len() < 2 {
            return None;
        }
        let mut rows = column();
        for (index, entry) in version.history.iter().enumerate() {
            let current = entry.revision == version.revision;
            let mut detail = vec![day(entry.created_at)];
            detail.push(if entry.by_you {
                "by you".into()
            } else {
                "by a teammate".into()
            });
            if let Some(from) = entry.restored_from {
                detail.push(format!("restored version {from}"));
            }
            if !entry.summary.is_empty() {
                detail.push(entry.summary.clone());
            }
            let revision = entry.revision;
            let trailing = if current {
                Some(kit::pill("Current", kit::Tone::Ready).into_any_element())
            } else if version.can_edit {
                Some(self.overflow_menu(
                    SharedString::from(format!("cloud-machine-version-{revision}")),
                    format!("More for version {revision}").into(),
                    busy,
                    vec![MenuItem {
                        id: SharedString::from(format!("cloud-machine-restore-{revision}")),
                        glyph: "restart",
                        label: "Restore this version".into(),
                        danger: false,
                        run: std::rc::Rc::new(move |this: &mut RepositoryPanel, _, cx| {
                            this.restore_machine(revision, cx)
                        }),
                    }],
                    cx,
                ))
            } else {
                None
            };
            rows = rows.child(kit::row_item(
                index == 0,
                Some(kit::icon_tile("history", 28.).into_any_element()),
                format!("Version {revision}"),
                detail.join(" · "),
                trailing,
            ));
        }
        Some(kit::section(
            "Version history",
            if version.can_edit {
                "Every save is kept. Restoring saves that version again as the newest one."
            } else {
                "Every save is kept. Owners, admins and developers can restore one."
            },
            None,
            rows,
        ))
    }

    pub(super) fn render_machine(&self, cx: &mut Context<Self>) -> Div {
        use super::form;
        use crate::cloud_settings::kit;
        let busy = self.pending.values().any(|p| p.kind.starts_with("machine"));
        let mut root = column()
            .gap(px(kit::SECTION_GAP))
            .child(self.machine_size(cx))
            .children(self.clouds_dialog(cx));
        let Some(version) = &self.machine.version else {
            root = root.child(kit::section(
                "Image",
                if busy {
                    "Loading your machine…"
                } else {
                    "Your machine couldn't be loaded. Refresh to try again."
                },
                None,
                div(),
            ));
            if let Some(error) = &self.machine.error {
                root = root.child(form::message(error, true));
            }
            return root;
        };
        root = root.child(self.machine_image_card(version, busy, cx));
        if let Some(history) = self.machine_history(version, busy, cx) {
            root = root.child(history);
        }
        if let Some(personal) = self.personal_machine_section(version, busy, cx) {
            root = root.child(personal);
        }
        if let Some(notice) = &self.machine.notice {
            root = root.child(form::message(notice, false));
        }
        if let Some(error) = &self.machine.error {
            root = root.child(form::message(error, true));
        }
        root.child(form::save_bar(
            "cloud-machine",
            self.viewport,
            (self.machine_dirty(cx) && version.can_edit) || self.personal_machine_dirty(cx),
            busy,
            |this, cx| this.discard_machine(cx),
            |this, cx| this.save_machine_page(cx),
            cx,
        ))
    }
}

/// Shown to workspace members and billing roles instead of a save bar.
pub(super) const READ_ONLY_NOTE: &str = "Only owners, admins and developers change the workspace machine. Your own instructions and skills are below.";
/// How personal and workspace settings combine.
pub(super) const PERSONAL_NOTE: &str = "Added to the chats you start, at start; never built into the image. Yours win over the workspace's, and a repository's own AGENTS.md wins over both.";

/// The pill tone for a machine image state.
pub(super) fn image_tone(state: &str) -> crate::cloud_settings::kit::Tone {
    use crate::cloud_settings::kit::Tone;
    match state {
        "ready" => Tone::Ready,
        "queued" | "building" => Tone::Progress,
        "failed" => Tone::Error,
        "none" => Tone::Neutral,
        _ => Tone::Attention,
    }
}

/// How far along a running build is, by phase, for its dithered meter.
pub(super) fn build_fraction(phase: &str) -> f32 {
    match phase {
        "allocate" => 0.1,
        "setup" => 0.35,
        "repositories" => 0.5,
        "sanitize" => 0.6,
        "capture" | "retire-builder" => 0.75,
        "verify" | "retire-verifier" => 0.88,
        "publish" => 0.96,
        _ => 0.05,
    }
}
