//! Live state for setup chats' `MachineImageProposal` rows: each proposal
//! with the account's machine, read through the desktop's engine; the bar
//! above a setup chat's composer that rebuilds its draft, and the build
//! card that follows the image build to ready or failed ([`setup_panel`]).
//! One app-wide entity, so every chat showing a proposal shares the same
//! reads; while a build runs it follows the account feed's `machine-image`
//! hints, with a light poll only while the feed is down.

use crate::state::AppState;
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use zuse_protocol::machine_setup::ProposalView;
use zuse_rpc::methods;
use zuse_viewport::privacy::SensitiveText;
use zuse_viewport::ui_block::{MachineSetupAction, MachineSetupDirectory, ProposalCard};

/// How often an active build is reread while the account feed is down.
const BUILD_POLL: std::time::Duration = std::time::Duration::from_secs(5);
/// How often an active build's elapsed times repaint.
const TICK: std::time::Duration = std::time::Duration::from_secs(1);

/// A chat's "Ask agent to fix": sends this text as the user's message.
pub type FixSender = std::rc::Rc<dyn Fn(String, &mut Window, &mut App)>;

pub struct MachineSetupCards {
    state: Entity<AppState>,
    cards: HashMap<String, ProposalCard>,
    /// Proposals asked for, so a re-render never refetches.
    requested: HashSet<String>,
    /// Repaints (and, while the feed is down, rereads) an active build.
    poll: Option<Task<()>>,
    /// The account feed, followed while a build is active: its
    /// `machine-image` hints reread the build at once.
    feed: Option<Task<()>>,
    feed_live: bool,
    tasks: Vec<Task<()>>,
    /// The account the cards were read for; another account starts over.
    owner: Option<(String, Option<String>)>,
    /// When this app saw each build phase start, by proposal.
    seen: HashMap<String, Vec<(String, i64)>>,
    /// Build cards showing their log, and finished ones closed.
    log_open: HashSet<String>,
    dismissed: HashSet<String>,
}

struct Shared(Entity<MachineSetupCards>);
impl Global for Shared {}

fn owner(state: &AppState) -> Option<(String, Option<String>)> {
    Some((
        state.cloud_user_id()?.to_owned(),
        state.cloud_organization_id().map(str::to_owned),
    ))
}

/// What one account feed frame means for an active build: whether the feed
/// is (still) live, and whether a `machine-image` hint asks for a reread.
fn feed_frame(data: &Value) -> (Option<bool>, bool) {
    match data["type"].as_str() {
        // Connecting reads once, for hints missed while it was down.
        Some("connected") => (Some(true), true),
        Some("revalidate") if data["live"] == true => (Some(true), true),
        Some("reset") => (None, true),
        Some("events") => (
            None,
            data["events"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|event| event["kind"] == "machine-image"),
        ),
        Some("reconnecting" | "disabled" | "closed" | "error") => (Some(false), false),
        _ => (None, false),
    }
}

fn active(card: &ProposalCard) -> bool {
    card.view.as_ref().is_some_and(|v| {
        v.proposal.state == "applied"
            && matches!(v.machine.image_state.as_str(), "queued" | "building")
    })
}

/// Plain words for a refused apply or discard.
pub fn error_copy(error: &str) -> String {
    let known = [
        (
            "machine_setup_repository_unavailable",
            "A repository isn't reachable through your GitHub connection. Grant access in Settings → Cloud computer → Repositories, then press Rebuild again.",
        ),
        (
            "machine_setup_github_required",
            "Connect GitHub in Settings → Cloud computer → Repositories to add repositories.",
        ),
        (
            "machine_setup_proposal_stale",
            "Your setup script changed in Settings since this draft. Ask the agent to update it.",
        ),
        (
            "machine_setup_proposal_superseded",
            "A newer draft replaced this one.",
        ),
        (
            "machine_revision_changed",
            "Your machine settings changed meanwhile. Ask the agent to update the draft.",
        ),
        (
            "cloud_billing",
            "Image builds use cloud compute. Check your plan to rebuild.",
        ),
        (
            "shared_credit_exhausted",
            "Image builds use cloud compute. Check your plan to rebuild.",
        ),
        (
            "forbidden",
            "A workspace owner, admin, or developer can apply this draft.",
        ),
    ];
    known
        .iter()
        .find(|(code, _)| error.contains(code))
        .map(|(_, text)| (*text).to_owned())
        .unwrap_or_else(|| "The image change didn't go through. Try again.".to_owned())
}

