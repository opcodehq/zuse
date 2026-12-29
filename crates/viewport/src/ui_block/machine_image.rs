//! The `MachineImageProposal` row of a setup chat. Each proposal updates
//! the chat's one draft (setup script and repositories); the transcript shows
//! it as a compact "Draft updated" row that expands to the script diff,
//! repositories and notes. The draft is rebuilt from the floating bar above
//! the composer ([`latest_draft`]), never from a row.
//!
//! Like plugin cards, the spec only names the proposal; its content and the
//! build are read from the host's [`MachineSetupDirectory`] on every render,
//! and the bar's buttons emit [`MachineSetupAction`]s for the host to call
//! the cloud.

use super::{UiBlockView, eid, icon};
use crate::privacy::SensitiveText;
use gpui::{prelude::*, *};
use std::collections::HashMap;
use zuse_protocol::machine_setup::ProposalView;

/// What the host knows about the proposals cards show.
#[derive(Clone, Debug, Default)]
pub struct MachineSetupDirectory {
    pub proposals: HashMap<String, ProposalCard>,
    /// This host cannot read or apply proposals (e.g. a read-only view).
    pub unavailable: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ProposalCard {
    pub view: Option<ProposalView>,
    /// A request for this proposal is in flight.
    pub busy: bool,
    pub error: Option<String>,
}

impl PartialEq for MachineSetupDirectory {
    fn eq(&self, other: &Self) -> bool {
        self.unavailable == other.unavailable
            && self.proposals.len() == other.proposals.len()
            && self.proposals.iter().all(|(id, card)| {
                other.proposals.get(id).is_some_and(|o| {
                    o.busy == card.busy
                        && o.error == card.error
                        && o.view.as_ref().map(stamp) == card.view.as_ref().map(stamp)
                })
            })
    }
}

/// What a card's rendering depends on.
fn stamp(view: &ProposalView) -> (String, String, Option<String>, i64, i64, bool) {
    let image = view.machine.image.as_ref();
    (
        view.proposal.state.clone(),
        view.machine.image_state.clone(),
        image.and_then(|i| i.phase.clone()),
        image.map(|i| i.updated_at).unwrap_or_default(),
        view.machine.revision,
        view.can_apply,
    )
}

/// What a proposal card asks its host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineSetupAction {
    Apply { proposal: String },
    Discard { proposal: String },
}

/// One line of a script diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffLine {
    Same(String),
    Added(String),
    Removed(String),
}

/// Line diff of `before` → `after` (longest common subsequence). Very long
/// scripts fall back to "all removed, all added" rather than a slow table.
pub fn line_diff(before: &str, after: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    if a.len() * b.len() > 4_000_000 {
        return a
            .iter()
            .map(|l| DiffLine::Removed((*l).to_owned()))
            .chain(b.iter().map(|l| DiffLine::Added((*l).to_owned())))
            .collect();
    }
    let mut table = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] = if a[i] == b[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out.push(DiffLine::Same(a[i].to_owned()));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            out.push(DiffLine::Removed(a[i].to_owned()));
            i += 1;
        } else {
            out.push(DiffLine::Added(b[j].to_owned()));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|l| DiffLine::Removed((*l).to_owned())));
    out.extend(b[j..].iter().map(|l| DiffLine::Added((*l).to_owned())));
    out
}

/// Changed lines with up to two lines of context; gaps become `None`.
fn hunks(diff: &[DiffLine]) -> Vec<Option<&DiffLine>> {
    let near = |i: usize| {
        diff[i.saturating_sub(2)..(i + 3).min(diff.len())]
            .iter()
            .any(|l| !matches!(l, DiffLine::Same(_)))
    };
    let mut out = Vec::new();
    let mut gap = false;
    for (i, line) in diff.iter().enumerate() {
        if near(i) {
            if gap && !out.is_empty() {
                out.push(None);
            }
            gap = false;
            out.push(Some(line));
        } else {
            gap = true;
        }
    }
    out
}

/// The row's headline state. Every draft update reads the same, whether a
/// newer one replaced it or not: older rows are the chat's history.
pub fn status(view: &ProposalView) -> (&'static str, Option<&'static str>) {
    let machine = &view.machine;
    match view.proposal.state.as_str() {
        "proposed" | "superseded" => ("Draft updated", None),
        "discarded" => ("Draft discarded", None),
        _ => match machine.image_state.as_str() {
            "queued" => ("Applied", Some("Waiting to build")),
            "building" => (
                "Applied",
                Some(crate::cloud_repositories::phase_label(
                    machine
                        .image
                        .as_ref()
                        .and_then(|i| i.phase.as_deref())
                        .unwrap_or_default(),
                )),
            ),
            "ready" => ("Applied", Some("Image ready")),
            "failed" => ("Applied", Some("Build failed")),
            _ => ("Applied", None),
        },
    }
}

