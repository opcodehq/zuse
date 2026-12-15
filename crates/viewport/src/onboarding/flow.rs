//! The order of onboarding and its skip rules, apart from any view so both
//! hosts and the tests read the same answers.
use std::collections::BTreeSet;

/// One page of onboarding, in the order they appear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    #[default]
    SignIn,
    /// Join an invitation, or name a new workspace. The one required step.
    Workspace,
    /// Invite teammates into the workspace just created.
    Invite,
    /// Agent CLIs installed on this computer and their logins. Desktop only.
    LocalAgents,
    /// Connect GitHub and choose repositories, or add a folder here.
    Repositories,
    /// AI subscriptions cloud computers use, connected for this workspace.
    CloudAgents,
    /// A teammate links their own GitHub, so cloud chats push and open pull
    /// requests as them. Only on the way into someone else's workspace.
    LinkGithub,
    /// Slack, Linear and the phone app.
    Anywhere,
    /// Choose a Cloud plan and pay, or keep using Zuse on this computer.
    Plan,
    /// What the base computer is, its first build with the connected
    /// repositories, and the setup chat that configures it. Replaces the
    /// first task once a plan is active.
    BaseComputer,
    /// A starter task on one repository.
    FirstTask,
}

impl Step {
    pub const ALL: [Step; 11] = [
        Step::SignIn,
        Step::Workspace,
        Step::Invite,
        Step::LocalAgents,
        Step::Repositories,
        Step::CloudAgents,
        Step::LinkGithub,
        Step::Anywhere,
        Step::Plan,
        Step::BaseComputer,
        Step::FirstTask,
    ];
    /// Every step but naming the workspace can be skipped. Skipping sign-in
    /// means using Zuse on this computer without an account; skipping the
    /// plan means keeping Zuse on this computer for now.
    pub fn skippable(self) -> bool {
        self != Step::Workspace
    }
    /// Deep-link and fixture names.
    pub fn slug(self) -> &'static str {
        match self {
            Step::SignIn => "sign-in",
            Step::Workspace => "workspace",
            Step::Invite => "invite",
            Step::LocalAgents => "local-agents",
            Step::Repositories => "repositories",
            Step::CloudAgents => "agents",
            Step::LinkGithub => "link-github",
            Step::Anywhere => "anywhere",
            Step::Plan => "plan",
            Step::BaseComputer => "base-computer",
            Step::FirstTask => "first-task",
        }
    }
    /// Also reads the names the earlier Cloud setup used (`setup`, `start`).
    pub fn from_slug(slug: &str) -> Option<Step> {
        match slug {
            "welcome" | "setup" => Some(Step::Repositories),
            "start" => Some(Step::FirstTask),
            _ => Self::ALL.into_iter().find(|s| s.slug() == slug),
        }
    }
}

/// Where onboarding runs and what the account already has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The desktop app: this computer's agents and folders can be set up.
    pub desktop: bool,
    pub signed_in: bool,
    /// A workspace is selected for the signed-in account.
    pub has_workspace: bool,
    /// Whether this person may invite people into it; `None` until its
    /// role is known.
    pub can_invite: Option<bool>,
    /// Whether this person may choose the workspace's plan (owners, admins
    /// and billing members); `None` until the role is known.
    pub can_pay: Option<bool>,
    /// Whether the workspace has an active Cloud plan; `None` until read.
    pub subscribed: Option<bool>,
    /// Repositories connected to the workspace's cloud.
    pub repositories: usize,
    /// Whether this person's own GitHub is linked.
    pub github: GithubIdentity,
}

/// This person's own GitHub link, apart from the workspace's installation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GithubIdentity {
    /// Not read yet.
    #[default]
    Unknown,
    /// No GitHub on this server, or no Cloud here at all.
    Unavailable,
    Unlinked,
    Linked,
}

/// Which way through the steps this person is going.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Path {
    /// Signed in, with a workspace they named.
    #[default]
    Account,
    /// "Use on this computer without an account".
    Local,
    /// Joined someone else's workspace, which is already set up: only their
    /// own logins are left to connect.
    Joined,
}

#[derive(Clone, Debug, Default)]
pub struct Flow {
    step: Step,
    path: Path,
    skipped: BTreeSet<Step>,
    finished: bool,
    /// This person named a new workspace here, so inviting comes next.
    created: bool,
    /// Reopened part-way for a workspace that already exists ("Set up
    /// Cloud", a workspace created from the switcher): this computer's
    /// agents were set up the first time.
    resumed: bool,
    /// A checkout was opened from the Plan step: the plan arriving shows
    /// there as active instead of walking past it.
    checkout: bool,
    /// "Keep using Zuse on this computer for now" on the Plan step.
    kept_local: bool,
    /// GitHub linking was started from its step: once linked, the step stays
    /// to show what the link reaches instead of walking past.
    linking_github: bool,
}