/// The quiet "Open in Settings" glyph of the bar and the build card.
fn settings_link(id: &'static str, color: Hsla) -> Stateful<Div> {
    use crate::tooltip::TooltipExt as _;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Link)
        .aria_label("Open in Settings")
        .tab_index(0)
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(crate::theme::wash(0.08)))
        .tip_above("Open in Settings")
        .child(
            crate::icons::icon(crate::icons::SETTINGS_MINIMALISTIC)
                .size(px(13.))
                .text_color(color),
        )
        .on_click(|_, window, cx| {
            cx.stop_propagation();
            window.dispatch_action(Box::new(zuse_viewport::ui_block::OpenMachineSettings), cx);
        })
}

/// What sits above a setup chat's composer: the newest image build this
/// chat started, followed live until it is ready or failed, and the bar
/// offering Rebuild while the chat's draft differs from the saved
/// configuration. `proposals` are the ones the chat shows, oldest first.
pub fn setup_panel(
    proposals: &[String],
    fix: FixSender,
    view: EntityId,
    cx: &mut App,
) -> Option<AnyElement> {
    if proposals.is_empty() {
        return None;
    }
    let shared = cx.try_global::<Shared>()?.0.clone();
    let build = build_card(&shared, proposals, fix, view, cx);
    let bar = draft_bar(&shared, proposals, cx);
    if build.is_none() && bar.is_none() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(build)
            .children(bar)
            .into_any_element(),
    )
}

/// The newest applied proposal of the chat with its card, when its build is
/// still worth showing: while it runs, and once finished until closed or a
/// newer draft takes over.
fn applied_build(
    cards: &MachineSetupCards,
    proposals: &[String],
) -> Option<(String, ProposalCard)> {
    let newest = |state: Option<&str>| {
        proposals
            .iter()
            .filter_map(|id| cards.cards.get_key_value(id))
            .filter(|(_, c)| {
                c.view
                    .as_ref()
                    .is_some_and(|v| state.is_none_or(|s| v.proposal.state == s))
            })
            .max_by_key(|(_, c)| c.view.as_ref().map(|v| v.proposal.created_at))
            .map(|(id, c)| (id.clone(), c.clone()))
    };
    let (id, card) = newest(Some("applied"))?;
    let latest = newest(None).map(|(id, _)| id);
    let view = card.view.as_ref()?;
    view.machine.image.as_ref()?;
    let finished = !active(&card);
    if finished && (cards.dismissed.contains(&id) || latest.as_deref() != Some(id.as_str())) {
        return None;
    }
    Some((id, card))
}