const MAX_DIFF_LINES: usize = 60;

/// What a draft changes, in a few words: "Script changed · +1/−0 repos".
pub fn draft_summary(
    proposal: &zuse_protocol::machine_setup::Proposal,
    saved_script: &str,
) -> String {
    let (added, removed) = proposal.repository_changes();
    let mut parts = Vec::new();
    if proposal.setup_script.trim() != saved_script.trim() {
        parts.push("Script changed".to_owned());
    }
    if !added.is_empty() || !removed.is_empty() {
        parts.push(format!("+{}/−{} repos", added.len(), removed.len()));
    }
    if parts.is_empty() {
        "No changes".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// The image build's steps, in order: the server's real phases, with the
/// owner-facing name of each. `retire-builder` and `retire-verifier` belong
/// to the step they end.
pub const BUILD_STEPS: [(&str, &str); 8] = [
    ("queued", "Queued"),
    ("allocate", "Starting build machine"),
    ("setup", "Running setup script"),
    ("repositories", "Adding repositories"),
    ("sanitize", "Cleaning up"),
    ("capture", "Saving image"),
    ("verify", "Checking image"),
    ("publish", "Publishing image"),
];

fn step_of(phase: &str) -> Option<usize> {
    let phase = match phase {
        "retire-builder" => "capture",
        "retire-verifier" => "verify",
        other => other,
    };
    BUILD_STEPS.iter().position(|(p, _)| *p == phase)
}

/// The step a failed build stopped at, from its error code. The server
/// records the failure, not the phase it failed in (that becomes `cleanup`),
/// so only codes that name their step map; others name none.
pub fn failed_step(code: &str) -> Option<&'static str> {
    let phase = match code {
        "user_image_setup_failed"
        | "user_image_setup_timeout"
        | "user_image_setup_interrupted"
        | "user_image_setup_network" => "setup",
        "user_image_runtime_files_changed"
        | "user_image_runtime_started"
        | "user_image_processes_running"
        | "user_image_sanitize_failed" => "sanitize",
        "user_image_capture_failed"
        | "user_image_upload_failed"
        | "user_image_artifact_missing" => "capture",
        "user_image_verification_failed"
        | "user_image_fresh_boot_rejected"
        | "user_image_verifier_lost" => "verify",
        code if code.starts_with("user_image_repository_") => "repositories",
        _ => return None,
    };
    step_of(phase).map(|i| BUILD_STEPS[i].1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepMark {
    Done,
    Current,
    Failed,
    Upcoming,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildStep {
    pub label: &'static str,
    pub mark: StepMark,
    /// How long it took (done) or has run (current), when known.
    pub elapsed_ms: Option<i64>,
}

/// The build's step list. `seen` is when this app saw each phase start
/// (phase, epoch ms); steps it did not see run have no time. A build with
/// no repositories to add skips that step.
pub fn build_steps(
    build: &zuse_protocol::cloud_computers::MachineImageBuild,
    repositories: usize,
    seen: &[(String, i64)],
    now: i64,
) -> Vec<BuildStep> {
    let steps: Vec<usize> = (0..BUILD_STEPS.len())
        .filter(|&i| BUILD_STEPS[i].0 != "repositories" || repositories > 0)
        .collect();
    let current = match build.state.as_str() {
        "queued" => Some(0),
        "building" => build.phase.as_deref().and_then(step_of),
        _ => None,
    };
    let failed = (build.state == "failed")
        .then(|| build.error.as_deref().and_then(failed_step))
        .flatten()
        .and_then(|label| BUILD_STEPS.iter().position(|(_, l)| *l == label));
    // When each step started, as seen here; the first real step starts
    // when the server says the build did.
    let start = |i: usize| -> Option<i64> {
        let phase = BUILD_STEPS[i].0;
        seen.iter()
            .find(|(p, _)| step_of(p) == Some(i))
            .map(|(_, at)| *at)
            .or_else(|| (phase == "allocate").then_some(build.started_at).flatten())
    };
    let end = |i: usize| -> Option<i64> {
        steps
            .iter()
            .filter(|&&j| j > i)
            .find_map(|&j| start(j))
            .or_else(|| (build.state == "ready").then_some(build.built_at).flatten())
    };
    steps
        .iter()
        .map(|&i| {
            let mark = match (build.state.as_str(), current, failed) {
                ("ready", _, _) => StepMark::Done,
                (_, Some(c), _) if i < c => StepMark::Done,
                (_, Some(c), _) if i == c => StepMark::Current,
                (_, _, Some(f)) if i < f => StepMark::Done,
                (_, _, Some(f)) if i == f => StepMark::Failed,
                _ => StepMark::Upcoming,
            };
            let elapsed_ms = match mark {
                StepMark::Done => start(i).zip(end(i)).map(|(a, b)| b - a),
                StepMark::Current | StepMark::Failed => start(i).map(|a| now - a),
                StepMark::Upcoming => None,
            }
            .filter(|ms| *ms >= 0);
            BuildStep {
                label: BUILD_STEPS[i].1,
                mark,
                elapsed_ms,
            }
        })
        .collect()
}

/// "45s", "3m 12s", "1h 4m".
pub fn duration_copy(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

/// The last `lines` lines of a build log.
pub fn log_tail(log: &str, lines: usize) -> String {
    let all: Vec<&str> = log.trim_end().lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// What "Ask agent to fix" sends: the failed step, the error in plain
/// words and the end of the log.
pub fn fix_message(step: Option<&str>, error: &str, log: Option<&str>) -> String {
    let mut out = match step {
        Some(step) => format!("The machine image build failed at \"{step}\": {error}"),
        None => format!("The machine image build failed: {error}"),
    };
    if let Some(log) = log.map(|l| log_tail(l, 40)).filter(|l| !l.is_empty()) {
        out.push_str("\n\nEnd of the build log:\n```\n");
        out.push_str(&log);
        out.push_str("\n```");
    }
    out.push_str("\n\nPlease fix the setup script, test it with test_setup_script and update the draft. I'll press Rebuild.");
    out
}

/// The `MachineImageProposal` ids a spec names, in order.
pub fn spec_proposals(spec: &str) -> Vec<String> {
    zuse_ui_block::parse(spec)
        .map(|spec| component_proposals(&spec.root))
        .unwrap_or_default()
}

fn component_proposals(root: &zuse_ui_block::Component) -> Vec<String> {
    fn collect(node: &zuse_ui_block::Component, out: &mut Vec<String>) {
        if let zuse_ui_block::Component::MachineImageProposal { proposal } = node {
            out.push(proposal.clone());
        }
        for child in node.children() {
            collect(child, out);
        }
    }
    let mut out = Vec::new();
    collect(root, &mut out);
    out
}

/// The chat's draft for the floating bar: the newest of `proposals` (the
/// ones a chat shows), while it still differs from the saved configuration.
/// An older proposal is never offered, even if its last read predates the
/// newer one: the server refuses to apply it anyway.
pub fn latest_draft<'a>(
    directory: &'a MachineSetupDirectory,
    proposals: &[String],
) -> Option<(&'a str, &'a ProposalCard)> {
    let (id, card) = proposals
        .iter()
        .filter_map(|id| directory.proposals.get_key_value(id))
        .filter(|(_, card)| card.view.is_some())
        .max_by_key(|(_, card)| card.view.as_ref().map(|v| v.proposal.created_at))?;
    // A newer proposal still loading wins once it is read.
    let loading = proposals.iter().any(|id| {
        directory
            .proposals
            .get(id)
            .is_none_or(|card| card.view.is_none() && card.error.is_none())
    });
    let view = card.view.as_ref()?;
    // While Rebuild is in flight (or it failed) the bar stays to say so.
    (!loading
        && (view.draft_pending()
            || (card.busy || card.error.is_some()) && view.proposal.state == "proposed"))
        .then_some((id.as_str(), card))
}

impl UiBlockView {
    /// Whether the spec shows a proposal card, so the host only feeds
    /// [`Self::set_machine_setup`] to blocks that need it.
    pub fn machine_setup_proposals(&self) -> Vec<String> {
        match &self.root {
            Ok(root) => component_proposals(root),
            Err(_) => Vec::new(),
        }
    }

    /// The host's proposals; re-renders only on change.
    pub fn set_machine_setup(
        &mut self,
        directory: std::rc::Rc<MachineSetupDirectory>,
        cx: &mut Context<Self>,
    ) {
        if *self.machine_setup != *directory {
            self.machine_setup = directory;
            cx.notify();
        }
    }

    /// A `MachineImageProposal(id)` row: "Draft updated" and what it
    /// changes, expanding to the notes, script diff and repositories.
    pub(super) fn machine_image_card(
        &mut self,
        id: &str,
        path: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette.clone();
        let card = self.machine_setup.proposals.get(id).cloned();
        let muted = |text: String| {
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(p.muted_foreground)
                .child(SensitiveText::new(text))
        };
        let view = card.as_ref().and_then(|c| c.view.clone());
        let open = view.is_some() && self.machine_setup_open.contains(path);
        let (title, detail, summary) = match &view {
            Some(view) => {
                let (title, detail) = status(view);
                (
                    title.to_owned(),
                    detail,
                    draft_summary(&view.proposal, &view.proposal.current_setup_script),
                )
            }
            None => (
                "Draft".to_owned(),
                None,
                if self.machine_setup.unavailable {
                    "Open this chat in the Zuse app to see the draft.".to_owned()
                } else if let Some(error) = card.as_ref().and_then(|c| c.error.clone()) {
                    error
                } else {
                    "Loading…".to_owned()
                },
            ),
        };
        let fg = p.foreground;
        let key = path.to_owned();
        let head = div()
            .id(eid(path, "machine-image-toggle"))
            .role(Role::Button)
            .aria_label(SharedString::from(format!("{title}: {summary}")))
            .aria_expanded(open)
            .h(px(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .child(icon("monitor", 13., p.muted_foreground))
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.foreground)
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(p.muted_foreground)
                    .child(SensitiveText::new(match detail {
                        Some(detail) => format!("{summary} · {detail}"),
                        None => summary,
                    })),
            )
            .when(view.is_some(), |row| {
                row.cursor_pointer()
                    .tab_index(0)
                    .hover(move |s| s.text_color(fg))
                    .child(settings_link(eid(path, "machine-image-settings"), &p))
                    .child(icon(
                        if open {
                            "alt-arrow-up"
                        } else {
                            "alt-arrow-down"
                        },
                        12.,
                        p.muted_foreground,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.machine_setup_open.remove(&key) {
                            this.machine_setup_open.insert(key.clone());
                        }
                        cx.notify();
                    }))
            });
        let mut frame = div()
            .id(eid(path, "machine-image"))
            .role(Role::Group)
            .aria_label(SharedString::from("Machine image draft"))
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .child(head);
        let Some(view) = view else {
            return frame.into_any_element();
        };
        let proposal = &view.proposal;
        // After Rebuild the build card above the composer follows the
        // build; an open row keeps what it did.
        let build = (proposal.state == "applied").then(|| self.build_section(&view));
        if !open {
            return frame.into_any_element();
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .min_w_0()
            .px(px(10.))
            .pb(px(10.));
        if !proposal.notes.trim().is_empty() {
            body = body.child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(18.))
                    .text_color(p.foreground)
                    .child(SensitiveText::new(proposal.notes.clone())),
            );
        }
        // Setup script: changed lines with context; "Show full script"
        // lists every line.
        let diff = line_diff(&proposal.current_setup_script, &proposal.setup_script);
        let full = self.machine_setup_full.contains(path);
        let shown: Vec<Option<&DiffLine>> = if full {
            diff.iter().map(Some).collect()
        } else {
            hunks(&diff)
        };
        let limit = if full { usize::MAX } else { MAX_DIFF_LINES };
        let mut script = div()
            .flex()
            .flex_col()
            .min_w_0()
            .p(px(8.))
            .rounded(px(8.))
            .bg(p.muted.opacity(0.4))
            .font_family(p.font_mono.clone())
            .text_size(px(11.5))
            .line_height(px(16.));
        if shown.is_empty() {
            script = script.child(muted("Setup script unchanged".into()));
        }
        for line in shown.iter().take(limit) {
            let (mark, text, color, bg) = match line {
                None => ("", "⋯".to_owned(), p.muted_foreground, None),
                Some(DiffLine::Same(t)) => (" ", t.clone(), p.muted_foreground, None),
                Some(DiffLine::Added(t)) => {
                    ("+", t.clone(), p.foreground, Some(p.alert_success_bg))
                }
                Some(DiffLine::Removed(t)) => {
                    ("−", t.clone(), p.muted_foreground, Some(p.alert_error_bg))
                }
            };
            script = script.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .px(px(4.))
                    .rounded(px(3.))
                    .when_some(bg, |d, bg| d.bg(bg))
                    .text_color(color)
                    .child(div().w(px(8.)).flex_none().child(mark))
                    // Long commands wrap rather than hide their end.
                    .child(div().flex_1().min_w_0().child(SensitiveText::new(text))),
            );
        }
        let hidden = shown.len().saturating_sub(limit);
        let toggle = (full || hidden > 0 || shown.len() < diff.len()).then(|| {
            let key = path.to_owned();
            div()
                .id(eid(path, "full-script"))
                .role(Role::Button)
                .tab_index(0)
                .text_size(px(12.))
                .text_color(p.muted_foreground)
                .cursor_pointer()
                .hover(move |s| s.text_color(fg))
                .child(if full {
                    "Show changes only".to_owned()
                } else if hidden > 0 {
                    format!("Show full script · {hidden} more changed lines")
                } else {
                    "Show full script".to_owned()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.machine_setup_full.remove(&key) {
                        this.machine_setup_full.insert(key.clone());
                    }
                    cx.notify();
                }))
        });
        body = body
            .child(label(&p, "Setup script"))
            .child(script)
            .children(toggle);
        // Repositories.
        let (added, removed) = proposal.repository_changes();
        let mut repos = div().flex().flex_col().gap(px(4.));
        if added.is_empty() && removed.is_empty() {
            repos = repos.child(muted(format!(
                "Unchanged · {}",
                plural(proposal.repositories.len(), "repository", "repositories")
            )));
        }
        for (mark, name, color) in added
            .iter()
            .map(|r| ("+", *r, p.success))
            .chain(removed.iter().map(|r| ("−", *r, p.destructive)))
        {
            repos = repos.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .child(div().w(px(10.)).text_color(color).child(mark))
                    .child(
                        div()
                            .text_color(p.foreground)
                            .child(name.trim_start_matches("github.com/").to_owned()),
                    ),
            );
        }
        body = body
            .child(label(&p, "Repositories"))
            .child(repos)
            .children(build);
        frame = frame.child(body);
        frame.into_any_element()
    }

    fn build_section(&self, view: &ProposalView) -> Div {
        let p = &self.palette;
        let machine = &view.machine;
        let mut out = div().flex().flex_col().gap(px(6.));
        let image = machine.image.as_ref();
        if machine.image_state == "building" {
            let fraction = crate::cloud_repositories::phase_fraction(
                image.and_then(|i| i.phase.as_deref()).unwrap_or_default(),
            );
            out = out.child(crate::cloud_settings::kit::meter(fraction, 6.));
        }
        let line = match machine.image_state.as_str() {
            "queued" | "building" => {
                "Computers keep using your previous image until this build is verified."
            }
            "ready" => "New computers start from this image.",
            "failed" => "Computers keep using your last working image.",
            _ => "",
        };
        if !line.is_empty() {
            out = out.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted_foreground)
                    .child(line),
            );
        }
        if let Some(image) = image.filter(|i| i.state == "ready" || i.state == "failed") {
            for repo in &image.repositories {
                let (glyph, color, note) = if repo.state == "baked" {
                    ("check-circle", p.success, String::new())
                } else {
                    (
                        "info-circle",
                        p.warning,
                        repo.reason.clone().unwrap_or_default(),
                    )
                };
                out = out.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .child(icon(glyph, 12., color))
                        .child(
                            div().text_color(p.foreground).child(
                                repo.repository_identity
                                    .trim_start_matches("github.com/")
                                    .to_owned(),
                            ),
                        )
                        .when(!note.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_color(p.muted_foreground)
                                    .child(SensitiveText::new(note)),
                            )
                        }),
                );
            }
            if let Some(log) = image.log_excerpt.clone().filter(|l| !l.is_empty()) {
                out = out.child(
                    div()
                        .max_h(px(160.))
                        .overflow_hidden()
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(p.muted.opacity(0.4))
                        .font_family(p.font_mono.clone())
                        .text_size(px(11.))
                        .text_color(p.muted_foreground)
                        .child(SensitiveText::new(log)),
                );
            }
        }
        out
    }
}

/// The quiet "Open in Settings" glyph of a draft row: the Machine page,
/// where the image and its builds live.
fn settings_link(id: ElementId, p: &super::UiBlockPalette) -> Stateful<Div> {
    use crate::tooltip::TooltipExt as _;
    let fg = p.foreground;
    let muted = p.muted_foreground;
    div()
        .id(id)
        .role(Role::Link)
        .aria_label(SharedString::from("Open in Settings"))
        .tab_index(0)
        .size(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .text_color(muted)
        .hover(move |s| s.text_color(fg))
        .tip_above("Open in Settings")
        .child(
            svg()
                .path("icons/settings-minimalistic.svg")
                .size(px(12.))
                .text_color(muted),
        )
        .on_click(|_, window, cx| {
            cx.stop_propagation();
            window.dispatch_action(Box::new(super::OpenMachineSettings), cx);
        })
}

fn label(p: &super::UiBlockPalette, text: &str) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.muted_foreground)
        .child(text.to_owned())
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