impl Flow {
    pub fn current(&self) -> Step {
        self.step
    }
    pub fn path(&self) -> Path {
        self.path
    }
    pub fn finished(&self) -> bool {
        self.finished
    }
    pub fn was_skipped(&self, step: Step) -> bool {
        self.skipped.contains(&step)
    }
    /// The person chose to keep Zuse on this computer instead of a plan.
    pub fn kept_local(&self) -> bool {
        self.kept_local
    }
    /// The steps this person walks through, in order.
    pub fn steps(&self, facts: &Facts) -> Vec<Step> {
        Step::ALL
            .into_iter()
            .filter(|step| self.includes(*step, facts))
            .collect()
    }
    fn includes(&self, step: Step, facts: &Facts) -> bool {
        match step {
            Step::SignIn => true,
            Step::Workspace | Step::CloudAgents => self.path != Path::Local,
            // Whoever set the workspace up linked theirs; a teammate who
            // joined links their own.
            Step::LinkGithub => {
                self.path == Path::Joined && facts.github != GithubIdentity::Unavailable
            }
            Step::Invite => self.path == Path::Account && self.created,
            Step::LocalAgents => facts.desktop && !self.resumed,
            // Without an account only a folder on this computer can be added.
            Step::Repositories => match self.path {
                Path::Account => true,
                Path::Local => facts.desktop,
                Path::Joined => false,
            },
            Step::Anywhere => self.path == Path::Account,
            // Owners pay once for the workspace; members never do. A plan
            // already active is walked past, unless it was bought here.
            Step::Plan => {
                let offered = match self.path {
                    Path::Account => facts.can_pay != Some(false),
                    Path::Joined => facts.can_pay == Some(true) && facts.subscribed == Some(false),
                    Path::Local => false,
                };
                offered && (facts.subscribed != Some(true) || self.checkout)
            }
            // A paid workspace with repositories builds its base computer
            // and opens the setup chat instead of a first task.
            Step::BaseComputer => self.builds_base_computer(facts),
            Step::FirstTask => self.path != Path::Joined && !self.builds_base_computer(facts),
        }
    }
    fn builds_base_computer(&self, facts: &Facts) -> bool {
        self.path == Path::Account
            && !self.kept_local
            && facts.can_pay != Some(false)
            && facts.subscribed == Some(true)
            && facts.repositories > 0
    }
    /// A step the account has already done, which the flow walks past.
    fn satisfied(&self, step: Step, facts: &Facts) -> bool {
        match step {
            Step::SignIn => facts.signed_in && self.path != Path::Local,
            Step::Workspace => facts.has_workspace,
            // Members can't invite; the step waits while the role loads.
            Step::Invite => facts.can_invite == Some(false),
            // The plan turned out to be active already (or this person may
            // not choose one): nothing to pay for.
            Step::Plan => !self.includes(Step::Plan, facts),
            // Already linked before reaching the step: nothing to do.
            Step::LinkGithub => facts.github == GithubIdentity::Linked && !self.linking_github,
            _ => false,
        }
    }
    /// Moves off sign-in once signed in, and off the workspace step once
    /// one is selected. Returns whether the step changed.
    pub fn sync(&mut self, facts: &Facts) -> bool {
        let before = (self.step, self.finished);
        while !self.finished && self.satisfied(self.step, facts) {
            self.advance(facts);
        }
        before != (self.step, self.finished)
    }
    pub fn advance(&mut self, facts: &Facts) {
        let steps = self.steps(facts);
        match steps.iter().position(|s| *s == self.step) {
            Some(index) if index + 1 < steps.len() => self.step = steps[index + 1],
            Some(_) => self.finished = true,
            // A step this path doesn't have: continue at the next one it does.
            None => match steps.into_iter().find(|s| *s > self.step) {
                Some(next) => self.step = next,
                None => self.finished = true,
            },
        }
    }
    /// The step Back returns to: the previous one not already done.
    fn previous(&self, facts: &Facts) -> Option<Step> {
        let steps = self.steps(facts);
        let index = steps.iter().position(|s| *s == self.step)?;
        steps[..index]
            .iter()
            .rev()
            .copied()
            .find(|s| !self.satisfied(*s, facts))
    }
    pub fn can_go_back(&self, facts: &Facts) -> bool {
        self.previous(facts).is_some()
    }
    pub fn back(&mut self, facts: &Facts) {
        if let Some(previous) = self.previous(facts) {
            if previous == Step::SignIn {
                // Back to sign-in offers the account path again.
                self.path = Path::Account;
            }
            self.step = previous;
        }
    }
    /// Skips the current step. On sign-in, that is local mode; on the plan,
    /// keeping Zuse on this computer for now.
    pub fn skip(&mut self, facts: &Facts) {
        if !self.step.skippable() {
            return;
        }
        if self.step == Step::SignIn {
            self.path = Path::Local;
        }
        if self.step == Step::Plan {
            self.kept_local = true;
        }
        self.skipped.insert(self.step);
        self.advance(facts);
    }
    /// "Use on this computer without an account".
    pub fn use_locally(&mut self, facts: &Facts) {
        if self.step == Step::SignIn {
            self.skip(facts);
        }
    }
    /// "Keep using Zuse on this computer for now": no plan, so no cloud;
    /// onboarding finishes on this computer.
    pub fn keep_local(&mut self, facts: &Facts) {
        if self.step == Step::Plan {
            self.skip(facts);
        }
    }
    /// "Connect GitHub" was pressed on the Link your GitHub step.
    pub fn linking_github(&mut self) {
        self.linking_github = true;
    }
    /// A checkout was opened from the Plan step.
    pub fn checking_out(&mut self) {
        self.checkout = true;
        self.kept_local = false;
    }
    /// The workspace about to be selected is someone else's.
    pub fn joining(&mut self) {
        if self.path != Path::Local {
            self.path = Path::Joined;
        }
    }
    /// A workspace about to be created is this person's own.
    pub fn creating(&mut self) {
        if self.path == Path::Joined {
            self.path = Path::Account;
        }
        self.created = true;
    }
    /// Reopens the flow at `step`, for "Set up Cloud" and new workspaces.
    pub fn open_at(&mut self, step: Step) {
        self.step = step;
        self.finished = false;
        self.resumed = true;
        if self.path == Path::Joined && matches!(step, Step::Repositories | Step::Invite) {
            self.path = Path::Account;
        }
        if step == Step::Invite {
            self.created = true;
        }
    }
    pub fn finish(&mut self) {
        self.finished = true;
    }
}