fn build_card(
    shared: &Entity<MachineSetupCards>,
    proposals: &[String],
    fix: FixSender,
    entity: EntityId,
    cx: &mut App,
) -> Option<AnyElement> {
    use zuse_viewport::ui_block::{
        StepMark, build_steps, duration_copy, failed_step, fix_message, log_tail,
    };
    let cards = shared.read(cx);
    let (id, card) = applied_build(cards, proposals)?;
    let seen = cards.seen.get(&id).cloned().unwrap_or_default();
    let log_open = cards.log_open.contains(&id);
    let view = card.view.clone()?;
    let build = view.machine.image.clone()?;
    let theme = crate::theme::Theme::of(cx).clone();
    let now = chrono::Utc::now().timestamp_millis();
    let repositories: Vec<String> = view
        .proposal
        .repositories
        .iter()
        .map(|r| r.trim_start_matches("github.com/").to_owned())
        .collect();
    let steps = build_steps(&build, repositories.len(), &seen, now);
    let state = build.state.as_str();
    let total = match state {
        "ready" => build.started_at.zip(build.built_at).map(|(a, b)| b - a),
        "building" => build.started_at.map(|a| now - a),
        _ => None,
    }
    .filter(|ms| *ms >= 0)
    .map(duration_copy);
    let title = match state {
        "ready" => "Image ready — new cloud chats use it".to_owned(),
        "failed" => "Image build failed".to_owned(),
        "queued" => "Image build queued".to_owned(),
        _ => "Building your machine image".to_owned(),
    };
    let lead: AnyElement = match state {
        "ready" => crate::icons::icon(crate::icons::CHECK_CIRCLE)
            .size(px(14.))
            .text_color(theme.success)
            .into_any_element(),
        "failed" => crate::icons::icon(crate::icons::ALERT_CIRCLE)
            .size(px(14.))
            .text_color(theme.danger)
            .into_any_element(),
        _ => crate::loaders::mini_mono_spinner(
            "machine-build-lead",
            2.,
            theme.text_muted,
            entity,
            cx,
        )
        .into_any_element(),
    };
    let toggle = |key: &'static str| {
        let shared = shared.clone();
        let id = id.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            shared.update(cx, |cards, cx| {
                let set = if key == "log" {
                    &mut cards.log_open
                } else {
                    &mut cards.dismissed
                };
                if !set.remove(&id) {
                    set.insert(id.clone());
                }
                cx.notify();
            });
        }
    };
    let header = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(lead)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title),
        )
        .when_some(total, |row, total| {
            row.child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(if state == "ready" {
                        format!("took {total}")
                    } else {
                        total
                    }),
            )
        })
        .child(settings_link("machine-build-settings", theme.text_muted))
        .when(matches!(state, "ready" | "failed"), |row| {
            row.child(
                div()
                    .id("machine-build-close")
                    .role(Role::Button)
                    .aria_label("Close")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(crate::theme::wash(0.08)))
                    .child(
                        crate::icons::icon(crate::icons::CLOSE)
                            .size(px(11.))
                            .text_color(theme.text_muted),
                    )
                    .on_click(toggle("close")),
            )
        });
    let mut body = div()
        .id("machine-build-card")
        .debug_selector(|| "machine-build-card".into())
        .role(Role::Status)
        .aria_label("Machine image build")
        .occlude()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(12.))
        .border_1()
        .border_color(zuse_viewport::cloud_settings::kit::hairline())
        .bg(theme.surface_raised)
        .shadow_lg()
        .child(header);
    if state != "ready" {
        let mut list = div().flex().flex_col().gap(px(3.)).pl(px(2.));
        for (i, step) in steps.iter().enumerate() {
            let mark: AnyElement = match step.mark {
                StepMark::Done => crate::icons::icon(crate::icons::CHECK)
                    .size(px(11.))
                    .text_color(theme.success)
                    .into_any_element(),
                StepMark::Current => crate::loaders::mini_mono_spinner(
                    SharedString::from(format!("machine-build-step-{i}")),
                    1.5,
                    theme.text,
                    entity,
                    cx,
                )
                .into_any_element(),
                StepMark::Failed => crate::icons::icon(crate::icons::CLOSE)
                    .size(px(11.))
                    .text_color(theme.danger)
                    .into_any_element(),
                StepMark::Upcoming => div()
                    .size(px(4.))
                    .rounded_full()
                    .bg(theme.text_faint)
                    .into_any_element(),
            };
            let tone = match step.mark {
                StepMark::Current => theme.text,
                StepMark::Failed => theme.danger,
                StepMark::Done => theme.text_muted,
                StepMark::Upcoming => theme.text_faint,
            };
            // Adding repositories names them; the server reports no count.
            let detail = (step.label == "Adding repositories").then(|| repositories.join(", "));
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(18.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .w(px(12.))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .child(mark),
                    )
                    .child(div().flex_none().text_color(tone).child(step.label))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_faint)
                            .children(detail),
                    )
                    .children(step.elapsed_ms.map(|ms| {
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(theme.text_muted)
                            .child(duration_copy(ms))
                    })),
            );
        }
        body = body.child(list);
    }
    if state == "failed" {
        let step = build.error.as_deref().and_then(failed_step);
        let error = zuse_viewport::cloud_repositories::build_error_copy(
            build.error.as_deref().unwrap_or_default(),
        );
        let log = build.log_excerpt.clone().filter(|l| !l.trim().is_empty());
        body = body
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.danger)
                    .child(SensitiveText::new(error)),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child("Your previous image keeps serving new chats."),
            );
        if let (true, Some(log)) = (log_open, &log) {
            // The tail, newest line last, so the end is always in view.
            body = body.child(
                div()
                    .id("machine-build-log")
                    .debug_selector(|| "machine-build-log".into())
                    .max_h(px(180.))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(theme.code_wash)
                    .font_family(theme.font_mono.clone())
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(log_tail(log, 40))),
            );
        }
        let message = fix_message(step, error, log.as_deref());
        let ask = zuse_viewport::cloud_settings::kit::primary_button(
            "machine-build-fix",
            "Ask agent to fix",
            true,
        )
        .debug_selector(|| "machine-build-fix".into())
        .on_click(move |_, window, cx| fix(message.clone(), window, cx));
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.))
                .when(log.is_some(), |row| {
                    row.child(
                        zuse_viewport::cloud_settings::kit::quiet_button(
                            "machine-build-log-toggle",
                            if log_open { "Hide log" } else { "Show log" },
                        )
                        .on_click(toggle("log")),
                    )
                })
                .child(ask),
        );
    }
    Some(body.into_any_element())
}

/// The floating bar while the chat's draft (the newest of `proposals`)
/// differs from the saved configuration: what changes, a quiet Discard and
/// Rebuild. Rebuild applies exactly the draft shown; the server refuses one
/// a newer draft replaced.
fn draft_bar(
    shared: &Entity<MachineSetupCards>,
    proposals: &[String],
    cx: &App,
) -> Option<AnyElement> {
    use zuse_viewport::cloud_settings::kit;
    use zuse_viewport::ui_block::{draft_summary, latest_draft};
    let directory = shared.read(cx).directory();
    let (id, card) =
        latest_draft(&directory, proposals).map(|(id, card)| (id.to_owned(), card.clone()))?;
    let view = card.view.as_ref().filter(|view| view.can_apply)?;
    let detail = match &card.error {
        Some(error) => (SharedString::from(error.clone()), true),
        None => (
            draft_summary(&view.proposal, &view.machine.recipe.setup_script).into(),
            false,
        ),
    };
    let busy = card.busy;
    let action = |apply: bool| {
        let shared = shared.clone();
        let proposal = id.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let action = if apply {
                MachineSetupAction::Apply {
                    proposal: proposal.clone(),
                }
            } else {
                MachineSetupAction::Discard {
                    proposal: proposal.clone(),
                }
            };
            shared.update(cx, |cards, cx| cards.act(&action, cx));
        }
    };
    let discard = kit::quiet_button("machine-setup-discard", "Discard")
        .debug_selector(|| "machine-setup-discard".into())
        .when(busy, |b| b.opacity(0.5))
        .when(!busy, |b| b.on_click(action(false)));
    let rebuild = kit::primary_button(
        "machine-setup-rebuild",
        if busy { "Rebuilding…" } else { "Rebuild" },
        !busy,
    )
    .debug_selector(|| "machine-setup-rebuild".into())
    .when(!busy, |b| b.on_click(action(true)));
    let actions = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .child(settings_link(
            "machine-setup-settings",
            crate::theme::Theme::of(cx).text_muted,
        ))
        .child(discard);
    Some(
        kit::changes_bar(
            "machine-setup-bar",
            "Machine changes ready",
            Some(detail),
            actions,
            rebuild,
        )
        .debug_selector(|| "machine-setup-bar".into())
        .into_any_element(),
    )
}

impl MachineSetupCards {
    /// The app's one card store. The shell binds it to the app's own state at
    /// start, so every read goes through the desktop's engine and account,
    /// never a cloud chat's computer (which sleeps once Rebuild is pressed).
    pub fn shared(state: Entity<AppState>, cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<Shared>() {
            return shared.0.clone();
        }
        let cards = cx.new(|_| Self {
            state,
            cards: HashMap::new(),
            requested: HashSet::new(),
            poll: None,
            feed: None,
            feed_live: false,
            tasks: Vec::new(),
            owner: None,
            seen: HashMap::new(),
            log_open: HashSet::new(),
            dismissed: HashSet::new(),
        });
        cx.set_global(Shared(cards.clone()));
        cards
    }

    /// Review fixtures: show `view` for its proposal without reading it.
    pub fn fixture_seed(state: Entity<AppState>, view: ProposalView, cx: &mut App) {
        Self::fixture_seed_with(state, view, &[], false, cx)
    }

    /// Review fixtures: also the phases seen and whether the log is open.
    pub fn fixture_seed_with(
        state: Entity<AppState>,
        view: ProposalView,
        seen: &[(&str, i64)],
        log_open: bool,
        cx: &mut App,
    ) {
        let cards = Self::shared(state, cx);
        cards.update(cx, |cards, cx| {
            // Seeded for the account signed in now, so reads keep them.
            cards.follow_owner(cx);
            let id = view.proposal.proposal_id.clone();
            cards.requested.insert(id.clone());
            cards.seen.insert(
                id.clone(),
                seen.iter().map(|(p, at)| ((*p).to_owned(), *at)).collect(),
            );
            if log_open {
                cards.log_open.insert(id.clone());
            }
            cards.cards.insert(
                id,
                ProposalCard {
                    view: Some(view),
                    busy: false,
                    error: None,
                },
            );
            cx.notify();
        });
    }

    /// Whether proposals can be read here at all (an app with an engine).
    pub fn available(&self, cx: &App) -> bool {
        self.state.read(cx).engine().is_some()
    }

    pub fn directory(&self) -> MachineSetupDirectory {
        MachineSetupDirectory {
            proposals: self.cards.clone(),
            unavailable: false,
        }
    }

    /// Cards belong to one account: switching drops them and any poll.
    fn follow_owner(&mut self, cx: &App) {
        let current = owner(self.state.read(cx));
        if current != self.owner {
            self.owner = current;
            self.cards.clear();
            self.requested.clear();
            self.seen.clear();
            self.poll = None;
            self.feed = None;
            self.feed_live = false;
        }
    }

    /// Read each of `ids` once; later changes arrive by hint, poll or
    /// action. A chat opened again mid-build picks its follow-up back up.
    pub fn ensure(&mut self, ids: &[String], cx: &mut Context<Self>) {
        self.follow_owner(cx);
        for id in ids {
            if self.requested.insert(id.clone()) {
                self.call(id, methods::CLOUD_MACHINE_SETUP_PROPOSAL, cx);
            }
        }
        self.schedule_poll(cx);
    }

    pub fn act(&mut self, action: &MachineSetupAction, cx: &mut Context<Self>) {
        let (id, method) = match action {
            MachineSetupAction::Apply { proposal } => {
                self.dismissed.remove(proposal);
                (proposal, methods::CLOUD_MACHINE_SETUP_APPLY)
            }
            MachineSetupAction::Discard { proposal } => {
                (proposal, methods::CLOUD_MACHINE_SETUP_DISCARD)
            }
        };
        if self.cards.get(id).is_some_and(|c| c.busy) {
            return;
        }
        self.call(id, method, cx);
    }

    /// An account feed hint: a `machine-image` change rereads every active
    /// build at once. Returns the proposals reread.
    pub fn account_event(&mut self, kind: &str, cx: &mut Context<Self>) -> Vec<String> {
        if kind != "machine-image" {
            return Vec::new();
        }
        self.reread_active(cx)
    }

    fn reread_active(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        let ids: Vec<String> = self
            .cards
            .iter()
            .filter(|(_, card)| !card.busy && active(card))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            self.call(id, methods::CLOUD_MACHINE_SETUP_PROPOSAL, cx);
        }
        ids
    }

    fn call(&mut self, id: &str, method: &'static str, cx: &mut Context<Self>) {
        self.follow_owner(cx);
        let read = method == methods::CLOUD_MACHINE_SETUP_PROPOSAL;
        let card = self.cards.entry(id.to_owned()).or_default();
        card.busy = true;
        if !read {
            card.error = None;
        }
        cx.notify();
        let state = self.state.read(cx);
        let (Some(engine), Some(owner)) = (crate::computers::local_engine(cx), owner(state)) else {
            let card = self.cards.entry(id.to_owned()).or_default();
            card.busy = false;
            if card.view.is_none() || !read {
                card.error = Some("Sign in to Zuse to review this image change.".into());
            }
            // Signed in later: a render asks again.
            self.requested.remove(id);
            return;
        };
        let params =
            json!({"proposalId":id,"expectedAccountId":owner.0,"expectedOrganizationId":owner.1});
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(method, params)
                .await
                .map_err(|e| e.to_string())
        });
        let id = id.to_owned();
        self.tasks.retain(|task| !task.is_ready());
        self.tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| this.receive(&id, read, result, cx));
        }));
    }

    fn receive(
        &mut self,
        id: &str,
        read: bool,
        result: Result<Value, String>,
        cx: &mut Context<Self>,
    ) {
        let card = self.cards.entry(id.to_owned()).or_default();
        card.busy = false;
        let value = result.map(|v| {
            if v.get("data").is_some() {
                v["data"].clone()
            } else {
                v
            }
        });
        match value.map(serde_json::from_value::<ProposalView>) {
            Ok(Ok(view)) => {
                // When this app saw each build phase start.
                if let Some(image) = view.machine.image.as_ref() {
                    let phase = match image.state.as_str() {
                        "queued" => Some("queued"),
                        "building" => image.phase.as_deref(),
                        _ => None,
                    };
                    if let Some(phase) = phase {
                        let seen = self.seen.entry(id.to_owned()).or_default();
                        if seen.last().is_none_or(|(p, _)| p != phase) {
                            seen.push((phase.to_owned(), chrono::Utc::now().timestamp_millis()));
                        }
                    }
                }
                card.view = Some(view);
                card.error = None;
            }
            Ok(Err(_)) => card.error = Some("This image change couldn't be read.".into()),
            // A reread that fails keeps the last view and keeps following:
            // the next hint or poll tries again.
            Err(_) if read && card.view.is_some() => {}
            Err(error) if read => {
                card.error = Some(if error.contains("not_found") {
                    "This proposal belongs to another account.".into()
                } else {
                    "This image change couldn't be loaded.".into()
                });
                // A later render may try again.
                self.requested.remove(id);
            }
            Err(error) => card.error = Some(error_copy(&error)),
        }
        self.schedule_poll(cx);
        cx.notify();
    }

    /// Follow active builds: the account feed rereads on each
    /// `machine-image` hint; a light poll rereads only while the feed is
    /// down; a tick repaints elapsed times.
    fn schedule_poll(&mut self, cx: &mut Context<Self>) {
        if !self.cards.values().any(active) {
            self.poll = None;
            self.feed = None;
            self.feed_live = false;
            return;
        }
        if self.feed.is_none() {
            self.watch_feed(cx);
        }
        if self.poll.is_some() {
            return;
        }
        self.poll = Some(cx.spawn(async move |this, cx| {
            let mut since_read = std::time::Duration::ZERO;
            loop {
                cx.background_executor().timer(TICK).await;
                since_read += TICK;
                let alive = this.update(cx, |this, cx| {
                    if !this.cards.values().any(active) {
                        this.poll = None;
                        return false;
                    }
                    if !this.feed_live && since_read >= BUILD_POLL {
                        since_read = std::time::Duration::ZERO;
                        this.reread_active(cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        }));
    }

    fn watch_feed(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(engine), Some(owner)) = (crate::computers::local_engine(cx), owner(state)) else {
            return;
        };
        self.feed = Some(cx.spawn(async move |this, cx| {
            let params = json!({"expectedAccountId":owner.0,"expectedOrganizationId":owner.1});
            if let Ok(mut stream) = engine
                .client()
                .subscribe_scoped(methods::CLOUD_EVENTS, params)
                .await
            {
                while let Some(value) = stream.recv().await {
                    if value["accountId"].as_str() != Some(owner.0.as_str())
                        || value["organizationId"].as_str() != owner.1.as_deref()
                    {
                        continue;
                    }
                    let (live, reread) = feed_frame(&value["data"]);
                    let alive = this.update(cx, |this, cx| {
                        if let Some(live) = live {
                            this.feed_live = live;
                        }
                        if reread {
                            this.reread_active(cx);
                        }
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            }
            // The poll takes over; the next active read subscribes again.
            let _ = this.update(cx, |this, _| {
                this.feed_live = false;
                this.feed = None;
            });
        }));
    }
}
