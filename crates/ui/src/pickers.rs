//! Composer pickers (feature-inventory §1.7): RepoPicker (recents + search +
//! in-app folder browser + clone/create), BranchPicker (search + isolated-
//! worktree toggle), HarnessModelPicker (harness rail + model list, harness
//! locked once the chat exists), TraitsPicker (reasoning ladder + advertised
//! model options; trigger shows the non-default summary "High · 1M · Fast").
//!
//! Picks accumulate into a [`DraftConfig`]; [`run_selection`] resolves the
//! draft, the selected chat, saved defaults and the catalog into the
//! [`ResolvedRunConfig`] the composer sends.
//!
//! Pure logic (repo ordering, folder-browser navigation, traits summary) lives
//! in free functions with unit tests; RPC results land in [`Loadable`] slots
//! rendered as skeletons / inline errors with Retry.

use crate::localization::message as tr;
use zuse_i18n::messages as msg;
mod accounts;
mod automation;
pub use automation::AutomationModelPicked;
mod cloud;
#[cfg(all(test, feature = "release-gate"))]
pub(crate) use cloud::GateCloud;
pub(crate) use cloud::{CloudCanvasChoices, CloudInternRequestError};
mod cloud_models;
mod compact;
mod computers;
mod preview_slider;
pub(crate) use computers::{ComputerChoice, ComputerPicked, ComputerProject};
mod creation_sources;
mod import_chat;
mod linked_run;
mod model_detail;
mod model_menu;
mod own_copy;
pub(crate) use own_copy::NewChatOnAccount;
mod run_selection;
use run_selection::ModelName;
pub use run_selection::ResolvedRunConfig;
mod settings_models;
mod workspace;
pub(crate) use creation_sources::CreationIssueTitle;

use crate::roll_text::{roll_text, rolling};
use std::collections::{HashMap, HashSet};

/// What a model is called on every surface: its catalog row's label when
/// readable, else the label any catalog showed for it, else a humanised id
/// (see [`zuse_protocol::model_names`]). Never the raw id, and never blank
/// while a catalog refreshes.
pub(crate) fn model_name(id: &str) -> String {
    zuse_protocol::model_names::name(id, None)
}
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};

use zuse_engine::registry::{HarnessDescriptor, TitleSettings};
use zuse_protocol::cloud_catalog::resolve_model;
use zuse_protocol::model_offer::Placement;
use zuse_protocol::{
    ChatConfig, FolderListing, HarnessId, Model, ReasoningLevel, RepoRef, SandboxLevel, Space,
};
use zuse_rpc::methods;
use zuse_viewport::privacy::SensitiveText;

/// Display cap for the ref list (paging 100 at a time with a status
/// footer is the alternative; a flat cap + "Showing X of Y refs" reads the same without
/// pagination plumbing).
const MAX_REF_ROWS: usize = 300;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::motion;
use crate::popover::{self, Loadable, MenuKey};
use crate::settings::composer::{ComposerDefaults, NewChatDestination};
use crate::state::{AppState, EngineHandle};
use crate::theme::Theme;
use crate::tooltip::TooltipExt as _;

/// Dev/testing knob: `ZUSE_SLOW_CATALOG_MS=<ms>` delays every harness and
/// model catalog result app-side — the chip/tab/list loading states are
/// sub-second against a warm local daemon and unstageable otherwise
/// (headless-rig captures; same family as `ZUSE_OPEN_PICKER`).
fn slow_catalog_delay() -> Option<std::time::Duration> {
    std::env::var("ZUSE_SLOW_CATALOG_MS")
        .ok()
        .and_then(|ms| ms.parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
}

// ---------------------------------------------------------------------------
// Catalog invalidation (Settings → Providers toggles)
// ---------------------------------------------------------------------------

/// Marker global: [`bump_harness_catalog`] pokes it whenever a Settings →
/// Agents toggle changes some device's enabled set, and every [`Pickers`]
/// observes it to force-refresh its cached harness catalog — without this the
/// composer served the boot-time list until restart (user report).
#[derive(Default)]
pub struct HarnessCatalogChanged;

impl gpui::Global for HarnessCatalogChanged {}

/// Notify all composers that some device's harness catalog changed. The
/// global carries no data — `default_global` pushes the observer effect, and
/// the observers re-fetch from the engine (the source of truth).
pub fn bump_harness_catalog(cx: &mut App) {
    cx.default_global::<HarnessCatalogChanged>();
}

/// Marker global: [`agent_accounts_changed`] pokes it whenever an agent
/// account changes (a sign-in lands, an account is added, switched to,
/// removed, or device logins are imported). Pages that show sign-in state
/// observe it and re-read it from the engine.
#[derive(Default)]
pub struct AgentAccountsChanged;

impl gpui::Global for AgentAccountsChanged {}

/// An agent account changed: every page and composer picker that shows
/// harness sign-in state re-reads the harness list and statuses.
pub fn agent_accounts_changed(cx: &mut App) {
    cx.default_global::<AgentAccountsChanged>();
    bump_harness_catalog(cx);
}

// ---------------------------------------------------------------------------
// Draft config (what the pickers accumulate)
// ---------------------------------------------------------------------------

/// Everything a new chat is configured with before the first send. The folder
/// and device come from the selected SPACE — the draft only carries the git
/// extras (ref + checkout kind) and the run config.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DraftConfig {
    pub harness: Option<HarnessId>,
    pub model: Option<String>,
    pub reasoning: Option<ReasoningLevel>,
    /// On return from Cloud, carry model picks only once the local lists confirm them.
    revalidate_local_model: bool,
    pub sandbox: Option<SandboxLevel>,
    /// Plan mode for the new chat, separate from its access level.
    pub plan: bool,
    /// The picked ref (base branch in NewWorktree mode; a worktree's branch
    /// when reusing one). `None` = the repo's current branch.
    pub branch: Option<String>,
    /// Where the new session runs.
    pub checkout: CheckoutKind,
}

/// The picks a saved draft keeps, so it comes back as it was left.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct DraftSettings {
    harness: Option<HarnessId>,
    model: Option<String>,
    reasoning: Option<ReasoningLevel>,
    sandbox: Option<SandboxLevel>,
    plan: bool,
    account: Option<(HarnessId, String)>,
    /// The project the branch and checkout below are picks in.
    project: Option<String>,
    branch: Option<String>,
    new_worktree: bool,
    /// A cloud chat's picks its next message carries. (0.29.4 kept the whole
    /// settings as `cloud`, which can't say what was picked.)
    cloud_pick: Option<crate::cloud_settings::UnsavedPick>,
}

/// Where a new session runs (`local | worktree`). "Current
/// worktree" is NOT a third mode — it's `Local` when the picked ref is already
/// materialized as a worktree (the session reuses that checkout's path).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CheckoutKind {
    /// The space's own folder — or the picked ref's existing worktree.
    #[default]
    Local,
    /// A fresh isolated worktree created off the picked base ref on send.
    NewWorktree,
}

/// The resolved on-send checkout action (composer consumes this — see
/// [`Pickers::checkout_plan`]).
#[derive(Debug, Clone, PartialEq)]
pub enum CheckoutPlan {
    /// Run in the space folder as-is. `branch` is the checkout's branch (the
    /// picked or current ref), carried onto `createChat` so the session names
    /// it from the first frame; `None` = refs never loaded.
    CurrentCheckout { branch: Option<String> },
    /// Reuse the picked ref's existing worktree (a cwd override; no git).
    ReuseWorktree { path: String, branch: String },
    /// `CreateWorktree` off `base` on send (zuse mints a `zuse/<name>`
    /// branch). `base: None` asks the engine to resolve the remote default.
    NewWorktree { base: Option<String> },
}

// ---------------------------------------------------------------------------
// Pure: default resolution (no "Default" placeholders — a concrete pick always)
// ---------------------------------------------------------------------------

/// A model's default reasoning: X-High when the ladder offers it (zuse
/// `DEFAULT_REASONING = "xhigh"`), else High, else the ladder's first entry.
/// `None` only for ladder-less models (e.g. Haiku's thinking toggle instead).
pub fn default_reasoning(ladder: &[ReasoningLevel]) -> Option<ReasoningLevel> {
    // The recommended default is High (user-corrected — not X-High globally);
    // fall to Medium then the ladder's first entry for shorter ladders. The
    // cloud server fills the same default when it compares choices.
    zuse_protocol::default_reasoning(ladder)
}

/// Clamp a picked/remembered level to what the model actually offers: keep it
/// when the ladder lists it, else fall to the model's default (never a stale
/// or foreign level — zuse use-run-config.ts's derived-model discipline).
pub fn clamp_reasoning(
    level: Option<ReasoningLevel>,
    ladder: &[ReasoningLevel],
) -> Option<ReasoningLevel> {
    match level {
        Some(level) if ladder.contains(&level) => Some(level),
        _ => default_reasoning(ladder),
    }
}

// ---------------------------------------------------------------------------
// Pure: labels + traits summary
// ---------------------------------------------------------------------------

pub fn reasoning_label(level: ReasoningLevel) -> &'static str {
    match level {
        ReasoningLevel::Minimal => "Minimal",
        ReasoningLevel::Low => "Low",
        ReasoningLevel::Medium => "Medium",
        ReasoningLevel::High => "High",
        ReasoningLevel::XHigh => "X-High",
        ReasoningLevel::Max => "Max",
        ReasoningLevel::Ultra => "Ultra",
        ReasoningLevel::Persistent => "Persistent (24h)",
        ReasoningLevel::Ultracode => "Ultracode",
        ReasoningLevel::Ultrathink => "Ultrathink",
    }
}

/// Keep only the picks `model` still offers. Remembered picks outlive the
/// model they were made on, and harnesses apply some options blindly (Claude
/// appends `[1m]` to any model id when `contextWindow` is "1m").
pub fn offered_options(
    model: &Model,
    mut selections: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    selections.retain(|id, choice| {
        (id == accounts::OPTION && choice.as_str().is_some_and(|id| !id.is_empty()))
            || model.options.iter().any(|option| {
                option.id == *id
                    && choice
                        .as_str()
                        .is_some_and(|choice| option.choices.iter().any(|c| c.id == choice))
            })
    });
    selections
}

/// Keep only the picks a cloud computer accepts: option ids and choices the
/// cloud catalog offers for `model`, and the connected Cloud account the chat
/// runs on. This computer's saved account and Claude connection never apply
/// there, and the server refuses anything outside the catalog. With no
/// catalog model to check against, only the local-only picks are dropped.
fn cloud_options(
    model: Option<&Model>,
    mut selections: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let cloud = zuse_protocol::cloud_account(&selections).is_some();
    selections.retain(|id, choice| match model {
        _ if id == accounts::OPTION => cloud,
        Some(model) => model.options.iter().any(|option| {
            option.id == *id
                && choice
                    .as_str()
                    .is_some_and(|choice| option.choices.iter().any(|c| c.id == choice))
        }),
        None => id != zuse_providers::claude::CONNECTION_OPTION,
    });
    selections
}

// ---------------------------------------------------------------------------
// Pure: folder-browser navigation (used by the shell's add-space flow)
// ---------------------------------------------------------------------------

/// Windows browser paths are parsed by shape even on a POSIX client: the
/// device being browsed can be remote. A UNC root includes BOTH server and
/// share; extended paths keep their prefix and use only backslash separators.
struct WindowsBrowserPath<'a> {
    root: &'a str,
    rest: &'a str,
    extended: bool,
}

impl WindowsBrowserPath<'_> {
    fn is_separator(&self, ch: char) -> bool {
        ch == '\\' || (!self.extended && ch == '/')
    }

    fn root_path(&self) -> String {
        let root = if self.extended {
            self.root.to_owned()
        } else {
            self.root.replace('/', "\\")
        };
        format!("{root}\\")
    }

    fn normalized_rest(&self) -> String {
        let rest = self.rest.trim_matches(|ch| self.is_separator(ch));
        if self.extended {
            rest.to_owned()
        } else {
            rest.replace('/', "\\")
        }
    }
}

fn windows_browser_path(path: &str) -> Option<WindowsBrowserPath<'_>> {
    let extended = path.starts_with(r"\\?\");
    let start = if extended { 4 } else { 0 };
    let tail = &path[start..];
    let bytes = tail.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes
            .get(2)
            .is_none_or(|b| *b == b'\\' || (!extended && *b == b'/'))
    {
        return Some(WindowsBrowserPath {
            root: &path[..start + 2],
            rest: &path[start + 2..],
            extended,
        });
    }
    let unc_start = if extended {
        tail.get(..4)
            .filter(|prefix| prefix.eq_ignore_ascii_case("UNC\\"))?;
        8
    } else if path.starts_with(r"\\") && !path.starts_with(r"\\.\") {
        2
    } else {
        return None;
    };
    let is_separator = |ch| ch == '\\' || (!extended && ch == '/');
    let server_end = unc_start + path[unc_start..].find(is_separator)?;
    if server_end == unc_start {
        return None;
    }
    let share_start = server_end + 1;
    let share_end = path[share_start..]
        .find(is_separator)
        .map_or(path.len(), |at| share_start + at);
    if share_end == share_start {
        return None;
    }
    Some(WindowsBrowserPath {
        root: &path[..share_end],
        rest: &path[share_end..],
        extended,
    })
}

fn is_windows_path(path: &str) -> bool {
    windows_browser_path(path).is_some()
}

/// Lexical identity for browser rows, crumbs and existing spaces. Preserve
/// POSIX spelling and directory casing (Windows directories can be case
/// sensitive). Prefix aliases are equivalent only for ordinary Windows names.
pub fn folder_path_key(path: &str) -> String {
    let Some(windows) = windows_browser_path(path) else {
        return path.to_owned();
    };
    let rest = windows.normalized_rest();
    let ordinary_name = |name: &str| {
        let stem = name.split('.').next().unwrap_or_default();
        let reserved = matches!(
            stem.to_ascii_uppercase().as_str(),
            "CON" | "PRN" | "AUX" | "NUL"
        ) || stem.get(..3).is_some_and(|prefix| {
            (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
                && matches!(
                    &stem[3..],
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        });
        !name.ends_with(['.', ' '])
            && !name.contains(['/', ':', '*', '?', '"', '<', '>', '|'])
            && !name.chars().any(char::is_control)
            && !reserved
    };
    let unc_root = windows.extended
        && windows
            .root
            .get(4..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("UNC\\"));
    let ordinary_names = rest.split('\\').all(ordinary_name)
        && (!unc_root || windows.root[8..].split('\\').all(ordinary_name));
    let root = if windows.extended && ordinary_names {
        let tail = &windows.root[4..];
        if tail
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("UNC\\"))
        {
            format!(r"\\{}", &tail[4..])
        } else {
            tail.to_owned()
        }
    } else if windows.extended {
        windows.root.to_owned()
    } else {
        windows.root.replace('/', "\\")
    };
    // Drive letters never distinguish case (`c:` is `C:`). Folder names keep
    // theirs: a directory can be made case-sensitive (`fsutil
    // setCaseSensitiveInfo`), so `Repo` and `repo` may be different folders.
    let root = uppercase_drive_letter(root);
    if rest.is_empty() {
        format!("{root}\\")
    } else {
        format!("{root}\\{rest}")
    }
}

/// `c:` → `C:`, also behind an extended `\\?\` prefix; other roots unchanged.
fn uppercase_drive_letter(mut root: String) -> String {
    let drive = root.strip_prefix(r"\\?\").unwrap_or(&root);
    let bytes = drive.as_bytes();
    if bytes.len() == 2 && bytes[1] == b':' && bytes[0].is_ascii_lowercase() {
        let at = root.len() - 2;
        root[at..at + 1].make_ascii_uppercase();
    }
    root
}

pub fn same_folder_path(left: &str, right: &str) -> bool {
    folder_path_key(left) == folder_path_key(right)
}

/// Parent of an absolute path; `None` at the filesystem root.
pub fn parent_path(path: &str) -> Option<String> {
    if let Some(windows) = windows_browser_path(path) {
        let rest = windows.normalized_rest();
        if rest.is_empty() {
            return None;
        }
        let parent = rest.rfind('\\').map_or("", |at| &rest[..at]);
        return Some(format!("{}{parent}", windows.root_path()));
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None; // was "/" (or empty)
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/".to_string()),
        Some(at) => Some(trimmed[..at].to_string()),
        None => None,
    }
}

/// Join a listing path and an entry name.
pub fn child_path(base: &str, name: &str) -> String {
    if base.ends_with(['/', '\\']) {
        format!("{base}{name}")
    } else if windows_browser_path(base).is_some() {
        format!("{base}\\{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// Byte length of `name`'s prefix matching `query`, compared char-for-char
/// case-insensitively; `None` when `query` isn't a prefix of `name`. The
/// length indexes into `name` (not `query`) so the completion suffix keeps
/// the folder's real casing: `("Documents", "doc") → Some(3)` → `"uments"`.
pub fn completion_prefix_len(name: &str, query: &str) -> Option<usize> {
    let mut len = 0;
    let mut name_chars = name.chars();
    for qc in query.chars() {
        let nc = name_chars.next()?;
        if !nc.to_lowercase().eq(qc.to_lowercase()) {
            return None;
        }
        len += nc.len_utf8();
    }
    Some(len)
}

/// Resolve a typed path segment against folder `names` (slash-descend):
/// exact match first — case-SENSITIVE before case-insensitive, so `GitHub/`
/// picks a `GitHub` sibling over `github` — then a unique case-insensitive
/// prefix. Ambiguity resolves to `None`: the slash stays in the query.
pub fn segment_target(names: &[&str], query: &str) -> Option<usize> {
    if let Some(ix) = names.iter().position(|n| *n == query) {
        return Some(ix);
    }
    if let Some(ix) = names
        .iter()
        .position(|n| completion_prefix_len(n, query) == Some(n.len()))
    {
        return Some(ix);
    }
    let mut hits = names
        .iter()
        .enumerate()
        .filter(|(_, n)| completion_prefix_len(n, query).is_some());
    let (ix, _) = hits.next()?;
    hits.next().is_none().then_some(ix)
}

/// Whether a palette query is path-shaped (absolute, home-relative or
/// drive-rooted) rather than a folder name to filter by.
pub fn is_typed_path(query: &str) -> bool {
    query.starts_with(['/', '~']) || is_windows_path(query)
}

/// Interpret a palette query as a typed path jump: absolute (`/disk2/projects`),
/// drive-rooted (`D:\projects`) or home-relative (`~`, `~/github`). Returns the
/// absolute path to browse, trailing separator trimmed. `home` is the device's
/// resolved home — `None` until the first listing lands, when `~` can't expand
/// yet. A query like `~foo` is a folder name, not a path.
pub fn typed_path_target(query: &str, home: Option<&str>) -> Option<String> {
    let query = query.trim();
    if let Some(windows) = windows_browser_path(query) {
        let rest = windows.normalized_rest();
        return Some(if rest.is_empty() {
            windows.root_path()
        } else {
            format!("{}{rest}", windows.root_path())
        });
    }
    if let Some(rest) = query.strip_prefix('~') {
        if is_windows_path(home?) {
            let home = typed_path_target(home?, None)?;
            if rest.is_empty() {
                return Some(home);
            }
            let rest = rest
                .strip_prefix(['/', '\\'])?
                .trim_end_matches(['/', '\\']);
            return Some(if rest.is_empty() {
                home
            } else {
                child_path(&home, &rest.replace('/', "\\"))
            });
        }
        let home = home?.trim_end_matches('/');
        if rest.is_empty() {
            return Some(home.to_string());
        }
        let rest = rest.strip_prefix('/')?.trim_end_matches('/');
        return Some(if rest.is_empty() {
            home.to_string()
        } else {
            format!("{home}/{rest}")
        });
    }
    if query.starts_with('/') {
        let trimmed = query.trim_end_matches('/');
        return Some(if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        });
    }
    None
}

/// Breadcrumb segments for a path: `(label, full path)`, root first.
pub fn breadcrumbs(path: &str) -> Vec<(String, String)> {
    if let Some(windows) = windows_browser_path(path) {
        let root = windows.root_path();
        let mut out = vec![(root.clone(), root.clone())];
        let mut acc = root;
        for segment in windows
            .rest
            .split(|ch| windows.is_separator(ch))
            .filter(|s| !s.is_empty())
        {
            acc = child_path(&acc, segment);
            out.push((segment.to_owned(), acc.clone()));
        }
        return out;
    }
    let root = "/".to_string();
    let mut out = vec![(root.clone(), root)];
    let mut acc = String::new();
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        acc.push('/');
        acc.push_str(segment);
        out.push((segment.to_string(), acc.clone()));
    }
    out
}

/// Directory rows of a listing (files never render in the browser).
pub fn browser_rows(listing: &FolderListing) -> Vec<&zuse_protocol::FolderEntry> {
    listing.entries.iter().filter(|e| e.is_dir).collect()
}

// ---------------------------------------------------------------------------
// Entity
// ---------------------------------------------------------------------------

/// Sentinel for "no keyboard-highlighted row" (`active`): matches no index,
/// and `usize::MAX as isize == -1` — `menu_step` treats it like `None`, so
/// the first Down lands on row 0.
const NO_ACTIVE_ROW: usize = usize::MAX;

/// One project-picker row: every space of a project
/// ([`zuse_protocol::view::project_key`]), named for its representative.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProjectRow {
    key: String,
    name: String,
}

/// A project row for a project only another computer holds is keyed by
/// this prefix and the project's repository identity.
const ELSEWHERE_PROJECT: &str = "elsewhere:";

fn elsewhere_project_key(project: &str) -> String {
    format!("{ELSEWHERE_PROJECT}{project}")
}

/// One device-picker row: a device, and the picked project's checkout on it.
#[derive(Clone, Debug, PartialEq)]
struct DeviceRow {
    device_id: String,
    name: String,
    /// The project's space on this device; `None` when no project is picked.
    space: Option<Space>,
    /// A separate engine connection, selected by the owning shell.
    computer: Option<String>,
}

/// Which pane the harness/model picker's icon rail is showing (a harness
/// or favorites). `Harness` means
/// "the effective harness's list" — the rail has no browse-without-commit
/// state; clicking a brand icon picks that harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ModelRail {
    All,
    Favorites,
    #[default]
    Harness,
}

/// Cache key for the flattened model-row list: any input that changes the
/// list's CONTENT (not its highlight/selection, which render per-row).
#[derive(Clone, PartialEq, Eq)]
struct ModelRowsKey {
    cloud: bool,
    query: String,
    rail: ModelRail,
    scope: Option<HarnessId>,
    account: Option<String>,
    maker: Option<ModelMaker>,
    effective: Option<HarnessId>,
    locked: bool,
    catalog_rev: u64,
    selected: Option<String>,
}

/// One row of the model list: the model plus the harness it belongs to —
/// search results and the favorites view mix harnesses, and every row's
/// subline names its harness.
#[derive(Debug, Clone)]
struct ModelRowData {
    account_id: Option<String>,
    harness: HarnessId,
    harness_name: SharedString,
    model: Model,
    selected_only: bool,
    /// Another listed row of the same harness shares this label, so the
    /// row shows its description to tell them apart.
    ambiguous: bool,
}

impl ModelRowData {
    fn same_choice(&self, other: &Self) -> bool {
        self.harness == other.harness
            && self.model.id == other.model.id
            && self.account_id == other.account_id
    }
}

/// Flag rows whose label another listed row of the same harness shares.
fn mark_ambiguous(rows: &mut [ModelRowData]) {
    let mut labels: HashMap<(HarnessId, String), usize> = HashMap::new();
    for row in rows.iter() {
        *labels
            .entry((row.harness, row.model.label.clone()))
            .or_default() += 1;
    }
    for row in rows.iter_mut() {
        row.ambiguous = labels[&(row.harness, row.model.label.clone())] > 1;
    }
}

/// Which picker popover is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PickerKind {
    Branch,
    /// The checkout-kind dropdown in the new-session context tray (Current
    /// checkout/worktree | New worktree).
    Checkout,
    /// The combined agent/model/traits popover: harness tabs across the top,
    /// the tab's model list beneath the search, and the pinned traits tray
    /// (reasoning ladder + model options) at the bottom — one trigger, one
    /// card (the separate Traits popover folded in here).
    HarnessModel,
    /// New-session canvas only: which project the session mints into. A pick
    /// re-keys everything project-derived (refs, harness/model catalogs) via
    /// the state observer.
    Space,
    /// New-session canvas only: the device project-less sessions run on (a
    /// project pick implies its own host and overrides this).
    Device,
}

#[derive(Default)]
pub(crate) struct ReturnComposerFocus {
    pub pointer: Option<gpui::Point<gpui::Pixels>>,
}

impl gpui::EventEmitter<ReturnComposerFocus> for Pickers {}

/// A model picked while bound to thread naming (see [`Pickers::new_for_titles`]);
/// the owner persists it with `SetTitleSettings`.
pub struct TitleModelPicked(pub TitleSettings);

impl gpui::EventEmitter<TitleModelPicked> for Pickers {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ModelSetting {
    Reasoning,
    Option(String),
}

/// Where a model setting row lives: the tray under the model list (the
/// selected model's settings) or the hover card of a model configured in
/// place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingScope {
    Tray,
    Card,
}

/// Models served through the Zuse cloud and charged to the account's shared
/// credits, as opposed to a subscription or the user's own key.
pub(crate) fn is_billed_by_zuse(model: &str) -> bool {
    zuse_protocol::cloud_launch::is_credit_model(model)
}

/// Narrow `models` to the ones a chat at `placement` may offer: every row
/// on a cloud computer, and on this computer no credit model except the
/// Unlimited ones the account's add-on covers. The one rule both pickers
/// apply ([`zuse_protocol::model_offer::offered`]); the server enforces it.
pub(crate) fn offered_rows(placement: Placement, models: &mut Vec<Model>) {
    models.retain(|model| {
        zuse_protocol::model_offer::offered(placement, &model.id, model.unlimited, false)
    });
}

/// The badge and tooltip a model row wears for how it is paid: "Unlimited"
/// when the account's plan covers a credit model (the server marks it), else
/// "Credits" for every other credit model, else nothing.
pub(crate) fn payment_badge(model: &Model) -> Option<(&'static str, &'static str)> {
    if !is_billed_by_zuse(&model.id) {
        None
    } else if model.unlimited {
        Some(("Unlimited", "Included in your plan. Uses no credits."))
    } else {
        Some(("Credits", "Uses your Zuse credits."))
    }
}

pub(crate) use zuse_protocol::model_maker::ModelMaker;

/// How the picker lists a row. Models the Zuse agent or Claude Code runs are
/// listed by who makes them; every other agent keeps its own group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ModelGroup {
    Maker(ModelMaker),
    Agent(HarnessId),
}

impl ModelGroup {
    pub(crate) fn of(harness: HarnessId, model: &Model) -> Self {
        match harness {
            HarnessId::ClaudeCode => Self::Maker(ModelMaker::Claude),
            HarnessId::Zuse => Self::Maker(ModelMaker::of(&model.id, &model.label)),
            other => Self::Agent(other),
        }
    }

    pub(crate) fn name(self, harness_name: &SharedString) -> SharedString {
        match self {
            Self::Maker(maker) => maker.name().into(),
            Self::Agent(_) => harness_name.clone(),
        }
    }

    pub(crate) fn icon(self) -> (&'static str, Option<gpui::Hsla>) {
        match self {
            Self::Maker(maker) => maker_brand_icon(maker),
            Self::Agent(harness) => harness_brand_icon(harness),
        }
    }
}

/// The mark a chat wears: the Zuse agent's chats show their model's maker,
/// every other agent its own mark.
pub(crate) fn agent_brand_icon(
    harness: HarnessId,
    model: Option<&str>,
) -> (&'static str, Option<gpui::Hsla>) {
    match model.filter(|_| harness == HarnessId::Zuse) {
        Some(model) => maker_brand_icon(ModelMaker::of(model, &model_name(model))),
        None => harness_brand_icon(harness),
    }
}

/// A model maker's mark, tinted like its own brand where it has a colour.
pub(crate) fn maker_brand_icon(maker: ModelMaker) -> (&'static str, Option<gpui::Hsla>) {
    match maker {
        ModelMaker::Claude => (
            crate::icons::CLAUDE_MARK,
            Some(crate::icons::claude_brand()),
        ),
        // OpenAI's models wear the Codex app's own gradient mark.
        ModelMaker::OpenAi => (crate::icons::CODEX_MARK, None),
        ModelMaker::Grok => (crate::icons::GROK_MARK, None),
        ModelMaker::Gemini => (crate::icons::GEMINI_MARK, Some(gpui::rgb(0x4285f4).into())),
        ModelMaker::DeepSeek => (
            crate::icons::DEEPSEEK_MARK,
            Some(gpui::rgb(0x4d6bfe).into()),
        ),
        ModelMaker::Kimi => (crate::icons::KIMI_MARK, None),
        ModelMaker::Glm => (crate::icons::GLM_MARK, None),
        ModelMaker::Qwen => (crate::icons::QWEN_MARK, Some(gpui::rgb(0x615ced).into())),
        ModelMaker::MiniMax => (crate::icons::MINIMAX_MARK, Some(gpui::rgb(0xe2167e).into())),
        ModelMaker::Other => (crate::icons::CHAT_ROUND_LINE, None),
    }
}

pub(crate) const BILLED_BY_ZUSE_NOTICE: &str =
    "This model uses Zuse credits, billed to the current workspace at API token rates.";

/// A model whose options pick what it runs (Devin Fusion: `lead` and
/// `sidekick`, plus effort and fast mode) is configured from a card that
/// opens when its row is hovered.
fn configured_in_place(model: &Model) -> bool {
    model.options.iter().any(|o| o.id == "lead")
}

/// The card reads like Devin's own Fusion panel: Lead, Effort, Sidekick,
/// then switches.
fn card_order(mut groups: Vec<SettingGroup>) -> Vec<SettingGroup> {
    if let Some(at) = groups
        .iter()
        .position(|g| g.id == ModelSetting::Option("lead".into()))
    {
        let lead = groups.remove(at);
        groups.insert(0, lead);
    }
    for group in &mut groups {
        if group.id == ModelSetting::Reasoning {
            group.label = "Effort".into();
        }
    }
    groups
}

const CONFIG_CARD_WIDTH: f32 = 252.0;

/// Boolean speed settings and binary context sizes use switches.
/// Enabled defaults retain their actual on position.
fn is_toggle(group: &SettingGroup) -> bool {
    let ModelSetting::Option(id) = &group.id else {
        return false;
    };
    zuse_protocol::presentation::model_option_switch_values(
        id,
        group.choices.iter().map(|choice| choice.value.as_str()),
    )
    .is_some()
}

fn toggle_group_is_on(group: &SettingGroup) -> bool {
    let ModelSetting::Option(id) = &group.id else {
        return false;
    };
    zuse_protocol::presentation::model_option_switch_values(
        id,
        group.choices.iter().map(|choice| choice.value.as_str()),
    )
    .is_some_and(|(on, _)| {
        group
            .choices
            .iter()
            .any(|choice| choice.selected && choice.value == on)
    })
}

#[derive(Clone)]
struct SettingChoice {
    label: String,
    reasoning: Option<ReasoningLevel>,
    value: String,
    selected: bool,
    default: bool,
}

#[derive(Clone)]
struct SettingGroup {
    id: ModelSetting,
    label: String,
    choices: Vec<SettingChoice>,
}

#[derive(Clone, PartialEq)]
struct PickersObservedState {
    selected_chat: Option<String>,
    selected_chat_meta: Option<(String, String, Option<String>, Option<ChatConfig>)>,
    selected_chat_is_intern_coordinator: bool,
    side_chat_harness_editable: bool,
    conversation_provider_editable: bool,
    selected_space: Option<String>,
    selected_device: Option<String>,
    effective_device: Option<String>,
    local_device_id: Option<String>,
    no_project: bool,
    engine_attached: bool,
    computer_offline: bool,
    cloud_project: Option<serde_json::Value>,
    missing_repository: Option<crate::state::MissingRepository>,
    canvas_target: crate::state::CanvasTarget,
    cloud_user_id: Option<String>,
    cloud_organization_id: Option<String>,
    cloud_offers_cloud: bool,
    hosted_on_cloud_computer: bool,
    spaces: Vec<(String, String, String, Option<String>, bool)>,
    devices: Vec<(String, String, String, bool)>,
    configuration_saving: bool,
    configuration_blocked: bool,
    configuration_notice: Option<(String, String)>,
}

impl PickersObservedState {
    fn capture(state: &AppState) -> Self {
        let now = chrono::Utc::now();
        Self {
            selected_chat: state.selected_chat.clone(),
            selected_chat_meta: state.selected_chat_row().map(|c| {
                (
                    c.id.clone(),
                    c.device_id.clone(),
                    c.space_id.clone(),
                    c.config.clone(),
                )
            }),
            selected_chat_is_intern_coordinator: state.selected_chat_is_intern_coordinator(),
            side_chat_harness_editable: state.side_chat_harness_editable(),
            conversation_provider_editable: state.conversation_provider_editable(),
            selected_space: state.selected_space.clone(),
            selected_device: state.selected_device.clone(),
            effective_device: state.effective_device_id(),
            local_device_id: state.local_device_id.clone(),
            no_project: state.no_project,
            engine_attached: state.engine().is_some(),
            computer_offline: state.computer_offline(),
            cloud_project: state.cloud_project.clone(),
            missing_repository: state.missing_repository.clone(),
            canvas_target: state.current_canvas_target(),
            cloud_user_id: state.cloud_user_id().map(str::to_owned),
            cloud_organization_id: state.cloud_organization_id().map(str::to_owned),
            cloud_offers_cloud: state.cloud_access().offers_cloud(),
            hosted_on_cloud_computer: state.hosted_on_cloud_computer,
            spaces: state
                .spaces
                .iter()
                .map(|s| {
                    (
                        s.id.clone(),
                        s.device_id.clone(),
                        s.path.clone(),
                        s.name.clone(),
                        s.git_detected,
                    )
                })
                .collect(),
            devices: state
                .devices
                .iter()
                .map(|d| {
                    (
                        d.id.clone(),
                        d.name.clone(),
                        d.platform.clone(),
                        state.device_online(&d.id, now),
                    )
                })
                .collect(),
            configuration_saving: state.configuration_saving(),
            configuration_blocked: state.configuration_blocked(),
            configuration_notice: state.configuration_notice(),
        }
    }
}

pub struct Pickers {
    cloud: cloud::Cloud,
    computers: Vec<ComputerChoice>,
    state: Entity<AppState>,
    config: DraftConfig,
    linked_run: Option<linked_run::PendingRun>,
    source_picker: Entity<zuse_viewport::creation_sources::SourcePicker>,
    import_picker: Entity<zuse_viewport::import_chat::ImportMenu>,
    import_tasks: HashMap<u64, Task<()>>,
    source_tasks: HashMap<u64, Task<()>>,
    /// Thread-naming binding (Settings → General): the model picker reads and
    /// emits the local device's title settings instead of a composer draft.
    /// `config.harness` then only tracks the tab being browsed.
    title: Option<TitleSettings>,
    /// Automation binding (Automations → editor): picks edit that agent.
    automation: Option<automation::AutomationBinding>,
    settings_model: settings_models::State,
    /// Sticky last-used picks (zuse `zuse.composer.defaults:v1`): seeds the
    /// new-chat chips and is rewritten on every new-chat pick.
    defaults: ComposerDefaults,
    _settings_observe: Subscription,
    /// Where [`Self::defaults`] persists (`{data_dir}/composer-defaults.json`);
    /// `None` before bootstrap stamps the state (writes are skipped).
    data_dir: Option<PathBuf>,
    /// Selection the draft picks belong to — switching chats drops them so a
    /// pick made in one chat never leaks into another.
    draft_owner: Option<String>,
    /// Space the branch draft/cache belong to (see the state observer).
    space_owner: Option<String>,
    device_owner: Option<String>,
    target_generation: u64,
    menu_geometry: HashMap<PickerKind, popover::MenuGeometry>,
    model_trigger_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    // Keep the open menu anchored while its selected label and options change.
    /// The model chip glides to its content's width as the model, effort
    /// or fast tier changes; `chip_resizing` clips instead of truncating
    /// while it moves.
    chip_width: Option<compact::ScalarTransition>,
    chip_resizing: bool,
    open_model_height: f32,
    compact_model_list: bool,
    /// The model list's provider tab strip: its sideways scroll, and the
    /// tab last brought into view as the list scrolled.
    compact_strip_viewed: Option<usize>,
    effort_dragging: bool,
    compact_motion: compact::CompactMotion,
    compact_keyboard: bool,
    effort_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    open: popover::Popup<PickerKind>,
    /// The harness/model picker's rail selection (favorites vs the effective
    /// harness's list). Re-primed on every open.
    model_rail: ModelRail,
    model_scope: Option<HarnessId>,
    /// The model maker a rail tab narrows the Zuse agent's models to.
    model_maker: Option<ModelMaker>,
    /// The saved account a rail tab narrows `model_scope` to, when that
    /// provider has more than one.
    model_account: Option<String>,
    /// The way (saved account, CLIProxyAPI) each provider's group lists its
    /// models in this opening of the menu, after a click on its chip.
    ways_view: HashMap<HarnessId, accounts::Way>,
    model_menu: model_menu::MenuState,
    /// Your own account also runs the credits model just picked: which one?
    credit_check: Option<own_copy::CreditCheck>,
    setting_menu: Option<ModelSetting>,
    setting_active: usize,
    setting_on_left: bool,
    setting_hover: popover::HoverIntent<ModelSetting>,
    setting_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    setting_scroll: gpui::ScrollHandle,
    setting_scope: SettingScope,
    /// The model row whose settings card is open (see [`configured_in_place`]).
    config_row: Option<usize>,
    config_hover: popover::HoverIntent<usize>,
    config_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    config_on_left: bool,
    /// Where a card choice list just closed after a pick: the pointer is
    /// still over it, and that must not read as leaving the card.
    config_grace: Option<gpui::Bounds<gpui::Pixels>>,
    accounts: accounts::State,
    harnesses: Loadable<Vec<HarnessDescriptor>>,
    models: HashMap<HarnessId, Loadable<Vec<Model>>>,
    /// Models turned off in Settings: never listed, but a chat already on
    /// one keeps its reasoning levels and options.
    hidden_models: HashMap<HarnessId, Vec<Model>>,
    model_refresh_errors: HashMap<HarnessId, String>,
    /// The loaded harness list belongs to the previous device: reload it
    /// once, keeping its rows on screen meanwhile (see the state observer).
    harnesses_stale: bool,
    /// The stale harness list's reload is in flight (one request).
    harnesses_revalidating: bool,
    /// Loaded model slots still holding the previous device's catalog: shown
    /// while the new device's reload runs, never used to resolve a send, and
    /// cleared only when the new device's answer lands (a failure replaces
    /// the rows rather than keeping the wrong device's).
    stale_models: HashSet<HarnessId>,
    /// Stale slots whose reload is in flight (one request per slot).
    revalidating: HashSet<HarnessId>,
    refs: Loadable<Vec<RepoRef>>,
    /// Space id the `refs` slot belongs to (invalidated on space change).
    refs_space: Option<String>,
    /// Highlighted row in the open list (keyboard nav).
    active: usize,
    workspace_keyboard: bool,
    workspace_ready: bool,
    /// Models-list scroll — keyboard nav keeps the highlighted row in view.
    /// A `UniformListScrollHandle`: the model list virtualizes (7k-model
    /// catalogs must scroll smoothly), and this is its handle; the plain
    /// base handle inside serves the floating scrollbar's metrics.
    model_scroll: gpui::UniformListScrollHandle,
    /// Flattened rows the list/keyboard/⌘N all walk, cached per
    /// [`ModelRowsKey`]: a 7k-model catalog rebuilt+ranked on every
    /// keystroke, arrow press AND render was the picker's open/scroll lag.
    model_rows_cache: std::cell::RefCell<Option<(ModelRowsKey, std::sync::Arc<Vec<ModelRowData>>)>>,
    /// Bumped on every catalog/favorites mutation; invalidates the cache.
    catalog_rev: u64,
    last_menu_refresh: Option<std::time::Instant>,
    /// Hover/drag state of the floating menu scrollbar. One instance serves
    /// every picker list like `menu_scroll` does — the popups are mutually
    /// exclusive, so only one list mounts at a time.
    menu_bar: popover::MenuScrollbarState,
    /// Scroll handle shared by the plain-div picker lists (branch, project,
    /// device) — the popups are mutually exclusive, so only one mounts at a
    /// time and a fresh open resets the offset.
    menu_scroll: gpui::ScrollHandle,
    /// Shared search / URL / name input, reused across popovers.
    search: Entity<ComposerInput>,
    /// One-shot mute for the next Edited event's highlight reset — armed by
    /// [`Self::toggle`]'s programmatic clear (see the subscription).
    search_reset_muted: bool,
    focus: FocusHandle,
    retry_focus: FocusHandle,
    proxy_settings_focus: FocusHandle,
    drawn_notices: std::cell::RefCell<Vec<FocusHandle>>,
    /// `ZUSE_OPEN_PICKER` boot: keep claiming focus until it sticks, so
    /// keyboard nav drives the data-side-opened popover (headless rigs have
    /// no synthetic pointer, but synthetic keys do arrive).
    boot_focus_pending: bool,
    /// Reclaim focus while mounting: shell recovery can replace an immediate
    /// focus request while the menu is still absent from the dispatch tree.
    focus_on_mount: bool,
    load_task: Option<Task<()>>,
    /// Own slot: the refs load runs concurrently with the eager
    /// harness/model loads — sharing `load_task` would abort one mid-flight.
    refs_task: Option<Task<()>>,
    /// In-flight mid-session `SwitchRef` (the ref being switched to).
    switching: Option<String>,
    switch_task: Option<Task<()>>,
    /// Last mid-session switch failure (shown in the ref popover).
    switch_error: Option<String>,
    _search_events: Subscription,
    _state_observe: Subscription,
    last_state_snapshot: Option<PickersObservedState>,
    _catalog_observe: Subscription,
}

impl Pickers {
    /// The unsent picks of the draft in front: a new chat's, or a cloud
    /// chat's before a message carries them. An open chat's other picks are
    /// saved with the chat itself. The outer `None` means the picks shown
    /// aren't this draft's (yet).
    pub(crate) fn draft_settings(&self, cx: &App) -> Option<Option<DraftSettings>> {
        if self.cloud.task_binding.is_some() {
            let cloud = self.unsent_cloud_task_choice();
            return Some(cloud.map(|choice| DraftSettings {
                cloud_pick: Some(choice),
                ..Default::default()
            }));
        }
        let state = self.state.read(cx);
        if state.selected_chat.is_some() {
            return Some(None);
        }
        if self.draft_owner.is_some() || state.selected_space != self.space_owner {
            return None;
        }
        let config = &self.config;
        Some(Some(DraftSettings {
            harness: config.harness,
            model: config.model.clone(),
            reasoning: config.reasoning,
            sandbox: config.sandbox,
            plan: config.plan,
            account: self.accounts.selected.clone(),
            project: self.space_owner.clone(),
            branch: config.branch.clone(),
            new_worktree: config.checkout == CheckoutKind::NewWorktree,
            cloud_pick: None,
        }))
    }

    /// Bring a saved draft's picks back for the draft in front.
    pub(crate) fn restore_draft_settings(
        &mut self,
        settings: DraftSettings,
        cx: &mut Context<Self>,
    ) {
        if let Some(choice) = settings.cloud_pick {
            self.restore_cloud_task_choice(choice, cx);
            return;
        }
        let state = self.state.read(cx);
        if state.selected_chat.is_some() || self.cloud.task_binding.is_some() {
            return;
        }
        // The change that brought the draft in front must not drop its picks.
        self.draft_owner = None;
        if settings.project == state.selected_space {
            self.space_owner = settings.project;
            self.config.branch = settings.branch;
            self.config.checkout = if settings.new_worktree {
                CheckoutKind::NewWorktree
            } else {
                CheckoutKind::Local
            };
        }
        self.accounts.selected = settings.account;
        self.config.harness = settings.harness;
        self.config.model = settings.model;
        self.config.reasoning = settings.reasoning;
        // The model may be gone since; the lists say so once they load.
        self.config.revalidate_local_model = self.config.model.is_some();
        self.config.sandbox = settings.sandbox;
        self.config.plan = settings.plan;
        self.catalog_rev += 1;
        cx.notify();
    }

    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self::build(state, None, false, None, cx)
    }

    /// The model picker bound to thread naming: only title-capable agents,
    /// no traits tray, and picks surface as [`TitleModelPicked`].
    pub fn new_for_titles(
        state: Entity<AppState>,
        settings: TitleSettings,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(state, Some(settings), false, None, cx)
    }

    pub fn set_title_settings(&mut self, settings: TitleSettings, cx: &mut Context<Self>) {
        self.config.harness = None;
        self.title = Some(settings);
        self.catalog_rev += 1;
        cx.notify();
    }

    fn build(
        state: Entity<AppState>,
        title: Option<TitleSettings>,
        default_settings: bool,
        automation: Option<automation::AutomationBinding>,
        cx: &mut Context<Self>,
    ) -> Self {
        let source_picker = Self::new_creation_sources(cx);
        let import_picker = Self::new_import_menu(cx);
        let search = cx.new(|cx| {
            ComposerInput::with_context("Search…", "PaletteSearch", cx)
                .with_accessibility_role(gpui::Role::SearchInput)
        });
        let search_events = cx.subscribe(&search, |this: &mut Self, _, event, cx| match event {
            ComposerInputEvent::Edited => {
                // Typing in a filter resets the highlight to the top of the
                // fresh results. `set_text` emits Edited on programmatic
                // clears too, and this subscription runs AFTER `toggle`
                // returns — an unmuted reset clobbers the just-anchored
                // selected row back to 0, leaving the top row wearing a
                // second highlight next to the selection (user report;
                // `toggle` arms the mute right before its clear).
                if !std::mem::take(&mut this.search_reset_muted) {
                    if matches!(
                        this.open_kind(),
                        Some(PickerKind::Branch | PickerKind::Space | PickerKind::Device)
                    ) {
                        this.active = 0;
                    }
                    if this.open_kind() == Some(PickerKind::HarnessModel) {
                        this.setting_menu = None;
                        this.setting_bounds = None;
                        this.active = 0;
                        this.model_menu.hover.reset();
                        if this.compact_model_picker(cx) {
                            this.reset_reference_scroll();
                        } else {
                            this.model_scroll_base().set_offset(gpui::Point::default());
                        }
                    }
                }
                cx.notify();
            }
            ComposerInputEvent::Submitted | ComposerInputEvent::ModifiedSubmitted => {
                this.on_search_submit(cx)
            }
            // Pasted images/files don't apply to a search box.
            ComposerInputEvent::PastedImages(_)
            | ComposerInputEvent::PastedPaths(_)
            | ComposerInputEvent::PastedText { .. }
            | ComposerInputEvent::OpenAttachment(_)
            | ComposerInputEvent::OpenFile(_)
            | ComposerInputEvent::CursorMoved
            | ComposerInputEvent::Typed
            | ComposerInputEvent::ListDelete
            | ComposerInputEvent::ViewportChanged
            | ComposerInputEvent::MentionNavigate(_)
            | ComposerInputEvent::MentionAccept
            | ComposerInputEvent::MentionDismiss
            | ComposerInputEvent::PromptSuggestionAccept => {}
        });
        // Chat selection / config changes must re-render the chips (child views
        // only re-render on their own notify). A selection change also drops
        // the draft picks — they belonged to the previous chat/new-chat canvas.
        let state_observe = cx.observe(&state, |this: &mut Self, state, cx| {
            if this.is_automation() {
                cx.notify();
                return;
            }
            let snapshot = PickersObservedState::capture(state.read(cx));
            if this.last_state_snapshot.as_ref() == Some(&snapshot) {
                return;
            }
            this.last_state_snapshot = Some(snapshot);
            let selected = state.read(cx).selected_chat.clone();
            if selected != this.draft_owner {
                this.draft_owner = selected;
                this.accounts.selected = None;
                this.config.harness = None;
                this.config.model = None;
                this.config.reasoning = None;
                this.config.revalidate_local_model = false;
                this.config.sandbox = None;
                this.config.plan = false;
                this.switch_error = None;
            }
            // A space switch invalidates the branch draft + cache — the folder
            // (and possibly the device) changed under them.
            let space = state.read(cx).selected_space.clone();
            let device = state.read(cx).effective_device_id();
            let device_changed = device != this.device_owner;
            let workspace_ready = state
                .read(cx)
                .selected_space_row()
                .is_some_and(|s| s.git_detected);
            if space != this.space_owner
                || device_changed
                || workspace_ready != this.workspace_ready
            {
                this.space_owner = space;
                this.device_owner = device;
                this.workspace_ready = workspace_ready;
                this.setting_menu = None;
                this.setting_bounds = None;
                this.refs_task = None;
                this.config.branch = None;
                this.config.checkout = Self::remembered_checkout(&state, &this.defaults, cx);
                this.refs = Loadable::Idle;
                this.refs_space = None;
            }
            let source_target = this.creation_source_target(cx);
            this.source_picker
                .update(cx, |picker, cx| picker.set_target(source_target, cx));
            // Catalogs are per-DEVICE (fetched from the space's host), so a
            // project switch on the same device keeps them. A device switch
            // revalidates against the new host with the loaded rows still on
            // screen, so the model chip never blanks; in-flight loads for
            // the old host are discarded by the generation bump and restart.
            // A settings picker's catalogs are always this device's.
            if device_changed && !this.is_settings_model() && !this.is_automation() {
                this.accounts = Default::default();
                this.target_generation = this.target_generation.wrapping_add(1);
                this.load_task = None;
                this.harnesses_revalidating = false;
                if matches!(this.harnesses, Loadable::Ready(_)) {
                    this.harnesses_stale = true;
                } else {
                    this.harnesses = Loadable::Idle;
                }
                this.models
                    .retain(|_, slot| matches!(slot, Loadable::Ready(_)));
                this.stale_models = this.models.keys().copied().collect();
                this.revalidating.clear();
                this.model_refresh_errors.clear();
                this.last_menu_refresh = None;
                this.catalog_rev += 1;
            }
            cx.notify();
        });
        // A Settings → Providers toggle changed some device's enabled set:
        // force-refresh the cached catalog so the rail/chips follow without a
        // restart (stale rows stay visible while the reload runs).
        let catalog_observe = cx.observe_global::<HarnessCatalogChanged>(|this: &mut Self, cx| {
            this.reload_defaults();
            this.ensure_harnesses(true, cx);
            cx.notify();
        });
        // Dev/testing knob: `ZUSE_OPEN_PICKER=model|traits|repo|branch` boots
        // with that popover open — synthetic input can't reach the app on
        // headless compositors, so captures need a data-side path.
        let boot_open = match std::env::var("ZUSE_OPEN_PICKER").ok().as_deref() {
            _ if title.is_some() || default_settings || automation.is_some() => None,
            Some("model") => Some(PickerKind::HarnessModel),
            Some("traits") => Some(PickerKind::HarnessModel),
            Some("branch") => Some(PickerKind::Branch),
            Some("checkout") => Some(PickerKind::Checkout),
            Some("project") => Some(PickerKind::Space),
            Some("device") => Some(PickerKind::Device),
            _ => None,
        };
        let mut open = popover::Popup::default();
        if let Some(kind) = boot_open {
            open.open(kind);
        }
        // Sticky last-used picks: loaded synchronously so the very first frame
        // shows the remembered harness/model/reasoning, never a placeholder.
        let data_dir = state.read(cx).data_dir.clone();
        let defaults = data_dir
            .as_deref()
            .map(ComposerDefaults::load)
            .unwrap_or_default();
        // Restore explicit opt-outs as well as project picks before the first frame.
        // The saved device and project are ids on this computer: another
        // computer's view starts on its own device and never reads them, so
        // a new chat there can never target this computer's device.
        if title.is_none()
            && automation.is_none()
            && !default_settings
            && crate::computers::is_this_computer(state.entity_id(), cx)
        {
            state.update(cx, |s, _| s.restore_composer_target(&defaults));
        }
        let settings_observe =
            cx.observe_global::<crate::settings::SettingsStore>(|this: &mut Self, cx| {
                this.catalog_rev += 1;
                cx.notify();
            });
        let draft_owner = state.read(cx).selected_chat.clone();
        let space_owner = state.read(cx).selected_space.clone();
        let device_owner = state.read(cx).effective_device_id();
        let checkout = Self::remembered_checkout(&state, &defaults, cx);
        let workspace_ready = state
            .read(cx)
            .selected_space_row()
            .is_some_and(|s| s.git_detected);
        let initial_snapshot = PickersObservedState::capture(state.read(cx));
        Self {
            cloud: Default::default(),
            computers: Vec::new(),
            state,
            space_owner,
            device_owner,
            target_generation: 0,
            menu_geometry: HashMap::new(),
            model_trigger_bounds: None,
            chip_width: None,
            chip_resizing: false,
            open_model_height: model_menu_height(0),
            compact_model_list: false,
            compact_strip_viewed: None,
            effort_dragging: false,
            compact_motion: compact::CompactMotion::default(),
            compact_keyboard: false,
            effort_bounds: None,
            config: DraftConfig {
                checkout,
                ..Default::default()
            },
            linked_run: None,
            source_picker,
            import_picker,
            import_tasks: Default::default(),
            source_tasks: Default::default(),
            title,
            automation,
            settings_model: settings_models::State::new(default_settings, cx),
            defaults,
            _settings_observe: settings_observe,
            data_dir,
            draft_owner,
            open,
            model_rail: ModelRail::default(),
            model_scope: None,
            model_maker: None,
            model_account: None,
            ways_view: HashMap::new(),
            model_menu: Default::default(),
            credit_check: None,
            setting_menu: None,
            setting_active: 0,
            setting_on_left: false,
            setting_hover: popover::HoverIntent::default(),
            setting_bounds: None,
            setting_scroll: gpui::ScrollHandle::new(),
            setting_scope: SettingScope::Tray,
            config_row: None,
            config_hover: popover::HoverIntent::default(),
            config_bounds: None,
            config_on_left: false,
            config_grace: None,
            accounts: Default::default(),
            harnesses: Loadable::Idle,
            models: HashMap::new(),
            hidden_models: HashMap::new(),
            model_refresh_errors: HashMap::new(),
            harnesses_stale: false,
            harnesses_revalidating: false,
            stale_models: HashSet::new(),
            revalidating: HashSet::new(),
            refs: Loadable::Idle,
            refs_space: None,
            active: 0,
            workspace_keyboard: false,
            workspace_ready,
            model_scroll: gpui::UniformListScrollHandle::new(),
            model_rows_cache: std::cell::RefCell::new(None),
            catalog_rev: 0,
            last_menu_refresh: None,
            menu_bar: popover::MenuScrollbarState::default(),
            menu_scroll: gpui::ScrollHandle::new(),
            search,
            search_reset_muted: false,
            focus: cx.focus_handle(),
            retry_focus: cx.focus_handle().tab_stop(true),
            proxy_settings_focus: cx.focus_handle().tab_stop(true),
            drawn_notices: Default::default(),
            boot_focus_pending: boot_open.is_some(),
            focus_on_mount: false,
            load_task: None,
            refs_task: None,
            switching: None,
            switch_task: None,
            switch_error: None,
            _search_events: search_events,
            _state_observe: state_observe,
            last_state_snapshot: Some(initial_snapshot),
            _catalog_observe: catalog_observe,
        }
    }

    /// Persist the sticky defaults (best-effort; picks are rare and tiny).
    pub(super) fn save_defaults(&self) {
        // The title picker never writes run picks into the composer's memory.
        if self.is_settings_model() || self.is_automation() {
            return;
        }
        self.persist_defaults();
    }

    /// Re-read the shared memory: the composer and the thread-naming picker
    /// each hold a copy, and both write favorites.
    pub(crate) fn reload_defaults(&mut self) -> bool {
        let Some(dir) = self.data_dir.as_deref() else {
            return true;
        };
        if let Err(error) = self.defaults.reload(dir) {
            tracing::warn!(%error, "composer-defaults unreadable; keeping the last read");
            return false;
        }
        self.adopt_aliased_memory();
        self.catalog_rev += 1;
        true
    }

    /// Favorites and remembered settings saved under a family alias
    /// ("opus") belong to the catalog row it names.
    fn adopt_aliased_memory(&mut self) {
        for (&harness, loaded) in &self.models {
            if let Loadable::Ready(models) = loaded
                && !self.stale_models.contains(&harness)
            {
                self.defaults.adopt_model_ids(harness, |id| {
                    resolve_model(harness, models, id).map(|model| model.id.clone())
                });
            }
        }
    }

    fn persist_defaults(&self) {
        if let Some(dir) = self.data_dir.as_deref()
            && let Err(err) = self.defaults.save(dir)
        {
            tracing::warn!(error = %err, "composer-defaults save failed");
        }
    }

    /// Whether the current agent offers plan mode at all.
    pub fn plan_mode_available(&self, cx: &App) -> bool {
        !self.cloud_launch_frozen()
            && !self.state.read(cx).selected_chat_is_intern_coordinator()
            && !matches!(
                self.resolved(cx).harness,
                Some(HarnessId::Pi | HarnessId::Muse)
            )
    }

    /// Flip plan mode for the draft or the selected chat; the access level is
    /// left as it is. `false` when the chat's saved choices could not be
    /// staged (the caller explains why).
    pub fn toggle_plan_mode(&mut self, cx: &mut Context<Self>) -> bool {
        let resolved = self.resolved(cx);
        // Turning plan mode off is always allowed, even after switching to an
        // agent that does not offer it.
        if self.cloud_launch_frozen() || (!resolved.plan && !self.plan_mode_available(cx)) {
            return true;
        }
        let plan = !resolved.plan;
        if self.state.read(cx).selected_chat.is_none() {
            self.config.plan = plan;
            cx.notify();
            return true;
        }
        let Some(config) = resolved.chat_config() else {
            return false;
        };
        self.state.update(cx, |state, cx| {
            state.stage_chat_configuration(zuse_protocol::ChatConfigPatch::plan(plan), config, cx)
        })
    }

    pub fn set_draft_sandbox(&mut self, sandbox: SandboxLevel, cx: &mut Context<Self>) {
        if self.cloud_launch_frozen() {
            return;
        }
        if self.state.read(cx).selected_chat.is_none() {
            self.config.sandbox = Some(sandbox);
            cx.notify();
        }
    }

    /// Revalidate catalogs against a new host with the loaded rows still on
    /// screen; in-flight loads for the old host are discarded by the
    /// generation bump and restart.
    fn invalidate_device_catalogs(&mut self) {
        self.accounts = Default::default();
        self.target_generation = self.target_generation.wrapping_add(1);
        self.load_task = None;
        self.harnesses_revalidating = false;
        if matches!(self.harnesses, Loadable::Ready(_)) {
            self.harnesses_stale = true;
        } else {
            self.harnesses = Loadable::Idle;
        }
        self.models
            .retain(|_, slot| matches!(slot, Loadable::Ready(_)));
        self.stale_models = self.models.keys().copied().collect();
        self.revalidating.clear();
        self.model_refresh_errors.clear();
        self.last_menu_refresh = None;
        self.catalog_rev += 1;
    }

    /// The choice picks edit in place: a bound cloud task's or automation's.
    fn bound_choice(&self) -> Option<&ChatConfig> {
        self.cloud
            .task_binding
            .as_ref()
            .and_then(|binding| binding.shown.as_ref())
            .or_else(|| self.automation.as_ref().map(|binding| &binding.choice))
    }

    pub fn draft(&self) -> &DraftConfig {
        &self.config
    }

    /// Keep a first-send snapshot stable while it is being submitted.
    fn harness_locked(&self, cx: &App) -> bool {
        if self.cloud.task_binding.is_some() || self.is_automation() {
            return false;
        }
        let state = self.state.read(cx);
        !self.is_settings_model()
            && state.selected_chat.is_some()
            && !state.side_chat_harness_editable()
            && !state.conversation_provider_editable()
    }

    fn adopt_legacy_proxy(&mut self, cx: &mut Context<Self>) {
        let legacy = self.reload_defaults()
            && self.space_target(cx).is_none()
            && self
                .engine(cx)
                .is_some_and(|engine| engine.on_this_machine())
            && self
                .harnesses
                .ready()
                .is_some_and(|list| list.iter().any(|d| d.claude_default));
        if !legacy || crate::settings::current(cx).claude_proxy_adopted {
            return;
        }
        let recorded =
            run_selection::claude_code_recorded(crate::settings::default_model(cx), &self.defaults);
        let mut defaults = self.defaults.clone();
        defaults.adopt_claude_proxy();
        let Some(Ok(())) = self.data_dir.as_deref().map(|dir| defaults.save(dir)) else {
            return;
        };
        self.defaults = defaults;
        crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
            settings.claude_proxy_adopted = true;
            if let Some(selection) = settings
                .default_model
                .as_mut()
                .filter(|selection| selection.provider == HarnessId::ClaudeCode)
                && zuse_providers::claude::connection_options(&selection.model_options).is_empty()
                && !recorded
            {
                to_wire(&mut HarnessId::ClaudeProxy, &mut selection.model_options);
            }
        });
        bump_harness_catalog(cx);
    }

    fn engine(&self, cx: &App) -> Option<EngineHandle> {
        self.state.read(cx).engine().cloned()
    }

    /// The selected target device when it differs from the connected
    /// engine's own — harness/model catalogs come from the device that RUNS
    /// the agents (the CLIs live there; the viewer may have neither claude
    /// nor codex installed — user report: "can't load codex models/traits
    /// anywhere" from a Mac without codex).
    fn space_target(&self, cx: &App) -> Option<String> {
        // Thread naming is this device's setting; so are its catalogs.
        if self.is_settings_model() {
            return None;
        }
        if let Some(device) = self.automation_device() {
            return device;
        }
        let state = self.state.read(cx);
        let device = state.effective_device_id()?;
        (state.local_device_id.as_deref() != Some(device.as_str())).then_some(device)
    }

    /// The catalog this picker resolves against: the cloud computer's for a
    /// cloud chat, else the engine's for the target device.
    fn catalog(&self, cx: &App) -> run_selection::Catalog<'_> {
        if self.cloud_models_active(cx) {
            run_selection::Catalog {
                harnesses: &self.cloud.harnesses,
                models: &self.cloud.models,
                hidden: None,
                source: run_selection::Source::Cloud(self.cloud.catalog.as_ref()),
                offers: Some(&self.cloud.offers),
            }
        } else {
            run_selection::Catalog {
                harnesses: &self.harnesses,
                models: &self.models,
                hidden: Some(&self.hidden_models),
                source: run_selection::Source::Local {
                    harnesses_stale: self.harnesses_stale,
                    stale_models: &self.stale_models,
                },
                offers: None,
            }
        }
    }

    fn sources<'a>(&'a self, cx: &'a App) -> run_selection::Sources<'a> {
        use run_selection::{Chat, Mode};
        let state = self.state.read(cx);
        let mode = if let Some(title) = &self.title {
            Mode::Titles(title)
        } else if let Some(binding) = &self.automation {
            Mode::Composer(Chat::Listed(Some(&binding.choice)))
        } else if self.settings_model.defaults {
            Mode::DefaultModel
        } else if let Some(binding) = &self.cloud.task_binding {
            Mode::CloudTask(binding.shown.as_ref())
        } else if state.selected_chat.is_none() {
            Mode::Composer(Chat::New)
        } else {
            Mode::Composer(match state.selected_chat_row() {
                Some(chat) => Chat::Listed(chat.config.as_ref()),
                None => Chat::Unlisted,
            })
        };
        run_selection::Sources {
            mode,
            draft: &self.config,
            account: self.accounts.selected.as_ref(),
            saved_default: crate::settings::default_model(cx),
            sticky: &self.defaults,
            permission: crate::settings::default_permission_mode(cx),
            configurable: self.model_configuration_available(cx),
            levels: !self.in_dialog(),
        }
    }

    /// The run this picker currently selects (see [`run_selection`]).
    fn selection<'a>(&'a self, cx: &'a App) -> run_selection::Selection<'a> {
        run_selection::select(self.sources(cx), self.catalog(cx))
    }

    /// Why the model lists cannot load right now, when nothing is on its way:
    /// the computer that lists them is not connected (and not merely asleep,
    /// which shows "Waking the computer…" while a wake runs). The loads skip
    /// an offline computer, so without this the picker read "Checking
    /// available agents…" for as long as it stayed offline. Retry reconnects.
    pub(super) fn catalog_unreachable(&self, cx: &App) -> Option<String> {
        if self.cloud_models_active(cx) || self.is_settings_model() {
            return None;
        }
        let state = self.state.read(cx);
        if state.computer_asleep() {
            return None;
        }
        let name = state
            .computer_label
            .clone()
            .unwrap_or_else(|| "This computer".to_owned());
        state
            .computer_offline()
            .then(|| format!("{name} isn't connected, so its models can't be listed. Retry."))
    }

    pub(crate) fn local_agent_unverified(&self, cx: &App) -> bool {
        self.selection(cx).local_agent_unverified()
    }

    /// The catalog is loaded and offers nothing runnable — the no-agents
    /// state. False while the catalog is still loading or failed.
    pub fn no_agents_available(&self, cx: &App) -> bool {
        self.selection(cx).no_agents()
    }

    pub(crate) fn steering_capability(&self, cx: &App) -> Option<bool> {
        let selection = self.selection(cx);
        let selected = selection.harness?;
        selection
            .catalog()
            .fresh_harnesses()?
            .iter()
            .find(|h| h.id == selected)
            .map(|h| {
                h.supports_steering && h.steering_mode == zuse_protocol::SteeringMode::StepBoundary
            })
    }

    pub(crate) fn steers_mid_turn(&self, cx: &App) -> bool {
        self.steering_capability(cx).unwrap_or(false)
    }

    /// The fully-resolved config the composer threads into the Run request and
    /// `Mutate createChat`: concrete model + reasoning whenever the catalog is
    /// loaded (no "engine picks a default" passthrough).
    pub fn resolved(&self, cx: &App) -> ResolvedRunConfig {
        let mut config = self.selection(cx).resolved();
        // A stored chat or a draft from another conversation may still carry
        // plan mode. Coordinators use the same policy as their engine config.
        if !self.is_settings_model()
            && !self.is_automation()
            && self.cloud.task_binding.is_none()
            && self.state.read(cx).selected_chat_is_intern_coordinator()
        {
            config.plan = false;
            config.sandbox = SandboxLevel::Auto;
            // Until its computer lists the coordinator's chat (a cloud
            // Intern's still connecting), it runs on the Intern's model,
            // never on this composer's last pick.
            let state = self.state.read(cx);
            let listed = state
                .selected_chat_row()
                .is_some_and(|chat| chat.config.is_some());
            if !listed
                && let Some(intern) = state
                    .selected_chat
                    .as_deref()
                    .and_then(|chat| state.coordinator_for_chat(chat))
                && let Ok(harness) =
                    HarnessId::try_from(intern.config.coordinator_model.harness.clone())
            {
                // All of them the Intern's: this composer's last reasoning and
                // options are another chat's.
                let model = &intern.config.coordinator_model;
                config.harness = Some(harness);
                config.model = model.model.clone();
                config.reasoning = None;
                config.model_options = model.model_options.clone().unwrap_or_default();
            }
        }
        config
    }

    // ---- open/close ----

    /// The picker that's open AND interactive — `None` while one animates out.
    fn open_kind(&self) -> Option<PickerKind> {
        self.open.as_open().copied()
    }

    /// Whether any picker popover is open (shell-side: session-nav shortcuts
    /// go quiet underneath an open popover instead of yanking the session out
    /// from under it).
    pub fn is_open(&self) -> bool {
        self.open.as_open().is_some()
    }

    /// The picker to render: open or mid-exit.
    fn mounted_kind(&self) -> Option<PickerKind> {
        self.open.get().copied()
    }

    /// Begin the exit animation (shared by every close path).
    fn animate_close(&mut self, cx: &mut Context<Self>) {
        if self.is_open() {
            if self.is_settings_model() || self.is_automation() {
                self.return_model_trigger_focus(cx);
            } else {
                cx.emit(ReturnComposerFocus::default());
            }
        }
        self.dismiss(cx);
    }

    /// Outside clicks and navigation keep focus at the clicked destination.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.focus_on_mount = false;
        self.effort_dragging = false;
        self.cancel_setting_hover();
        self.setting_menu = None;
        self.setting_bounds = None;
        self.close_config();
        self.menu_bar = popover::MenuScrollbarState::default();
        self.model_menu.hover.reset();
        self.model_menu.card_bounds = None;
        self.credit_check = None;
        if self.open.begin_close() {
            popover::reap_popup(cx, |pickers: &mut Self| &mut pickers.open);
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.animate_close(cx);
        cx.notify();
    }

    /// Capture knob (`ZUSE_OPEN_DIALOG=model`): open the combined
    /// harness/model menu programmatically.
    /// A jump-slot press while the model menu is open. The shell's session
    /// bindings (Mod+1…9) win the dispatch race — gpui runs a matched
    /// binding before any key handler — so the shell forwards the slot here
    /// instead of going quiet and eating the very chips the rows advertise
    /// (macOS field report: "cmd shortcuts do nothing in the model
    /// selector"). Returns whether the menu was open and the slot consumed.
    pub fn jump_model_slot(&mut self, slot: usize, cx: &mut Context<Self>) -> bool {
        if self.open_kind() != Some(PickerKind::HarnessModel) {
            return false;
        }
        self.activate_model_index(slot, cx);
        cx.notify();
        true
    }

    pub fn open_model_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_kind() != Some(PickerKind::HarnessModel) {
            self.toggle(PickerKind::HarnessModel, window, cx);
        }
    }

    fn toggle(&mut self, kind: PickerKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.cloud_launch_frozen() {
            return;
        }
        if kind == PickerKind::HarnessModel && self.settings_model.pending.is_some() {
            return;
        }
        if kind == PickerKind::HarnessModel && self.settings_model.defaults {
            self.config.harness = None;
            self.config.model = None;
        }
        // A press that found this picker open closes it — the card's
        // `on_mouse_down_out` already began the close on that same press,
        // so by click time the popup reads as closed and a plain toggle
        // would reopen it. A press while a DIFFERENT picker is open doesn't
        // count (see note_trigger_press_matching): that click switches.
        let pressed_open = self.open.take_press_was_open();
        if self.open_kind() == Some(kind) || pressed_open {
            self.animate_close(cx);
            if pressed_open {
                if self.is_automation() {
                    self.return_model_trigger_focus(cx);
                } else {
                    cx.emit(ReturnComposerFocus::default());
                }
            }
            cx.notify();
            return;
        }
        if kind == PickerKind::HarnessModel {
            // Its models come from the computer: opening the list wakes a
            // sleeping one instead of waiting on it forever.
            crate::state::AppState::wake_computer(self.state.clone(), cx);
            self.model_scope = self
                .selection(cx)
                .harness
                .or_else(|| self.rail_descriptors(cx).first().map(|p| p.id))
                .map(accounts::family)
                // The Zuse agent has no tab of its own; its makers do.
                .filter(|harness| *harness != HarnessId::Zuse);
            self.model_account = None;
            self.model_maker = None;
            if !self.ways_view.is_empty() {
                self.ways_view.clear();
                self.catalog_rev += 1;
            }
            self.open_model_height = model_menu_height(self.tray_group_count(cx));
            self.compact_model_list = true;
            self.compact_strip_viewed = None;
            self.effort_dragging = false;
            self.compact_keyboard = false;
            self.compact_motion = compact::CompactMotion::default();
            self.model_menu.reset_card_side();
        }
        if matches!(kind, PickerKind::Device | PickerKind::Space) {
            self.cloud.refresh();
        }
        self.open.open(kind);
        self.focus_on_mount = true;
        // The plain-div menus (branch / project / device) share one scroll
        // handle; a fresh open starts at the top. The model list resets its
        // own virtualized handle below. Sync the rail baselines so the jump
        // back to the top isn't read as scrolling.
        if kind != PickerKind::HarnessModel {
            popover::reset_menu_scroll(&self.menu_scroll, &mut self.menu_bar);
        }
        // Clearing stale text emits Edited AFTER this function returns —
        // mute that one event so its reset can't clobber the highlight
        // anchored below (the no-op clear is also skipped for the same
        // reason).
        self.search_reset_muted = !self.search.read(cx).text().is_empty();
        self.search.update(cx, |input, cx| {
            input.set_placeholder("Search…", cx);
            if !input.text().is_empty() {
                input.set_text("", cx);
            }
        });
        // Prime the model picker's rail BEFORE anchoring the highlight (the
        // visible rows depend on it): favorites when accessible stars exist,
        // otherwise the effective harness. Locked chats keep their own harness.
        if kind == PickerKind::HarnessModel {
            // Favorites may have been starred from the other picker.
            self.reload_defaults();
        }
        if kind == PickerKind::HarnessModel && self.title.is_some() {
            // Each open browses from the saved agent's tab.
            self.config.harness = None;
            self.model_rail = ModelRail::Harness;
        } else if kind == PickerKind::HarnessModel && self.compact_model_picker(cx) {
            // Every model, favorites first; the rail narrows to a provider.
            // The forced prefetch below loads every provider once the menu
            // is open; a second one here would race it for stale slots.
            self.model_rail = ModelRail::All;
            self.model_scope = None;
            self.model_maker = None;
        } else if kind == PickerKind::HarnessModel {
            let locked = self.harness_locked(cx);
            let effective = self.selection(cx).harness;
            let has_accessible_favorites = self.defaults.favorites.iter().any(|favorite| {
                !locked || (self.compact_model_picker(cx) && Some(favorite.harness) == effective)
            });
            self.model_rail = if has_accessible_favorites {
                ModelRail::Favorites
            } else {
                ModelRail::Harness
            };
            if self.compact_model_picker(cx) && self.model_rail == ModelRail::Favorites {
                self.model_scope = None;
                self.model_maker = None;
                self.prefetch_models(false, cx);
            }
        }
        // The keyboard-nav highlight starts ON the selected row — row 0
        // otherwise reads as a second active row (user report).
        self.active = match kind {
            PickerKind::Checkout => {
                let current = self.workspace_choice();
                self.workspace_choices(cx)
                    .iter()
                    .position(|choice| *choice == current)
                    .unwrap_or(0)
            }
            PickerKind::Branch => self.selected_ref_index(cx),
            PickerKind::HarnessModel => self.selected_model_index(cx),
            PickerKind::Space => self.selected_space_menu_index(cx),
            PickerKind::Device => self.selected_device_index(cx),
        };
        if kind == PickerKind::Checkout {
            self.workspace_keyboard = false;
        }
        if kind == PickerKind::HarnessModel {
            // scroll_to_item below may land anywhere; the first note of the
            // settled position is the fresh baseline, not scroll motion.
            popover::reset_menu_scroll(&self.model_scroll_base(), &mut self.menu_bar);
            if self.compact_model_picker(cx) {
                self.reset_reference_scroll();
                if self.active > 0 {
                    self.scroll_reference_row(self.active, cx);
                }
            } else {
                self.scroll_to_model_row(self.active, gpui::ScrollStrategy::Nearest, cx);
            }
        }
        // Model shortcuts start on the menu; its search field takes focus
        // when clicked. Ref and project pickers start in their filter input.
        match kind {
            PickerKind::Branch => {
                self.switch_error = None; // stale mid-session failures don't linger
                let handle = self.search.read(cx).focus_handle(cx);
                self.search.update(cx, |input, cx| {
                    input.set_placeholder("Search refs…", cx);
                });
                window.focus(&handle, cx);
            }
            PickerKind::Space => {
                let handle = self.search.read(cx).focus_handle(cx);
                self.search.update(cx, |input, cx| {
                    input.set_placeholder("Search projects…", cx);
                });
                window.focus(&handle, cx);
            }
            PickerKind::Device => {
                window.focus(&self.focus, cx);
            }
            PickerKind::HarnessModel => {
                let placeholder = if self.compact_model_picker(cx) {
                    self.compact_search_placeholder(cx)
                } else {
                    "Search models…".into()
                };
                self.search.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, cx);
                });
                window.focus(&self.focus, cx);
            }
            _ => window.focus(&self.focus, cx),
        }
        match kind {
            // Force: the checkout state moves under us (a send mints a
            // worktree+branch, terminals switch refs) — every open
            // revalidates, keeping stale rows visible until fresh ones land.
            PickerKind::Branch | PickerKind::Checkout => self.ensure_refs(true, cx),
            PickerKind::HarnessModel => {
                // Force: the enabled set moves under us (Settings → Providers,
                // possibly from another viewer) — every open revalidates,
                // keeping current rows visible until the fresh catalog lands.
                self.ensure_harnesses(true, cx);
                // Reopen on the rows already in memory. Revalidate once the
                // catalog cache has aged, or immediately through Retry.
                let refresh = self
                    .last_menu_refresh
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(60));
                if refresh && self.engine(cx).is_some() && !self.state.read(cx).computer_offline() {
                    self.last_menu_refresh = Some(std::time::Instant::now());
                }
                let retry = self
                    .models
                    .values()
                    .any(|slot| matches!(slot, Loadable::Error(_)))
                    || !self.model_refresh_errors.is_empty();
                self.prefetch_models(refresh || retry, cx);
            }
            // Reopening retries stale Cloud metadata without clearing visible rows.
            // A failed earlier read must not stay latched until app restart.
            PickerKind::Space | PickerKind::Device => {
                self.cloud.refresh();
                self.ensure_cloud(cx);
            }
        }
        cx.notify();
    }

    // ---- loads ----

    fn ensure_harnesses(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.cloud_models_active(cx) {
            if force {
                self.cloud.refresh();
            }
            self.ensure_cloud(cx);
            return;
        }
        if self.state.read(cx).computer_offline() {
            return;
        }
        self.ensure_accounts(force, cx);
        // Non-forced (the render loop's eager kick) only loads from Idle: an
        // Error that could re-trigger a load would flip back to Loading
        // before the retry row ever painted (and spam the engine); Retry
        // resets to Idle. FORCED refreshes (a Settings → Providers toggle, a
        // picker open) reload through Ready/Error too — the enabled set just
        // changed under the cache, which otherwise served the boot-time
        // catalog until restart (user report). Stale-while-revalidate: loaded
        // rows stay on screen while the fresh catalog lands.
        let reload = match self.harnesses {
            Loadable::Idle => true,
            Loadable::Loading => false,
            Loadable::Ready(_) | Loadable::Error(_) => {
                force || (self.harnesses_stale && !self.harnesses_revalidating)
            }
        };
        if !reload {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        if self.harnesses_stale {
            self.harnesses_revalidating = true;
        }
        let target = self.space_target(cx);
        let generation = self.target_generation;
        if !matches!(self.harnesses, Loadable::Ready(_)) {
            self.harnesses = Loadable::Loading;
            self.catalog_rev += 1;
        }
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let mut params = serde_json::Map::new();
            if let Some(target) = &target {
                params.insert(
                    "targetDeviceId".into(),
                    serde_json::Value::String(target.clone()),
                );
            }
            let result = engine
                .client()
                .call(methods::LIST_HARNESSES, serde_json::Value::Object(params))
                .await;
            if let Some(delay) = slow_catalog_delay() {
                cx.background_executor().timer(delay).await;
            }
            this.update(cx, |pickers, cx| {
                if pickers.target_generation != generation {
                    return;
                }
                pickers.harnesses_stale = false;
                pickers.harnesses_revalidating = false;
                pickers.catalog_rev += 1;
                pickers.harnesses = match result {
                    Ok(value) => match serde_json::from_value::<Vec<HarnessDescriptor>>(value) {
                        Ok(list) => Loadable::Ready(list),
                        Err(err) => Loadable::Error(err.to_string()),
                    },
                    Err(err) => Loadable::Error(err.to_string()),
                };
                pickers.adopt_legacy_proxy(cx);
                pickers.prefetch_models(false, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Resolve the active agent first. Other agents are discovered when the
    /// picker is opened, so startup doesn't compete with chat history on 3G.
    fn prefetch_models(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.cloud_models_active(cx) {
            self.ensure_cloud(cx);
            return;
        }
        if self.state.read(cx).computer_offline() {
            return;
        }
        let mut targets: Vec<HarnessId> = if self.open_kind() == Some(PickerKind::HarnessModel) {
            self.harnesses
                .ready()
                .map(|list| {
                    run_selection::offered(list, self.title.is_some())
                        .iter()
                        .map(|d| d.id)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if let Some(effective) = self.selection(cx).harness
            && !targets.contains(&effective)
        {
            targets.insert(0, effective);
        }
        for harness in targets {
            self.ensure_models(harness, force, cx);
        }
    }

    fn ensure_models(&mut self, harness: HarnessId, force: bool, cx: &mut Context<Self>) {
        if self.cloud_models_active(cx) {
            self.ensure_cloud(cx);
            return;
        }
        // Normal prefetches load absent/Idle slots once. Picker-open refreshes
        // also retry Ready/Error slots, while an in-flight load is always
        // reused. Ready rows stay visible until the replacement lands.
        if self.revalidating.contains(&harness) {
            return;
        }
        let reload = match self.models.get(&harness) {
            None | Some(Loadable::Idle) => true,
            Some(Loadable::Loading) => false,
            Some(Loadable::Ready(_)) | Some(Loadable::Error(_)) => {
                force || self.stale_models.contains(&harness)
            }
        };
        if !reload {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.revalidating.insert(harness);
        let target = self.space_target(cx);
        let generation = self.target_generation;
        if !matches!(self.models.get(&harness), Some(Loadable::Ready(_))) {
            self.models.insert(harness, Loadable::Loading);
            self.catalog_rev += 1;
        }
        cx.spawn(async move |this, cx| {
            let mut params = serde_json::json!({
                "harness": harness, "force": force, "includeHidden": true,
            });
            if let (Some(target), Some(object)) = (&target, params.as_object_mut()) {
                object.insert(
                    "targetDeviceId".into(),
                    serde_json::Value::String(target.clone()),
                );
            }
            // A plugin-heavy OpenCode cold start can fail once while caches,
            // MCP servers, or plugin runtimes are still warming. Keep this
            // single Loading slot alive for two retries so recovery requires
            // no picker close/reopen and cannot launch duplicate probes.
            let mut attempt = 1_u64;
            let result = loop {
                let result = engine
                    .client()
                    .call(methods::LIST_MODELS, params.clone())
                    .await;
                if result.is_ok() || harness != HarnessId::Opencode || attempt >= 3 {
                    break result;
                }
                if let Err(error) = &result {
                    tracing::warn!(
                        %error,
                        attempt,
                        "OpenCode model discovery failed; retrying automatically"
                    );
                }
                if this.update(cx, |_, _| {}).is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(attempt * 2))
                    .await;
                attempt += 1;
            };
            if let Some(delay) = slow_catalog_delay() {
                cx.background_executor().timer(delay).await;
            }
            let (loaded, hidden) = cx
                .background_executor()
                .spawn(async move {
                    let rows = result
                        .map_err(|err| err.to_string())
                        .and_then(|value| split_hidden_rows(value).map_err(|e| e.to_string()));
                    match rows {
                        Ok((mut models, mut hidden)) => {
                            offered_rows(Placement::Local, &mut models);
                            offered_rows(Placement::Local, &mut hidden);
                            (
                                Loadable::Ready(normalize_model_rows(harness, models)),
                                Some(normalize_model_rows(harness, hidden)),
                            )
                        }
                        Err(err) => (Loadable::Error(err), None),
                    }
                })
                .await;
            this.update(cx, |pickers, cx| {
                if pickers.target_generation != generation {
                    return;
                }
                if let Some(mut hidden) = hidden {
                    zuse_protocol::model_names::name_rows(&mut hidden);
                    pickers.hidden_models.insert(harness, hidden);
                }
                pickers.land_model_reload(harness, loaded, cx);
            })
            .ok();
        })
        .detach();
    }

    /// A model load for the current device landed. A slot that still held
    /// the previous device's rows is current again either way — on failure
    /// the error replaces those rows instead of being retained under them.
    fn land_model_reload(
        &mut self,
        harness: HarnessId,
        loaded: Loadable<Vec<Model>>,
        cx: &mut Context<Self>,
    ) {
        self.revalidating.remove(&harness);
        if self.stale_models.remove(&harness) {
            if matches!(loaded, Loadable::Error(_)) {
                self.models.remove(&harness);
            }
            self.catalog_rev += 1;
            cx.notify();
        }
        self.apply_model_catalog(harness, loaded, cx);
    }

    fn apply_model_catalog(
        &mut self,
        harness: HarnessId,
        mut loaded: Loadable<Vec<Model>>,
        cx: &mut Context<Self>,
    ) {
        if let Loadable::Ready(models) = &mut loaded {
            zuse_protocol::model_names::name_rows(models);
        }
        if let Loadable::Error(error) = &loaded {
            if self.model_refresh_errors.get(&harness) == Some(error)
                && matches!(
                    self.models.get(&harness),
                    Some(Loadable::Ready(_) | Loadable::Error(_))
                )
            {
                return;
            }
            self.model_refresh_errors.insert(harness, error.clone());
        } else {
            let resolved_error = self.model_refresh_errors.remove(&harness).is_some();
            if self.models.get(&harness) == Some(&loaded) {
                if resolved_error {
                    cx.notify();
                }
                return;
            }
        }
        if let Loadable::Error(error) = &loaded
            && matches!(self.models.get(&harness), Some(Loadable::Ready(_)))
        {
            tracing::warn!(%error, ?harness, "Model refresh failed; retaining visible rows");
            cx.notify();
            return;
        }
        let previous = self.highlighted_model(cx);
        self.model_menu.hover.cancel();
        if let Loadable::Ready(models) = &loaded {
            let fresh = self
                .defaults
                .remember_labels(models.iter().map(|m| (m.id.as_str(), m.label.as_str())));
            if fresh {
                self.save_defaults();
            }
        }
        self.models.insert(harness, loaded);
        self.adopt_aliased_memory();
        self.catalog_rev += 1;
        self.restore_model_highlight(previous, cx);
        self.refresh_compact_placeholder(cx);
        cx.notify();
    }

    /// ListRefs for the selected SPACE's folder — targeted at the space's
    /// device (relay-forwarded when remote), keyed/invalidated by space id.
    /// Rows carry checkout state (`current`, `worktreePath`) so the picker can
    /// tag refs and the checkout-kind selector can offer worktree reuse.
    fn ensure_refs(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.state.read(cx).computer_offline() {
            return;
        }
        let Some(space) = self.state.read(cx).selected_space_row().cloned() else {
            return;
        };
        if !space.git_detected {
            return;
        }
        let fresh = self.refs_space.as_deref() == Some(space.id.as_str());
        if fresh && matches!(self.refs, Loadable::Loading) {
            return; // a load is already in flight
        }
        // Non-forced (the footer's eager kick, re-run every render) only loads
        // from Idle: an Error must WAIT for an explicit retry/reopen (force),
        // or re-render would flip Error back to Loading before the retry row
        // ever paints — an eternal skeleton plus an RPC storm (user report:
        // "the ref dropdown never loads anything").
        if !force && fresh && !matches!(self.refs, Loadable::Idle) {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        // Stale-while-revalidate: a forced refresh of an already-loaded space
        // keeps the current rows on screen while the reload runs — a send that
        // just minted a worktree (or a terminal-side branch) appears on the
        // popover's next open without the list ever flashing to a skeleton.
        if !(force && fresh && matches!(self.refs, Loadable::Ready(_))) {
            self.refs = Loadable::Loading;
        }
        self.refs_space = Some(space.id.clone());
        self.refs_task = Some(cx.spawn(async move |this, cx| {
            let mut params = serde_json::Map::new();
            params.insert(
                "repoPath".into(),
                serde_json::Value::String(space.path.clone()),
            );
            if local.as_deref() != Some(space.device_id.as_str()) {
                params.insert(
                    "targetDeviceId".into(),
                    serde_json::Value::String(space.device_id.clone()),
                );
            }
            let result = engine
                .client()
                .call(methods::LIST_REFS, serde_json::Value::Object(params))
                .await;
            this.update(cx, |pickers, cx| {
                pickers.refs = match result {
                    Ok(value) => match serde_json::from_value::<Vec<RepoRef>>(value) {
                        Ok(refs) => Loadable::Ready(refs),
                        Err(err) => Loadable::Error(err.to_string()),
                    },
                    Err(err) => Loadable::Error(err.to_string()),
                };
                // Rows landed under an open, un-searched popover: re-home the
                // nav highlight to the selected row.
                if pickers.open_kind() == Some(PickerKind::Branch)
                    && pickers.search.read(cx).text().is_empty()
                {
                    pickers.active = pickers.selected_ref_index(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    // ---- selections ----

    fn pick_ref(&mut self, row: RepoRef, cx: &mut Context<Self>) {
        // Refs are fixed at creation: an existing session can never move
        // (wing's rule — the footer renders read-only labels there, so this
        // is a belt-and-braces guard).
        if self.state.read(cx).selected_chat_row().is_some() {
            return;
        }
        if row.worktree_path.is_some() {
            // Reuse the ref's existing worktree ("Current worktree").
            self.config.branch = Some(row.name.clone());
            self.config.checkout = CheckoutKind::Local;
        } else if self.config.checkout == CheckoutKind::NewWorktree || row.current {
            // Base pick for a new worktree, or the already-current ref.
            self.config.branch = Some(row.name.clone());
        } else {
            // Local mode + a plain non-current ref: CHECK OUT the space
            // folder (a full ref switch — picking `main` means "put my
            // local checkout on main", it must never flip the mode).
            self.switch_draft_ref(row, cx);
            return;
        }
        self.animate_close(cx);
        cx.notify();
    }

    /// Draft-mode checkout switch: `git checkout` in the SPACE's folder
    /// (relay-forwarded for remote spaces). Success records the pick and
    /// refreshes tags; failure keeps the popover open with git's message.
    fn switch_draft_ref(&mut self, row: RepoRef, cx: &mut Context<Self>) {
        if self.switching.is_some() {
            return; // one switch at a time
        }
        let Some(space) = self.state.read(cx).selected_space_row().cloned() else {
            return;
        };
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let local = self.state.read(cx).local_device_id.clone();
        self.switch_error = None;
        self.switching = Some(row.name.clone());
        let ref_name = row.name.clone();
        self.switch_task = Some(cx.spawn(async move |this, cx| {
            let mut params = serde_json::Map::new();
            params.insert(
                "repoPath".into(),
                serde_json::Value::String(space.path.clone()),
            );
            params.insert(
                "refName".into(),
                serde_json::Value::String(ref_name.clone()),
            );
            if local.as_deref() != Some(space.device_id.as_str()) {
                params.insert(
                    "targetDeviceId".into(),
                    serde_json::Value::String(space.device_id.clone()),
                );
            }
            let result = engine
                .client()
                .call(methods::SWITCH_REF, serde_json::Value::Object(params))
                .await;
            this.update(cx, |pickers, cx| {
                pickers.switching = None;
                match result {
                    Ok(_) => {
                        pickers.config.branch = Some(ref_name);
                        pickers.animate_close(cx);
                        pickers.ensure_refs(true, cx);
                    }
                    Err(err) => pickers.switch_error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn pick_checkout(&mut self, kind: CheckoutKind, cx: &mut Context<Self>) {
        if kind == CheckoutKind::Local
            && self.config.checkout == CheckoutKind::NewWorktree
            && self.selected_ref_worktree().is_none()
            && self.selected_ref().is_some_and(|r| !r.current)
        {
            // Back to "Current checkout" with a non-current plain ref picked:
            // drop the pick (we don't checkout the main folder) — the current
            // branch takes over.
            self.config.branch = None;
        }
        self.config.checkout = kind;
        if let Some(space) = self.state.read(cx).selected_space_row() {
            self.defaults.workspace_by_project.insert(
                zuse_protocol::view::project_key(space),
                if kind == CheckoutKind::NewWorktree {
                    zuse_protocol::presentation::WorkspaceMode::Worktree
                } else {
                    zuse_protocol::presentation::WorkspaceMode::Local
                },
            );
            self.save_defaults();
        }
        self.animate_close(cx);
        cx.notify();
    }

    fn pick_harness(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        if self.cloud_launch_frozen() {
            return;
        }
        if self.harness_locked(cx) {
            return;
        }
        self.linked_run = None;
        if self.is_settings_model() {
            self.config.harness = Some(harness);
            self.config.model = None;
            self.config.reasoning = None;
            self.ensure_models(harness, false, cx);
            self.active = self.selected_model_index(cx);
            cx.notify();
            return;
        }
        if self.is_automation() {
            if self.selection(cx).harness != Some(harness) {
                // The new agent starts on its own default model and effort.
                self.update_chat_config(cx, move |config| {
                    config.harness = harness;
                    config.model = None;
                    config.reasoning = None;
                    config.model_options.clear();
                });
            }
            self.model_scroll_base().set_offset(gpui::Point::default());
            self.ensure_models(harness, false, cx);
            self.active = self.selected_model_index(cx);
            cx.notify();
            return;
        }
        if self.edits_saved_choice(cx) && self.selection(cx).harness != Some(harness) {
            // Each conversation owns its provider and model settings.
            // Clear the old provider's traits before applying its replacement.
            let model = self.defaults.model_for(harness).map(|m| m.id.clone());
            let reasoning = self.defaults.reasoning_for(harness, model.as_deref());
            let options = model
                .as_deref()
                .and_then(|model| self.defaults.model_options_for(harness, model))
                .cloned()
                .unwrap_or_default();
            self.update_chat_config(cx, move |config| {
                config.harness = harness;
                config.model = model;
                config.reasoning = reasoning;
                config.model_options = options;
            });
        }
        if self.config.harness != Some(harness) {
            // The remembered model for this harness takes over via the
            // defaults fallback; a foreign pick must not linger.
            self.config.model = None;
            self.config.reasoning = None;
        }
        self.config.harness = Some(harness);
        if self.title.is_none() {
            self.defaults.remember_harness(harness);
            self.save_defaults();
        }
        self.model_scroll_base().set_offset(gpui::Point::default());
        self.ensure_models(harness, false, cx);
        // Re-anchor the keyboard highlight onto the new harness's selected row.
        self.active = self.selected_model_index(cx);
        cx.notify();
    }

    fn pick_model(&mut self, model_id: String, cx: &mut Context<Self>) {
        if self.cloud_launch_frozen() {
            return;
        }
        self.linked_run = None;
        self.setting_menu = None;
        if self.settings_model.defaults {
            self.choose_default_model(model_id, cx);
            return;
        }
        if self.title.is_some() {
            let settings = TitleSettings {
                harness: self.selection(cx).harness,
                model: (model_id != "default" && !model_id.trim().is_empty()).then_some(model_id),
                git_instructions: None,
            };
            self.title = Some(settings.clone());
            self.catalog_rev += 1;
            cx.emit(TitleModelPicked(settings));
            self.close(cx);
            return;
        }
        // The card stays open on a pick (user request): model and traits
        // share one popover now, and adjusting the tray right after choosing
        // a model is the expected flow. Esc, click-out, or the chip close it.
        if self.edits_saved_choice(cx) {
            // Existing chat: persist to the chat row (Mutate setChatConfig) —
            // survives restarts and syncs; next runs in this chat use it.
            self.update_chat_config(cx, move |config| config.model = Some(model_id));
        } else {
            // New chat: draft pick + sticky last-used memory for this harness.
            // Effort follows the model: its own remembered level, if any.
            let selection = self.selection(cx);
            let harness = selection.harness;
            if !self.cloud_models_active(cx) && !selection.local_agent_unverified() {
                self.config.revalidate_local_model = false;
            }
            self.config.harness = harness;
            self.config.model = Some(model_id.clone());
            self.config.reasoning = None;
            if let Some(harness) = harness {
                let label = self
                    .catalog(cx)
                    .models
                    .get(&harness)
                    .and_then(|l| l.ready())
                    .and_then(|models| models.iter().find(|m| m.id == model_id))
                    .map(|m| m.label.clone())
                    .unwrap_or_else(|| model_id.clone());
                self.defaults.remember_model(harness, model_id, label);
                self.save_defaults();
            }
        }
        cx.notify();
    }

    fn pick_reasoning(&mut self, level: ReasoningLevel, cx: &mut Context<Self>) {
        if self.cloud_launch_frozen() {
            return;
        }
        // Always a concrete selection (no toggle-back-to-default).
        if self.edits_saved_choice(cx) {
            self.update_chat_config(cx, move |config| config.reasoning = Some(level));
        } else {
            self.config.reasoning = Some(level);
            let selection = self.selection(cx);
            if let Some(harness) = selection.harness {
                let model = selection.model_id.map(str::to_owned);
                self.defaults
                    .remember_reasoning(harness, model.as_deref(), level);
            } else {
                self.defaults.reasoning = Some(level);
            }
            self.save_defaults();
        }
        cx.notify();
    }

    fn pick_option(
        &mut self,
        option_id: String,
        choice_id: String,
        default: bool,
        cx: &mut Context<Self>,
    ) {
        if self.cloud_launch_frozen() {
            return;
        }
        if self.edits_saved_choice(cx) {
            self.update_chat_config(cx, move |config| {
                if default {
                    config.model_options.remove(&option_id);
                } else {
                    config
                        .model_options
                        .insert(option_id, serde_json::Value::String(choice_id));
                }
            });
        } else {
            // New chat: the pick is the sticky memory for the catalog model
            // that offered it — never stored unvalidated.
            let selection = self.selection(cx);
            let offered_by = selection.harness.zip(
                selection
                    .model
                    .filter(|m| m.options.iter().any(|o| o.id == option_id))
                    .map(|m| m.id.clone()),
            );
            if let Some((harness, model)) = offered_by {
                let options = self.defaults.model_options_mut(harness, &model);
                if default {
                    options.remove(&option_id);
                } else {
                    options.insert(option_id, serde_json::Value::String(choice_id));
                }
                self.save_defaults();
            }
        }
        cx.notify();
    }

    /// Picks edit a saved choice — the selected chat's, or a bound cloud
    /// task's (which the run selection reads first) — rather than
    /// the new-chat draft.
    fn edits_saved_choice(&self, cx: &App) -> bool {
        self.state.read(cx).selected_chat.is_some()
            || self.cloud.task_binding.is_some()
            || self.is_automation()
    }

    /// Keep reasoning and options valid for whatever model `config` names —
    /// the same ladder resolution as the run selection's (model levels,
    /// else the provider's advertised ladder).
    fn clamp_to_catalog(&self, config: &mut ChatConfig, cx: &App) {
        let harness = if self.is_automation() {
            chat_provider(config)
        } else {
            config.harness
        };
        let Some(models) = self
            .catalog(cx)
            .models
            .get(&harness)
            .and_then(|l| l.ready())
        else {
            return;
        };
        let model = config
            .model
            .as_deref()
            .and_then(|id| resolve_model(harness, models, id));
        let mut ladder = model
            .map(|m| m.reasoning_levels.clone())
            .unwrap_or_default();
        if ladder.is_empty()
            && let Some(descriptor) = self
                .catalog(cx)
                .harnesses
                .ready()
                .and_then(|list| list.iter().find(|d| d.id == harness))
        {
            ladder = descriptor.reasoning_levels.clone();
        }
        if !ladder.is_empty() && (!self.is_automation() || config.reasoning.is_some()) {
            config.reasoning = clamp_reasoning(config.reasoning, &ladder);
        }
        // A model switch must not carry picks the new model doesn't offer
        // (e.g. a 1M context onto Haiku).
        if let Some(model) = model {
            let mut options = std::mem::take(&mut config.model_options);
            let connection = self
                .is_automation()
                .then(|| options.remove(zuse_providers::claude::CONNECTION_OPTION))
                .flatten();
            config.model_options = offered_options(model, options);
            if let Some(connection) = connection {
                config
                    .model_options
                    .insert(zuse_providers::claude::CONNECTION_OPTION.into(), connection);
            }
        }
    }

    /// Stage model, reasoning and option fields with the shared coordinator.
    /// Reasoning and options are clamped to the chosen model's catalog.
    fn update_chat_config(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ChatConfig)) {
        if let Some(mut choice) = self.automation.as_ref().map(|b| b.choice.clone()) {
            change(&mut choice);
            self.clamp_to_catalog(&mut choice, cx);
            self.pick_automation_choice(choice, cx);
            return;
        }
        if self.cloud.task_binding.is_some() {
            if let Some(mut choice) = self
                .cloud_settings()
                .or_else(|| self.resolved(cx).chat_config())
            {
                change(&mut choice);
                self.clamp_to_catalog(&mut choice, cx);
                self.pick_cloud_task_choice(choice, cx);
            }
            return;
        }
        if self.state.read(cx).selected_chat.is_none() {
            return;
        }
        let resolved = self.resolved(cx);
        let Some(mut config) = resolved.chat_config() else {
            return; // harness unknown (catalog + chat row both missing) — nothing safe to write
        };
        config.harness = entry(config.harness, &config.model_options);
        // Preserve fields the pickers don't own.
        if let Some(existing) = self
            .state
            .read(cx)
            .selected_chat_row()
            .and_then(|c| c.config.as_ref())
        {
            config.sandbox = existing.sandbox;
            config.plan = existing.plan;
        }
        let agent = config.harness;
        change(&mut config);
        let connection = zuse_providers::claude::connection_options(&config.model_options);
        self.clamp_to_catalog(&mut config, cx);
        config
            .model_options
            .remove(zuse_providers::claude::CONNECTION_OPTION);
        if config.harness == agent {
            config.model_options.remove(accounts::OPTION);
            config.model_options.extend(connection);
        }
        to_wire(&mut config.harness, &mut config.model_options);
        self.state.update(cx, |state, cx| {
            state.stage_chat_configuration(
                zuse_protocol::ChatConfigPatch::model(config.clone()),
                config,
                cx,
            );
        });
    }

    // ---- keyboard ----

    /// The harness descriptors the picker rail offers. A saved choice can
    /// still show its harness after it leaves the offered set. The mock
    /// stays visible in a dev session, and locked chats show their own agent.
    fn rail_descriptors(&self, cx: &App) -> Vec<HarnessDescriptor> {
        let Some(list) = self.catalog(cx).harnesses.ready() else {
            return Vec::new();
        };
        let mut descriptors = run_selection::offered(list, self.title.is_some());
        let effective = self.selection(cx).harness;
        if let Some(effective) = effective
            && (self.edits_saved_choice(cx)
                || self.is_settings_model()
                || effective == HarnessId::Mock)
            && !descriptors.iter().any(|d| d.id == effective)
            && let Some(descriptor) = list.iter().find(|d| d.id == effective && d.installed)
        {
            descriptors.insert(0, descriptor.clone());
        }
        if self.harness_locked(cx) {
            descriptors.retain(|d| Some(d.id) == effective);
        }
        // CLIProxyAPI is one more way to run Claude Code's models, so the
        // picker names it under Claude Code, right after Claude Code's own.
        if let Some(at) = descriptors
            .iter()
            .position(|d| d.id == HarnessId::ClaudeProxy)
        {
            let mut proxy = descriptors.remove(at);
            proxy.name = PROXY_ENTRY_NAME.into();
            let after = descriptors
                .iter()
                .position(|d| d.id == HarnessId::ClaudeCode)
                .map_or(at.min(descriptors.len()), |claude| claude + 1);
            descriptors.insert(after, proxy);
        }
        descriptors
    }

    /// The model rows the picker currently shows, flat and in render order —
    /// keyboard nav, ⌘N jumps, Enter and the render walk THE SAME list.
    ///
    /// A live search spans every ready harness (the sidebar hides and
    /// the query ignores it); otherwise the rail selection decides —
    /// favorites across harnesses, or the effective harness's list with its
    /// starred rows floated to the top. A locked chat
    /// restricts every view to its own harness.
    /// Cached [`Self::visible_model_rows`]: selection/highlight changes and
    /// re-renders share one flattened list until an input actually changes.
    fn model_rows(&self, cx: &App) -> std::sync::Arc<Vec<ModelRowData>> {
        let selection = self.selection(cx);
        let key = ModelRowsKey {
            cloud: self.cloud_models_active(cx),
            query: self.search.read(cx).text().trim().to_string(),
            rail: self.model_rail,
            scope: self.model_scope,
            account: self.model_account.clone(),
            maker: self.model_maker,
            effective: selection.harness,
            locked: self.harness_locked(cx),
            catalog_rev: self.catalog_rev,
            selected: selection.model_id.map(str::to_owned),
        };
        if let Some((cached_key, rows)) = self.model_rows_cache.borrow().as_ref()
            && *cached_key == key
        {
            return rows.clone();
        }
        let rows = self.visible_model_rows(cx);
        let rows = std::sync::Arc::new(if self.is_settings_model() {
            rows
        } else if self.compact_model_picker(cx) {
            // One copy of each model, on its provider's chosen way.
            self.rows_on_current_ways(rows, cx)
        } else {
            let starred = rows
                .iter()
                .take_while(|row| self.defaults.is_favorite(row.harness, &row.model.id))
                .count();
            let accounts = self.picker_accounts(cx);
            let mut favorites = accounts::expand_rows(rows[..starred].to_vec(), &accounts);
            favorites.extend(accounts::expand_rows(rows[starred..].to_vec(), &accounts));
            // An account's rail tab lists only that account's models.
            if let (Some(scope), Some(account)) = (self.model_scope, &self.model_account) {
                favorites
                    .retain(|row| row.harness != scope || row.account_id.as_ref() == Some(account));
            }
            favorites
        });
        *self.model_rows_cache.borrow_mut() = Some((key, rows.clone()));
        rows
    }

    fn visible_model_rows(&self, cx: &App) -> Vec<ModelRowData> {
        if self.compact_model_picker(cx) {
            return self.reference_model_rows(cx);
        }
        let effective = self.selection(cx).harness;
        let descriptors = self.rail_descriptors(cx);
        // Favorite lookups are per-row; the Vec scan made the flatten
        // O(models × favorites).
        let favorites: std::collections::HashSet<(HarnessId, &str)> = self
            .defaults
            .favorites
            .iter()
            .map(|f| (f.harness, f.model.as_str()))
            .collect();
        let query = self.search.read(cx).text().trim().to_string();
        let mut rows = scoped_model_rows(
            &query,
            self.model_rail,
            effective,
            &descriptors,
            |harness| {
                self.catalog(cx)
                    .models
                    .get(&harness)
                    .and_then(|l| l.ready())
                    .map(|models| models.as_slice())
            },
            |harness, model| favorites.contains(&(harness, model)),
        );
        // This row belongs only to the current selection. It is never merged
        // into the fresh catalog or made available as a new choice elsewhere.
        if self.model_rail == ModelRail::Harness
            && let Some(harness) = effective
            && let Some(id) = self.selection(cx).model_id
            && self
                .catalog(cx)
                .models
                .get(&harness)
                .and_then(Loadable::ready)
                .is_some_and(|models| !models.iter().any(|m| m.id == id))
            && let Some(descriptor) = descriptors.iter().find(|d| d.id == harness)
        {
            let label = self.selection(cx).label().unwrap_or_else(|| id.to_owned());
            let query = query.to_lowercase();
            if query.is_empty()
                || id.to_lowercase().contains(&query)
                || label.to_lowercase().contains(&query)
            {
                rows.insert(
                    0,
                    ModelRowData {
                        account_id: None,
                        harness,
                        harness_name: descriptor.name.clone().into(),
                        selected_only: true,
                        ambiguous: false,
                        model: Model {
                            id: id.into(),
                            label,
                            description: Some(
                                "Selected in this chat; absent from the current model list".into(),
                            ),
                            reasoning_levels: vec![],
                            options: vec![],
                            unlimited: false,
                        },
                    },
                );
            }
        }
        mark_ambiguous(&mut rows);
        rows
    }

    /// The row the keyboard-nav highlight starts on: the resolved selected
    /// model's index in the VISIBLE rows (the favorites/search views may not
    /// contain it — then 0), 0 while the list is loading.
    fn selected_model_index(&self, cx: &App) -> usize {
        self.selected_model(cx).unwrap_or(0)
    }

    fn selected_model(&self, cx: &App) -> Option<usize> {
        let selection = self.selection(cx);
        self.model_rows(cx)
            .iter()
            .position(|row| self.row_matches_selection(row, &selection, cx))
    }

    fn highlighted_model(&self, cx: &App) -> Option<ModelRowData> {
        if self.open_kind() != Some(PickerKind::HarnessModel) {
            return None;
        }
        self.model_rows(cx).get(self.active).cloned()
    }

    fn restore_model_highlight(&mut self, previous: Option<ModelRowData>, cx: &App) {
        if self.open_kind() != Some(PickerKind::HarnessModel) {
            return;
        }
        self.active = previous
            .and_then(|previous| {
                self.model_rows(cx)
                    .iter()
                    .position(|row| row.same_choice(&previous))
            })
            .unwrap_or_else(|| self.selected_model_index(cx));
        if self.compact_keyboard && self.compact_model_picker(cx) {
            self.scroll_reference_row(self.active, cx);
        }
    }

    /// The picker's visible row count (keyboard nav bounds).
    fn model_rows_len(&self, cx: &App) -> usize {
        self.model_rows(cx).len()
    }

    /// Enter on the harness/model popover: pick the highlighted model.
    fn activate_model_row(&mut self, cx: &mut Context<Self>) {
        if self.setting_menu.is_some() {
            self.activate_setting_choice(cx);
        } else if self.compact_model_picker(cx) && self.compact_model_list {
            self.activate_model_index(self.active, cx);
        } else if let Some(index) = self.active.checked_sub(self.model_rows_len(cx)) {
            if let Some(group) = self.setting_groups(cx).get(index).cloned() {
                if is_toggle(&group) {
                    self.toggle_tray_option(group, cx);
                } else {
                    self.open_setting(SettingScope::Tray, group.id.clone(), cx);
                }
            }
        } else {
            self.activate_model_index(self.active, cx);
        }
    }

    /// Pick the visible row at `ix` — a foreign-harness row (favorites /
    /// search) switches the harness first, exactly like clicking its rail
    /// icon and then the model.
    /// All row and detail controls select through the same billing transition.
    /// A credits model your own account also runs is asked about first.
    fn pick_model_row(&mut self, row: &ModelRowData, cx: &mut Context<Self>) -> bool {
        if self.asks_before_credits(row, cx) {
            return false;
        }
        // An Unlimited row spends no credits, so it says nothing.
        let starts_billing = own_copy::spends_credits(&row.model)
            && !self.selection(cx).model_id.is_some_and(is_billed_by_zuse);
        let taken = self.take_model_row(row, cx);
        if taken && starts_billing {
            crate::toast::info(cx, BILLED_BY_ZUSE_NOTICE);
        }
        taken
    }

    fn take_model_row(&mut self, row: &ModelRowData, cx: &mut Context<Self>) -> bool {
        if self.selection(cx).harness != Some(row.harness) {
            if self.harness_locked(cx) {
                return false;
            }
            self.pick_harness(row.harness, cx);
        }
        self.pick_row_account(row, cx);
        self.pick_model(row.model.id.clone(), cx);
        true
    }

    fn activate_model_index(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.is_settings_model() && (!self.is_open() || self.settings_model.pending.is_some()) {
            return;
        }
        let Some(row) = self.model_rows(cx).get(ix).cloned() else {
            return;
        };
        if row.selected_only {
            return;
        }
        if !self.pick_model_row(&row, cx) {
            return;
        }
        if self.compact_model_picker(cx) {
            self.compact_model_list = true;
            self.focus_on_mount = false;
            self.close(cx);
        }
    }

    /// Star/unstar a model and persist it with the sticky defaults.
    fn toggle_model_favorite(&mut self, harness: HarnessId, model: &str, cx: &mut Context<Self>) {
        self.reload_defaults();
        let keyboard_row = (self.compact_model_picker(cx) && self.compact_keyboard)
            .then(|| self.model_rows(cx).get(self.active).cloned())
            .flatten();
        self.defaults.toggle_favorite(harness, model);
        self.persist_defaults();
        self.catalog_rev += 1;
        // Pointer interactions retain the selected-row highlight after sorting.
        self.active = self.selected_model_index(cx);
        // Keyboard focus follows identity, independently of selection styling.
        if let Some(row) = keyboard_row {
            self.active = self
                .model_rows(cx)
                .iter()
                .position(|candidate| {
                    candidate.harness == row.harness
                        && candidate.model.id == row.model.id
                        && candidate.account_id == row.account_id
                })
                .unwrap_or(self.active);
            self.scroll_to_model_row(self.active, gpui::ScrollStrategy::Nearest, cx);
        }
        cx.notify();
    }

    fn filtered_ref_rows(&self, cx: &App) -> Vec<RepoRef> {
        let Some(refs) = self.refs.ready() else {
            return Vec::new();
        };
        let names: Vec<String> = refs.iter().map(|r| r.name.clone()).collect();
        let query = self.search.read(cx).text().to_string();
        popover::filter_indices(&query, &names)
            .into_iter()
            .map(|ix| refs[ix].clone())
            .collect()
    }

    // ---- checkout resolution ----

    /// Index of the highlighted-by-default row in the (filtered) ref list:
    /// the session's branch on an existing chat, the draft pick on a new one,
    /// else the default base for a new worktree or the current local branch.
    /// Capped to the displayed window.
    fn selected_ref_index(&self, cx: &App) -> usize {
        let rows = self.filtered_ref_rows(cx);
        let selected = self
            .state
            .read(cx)
            .selected_chat_row()
            .and_then(|c| c.branch.clone())
            .or_else(|| self.config.branch.clone());
        let index = match selected {
            Some(name) => rows.iter().position(|r| r.name == name).unwrap_or(0),
            None => self
                .selected_ref()
                .and_then(|selected| rows.iter().position(|r| r.name == selected.name))
                .unwrap_or(0),
        };
        index.min(MAX_REF_ROWS.saturating_sub(1))
    }

    /// The explicit pick, else the first (default) base for new worktrees or
    /// the current branch for local mode.
    fn selected_ref(&self) -> Option<&RepoRef> {
        let refs = self.refs.ready()?;
        match self.config.branch.as_deref() {
            Some(name) => refs.iter().find(|r| r.name == name),
            None if self.config.checkout == CheckoutKind::NewWorktree => refs.first(),
            None => refs.iter().find(|r| r.current),
        }
    }

    /// The explicit pick or the mode's default ref name, for display.
    fn effective_ref_name(&self) -> Option<String> {
        self.config
            .branch
            .clone()
            .or_else(|| self.selected_ref().map(|r| r.name.clone()))
    }

    /// The existing worktree the picked ref is materialized in, if any.
    fn selected_ref_worktree(&self) -> Option<String> {
        self.selected_ref().and_then(|r| r.worktree_path.clone())
    }

    /// The resolved on-send checkout action for a new session.
    pub fn checkout_plan(&self, cx: &App) -> CheckoutPlan {
        if self.creation_source_target(cx).is_some() {
            if let Some(zuse_protocol::creation_source::Resolution::Checkout { outcome, .. }) =
                self.source_picker.read(cx).selection()
            {
                return CheckoutPlan::ReuseWorktree {
                    path: outcome.worktree.path.clone(),
                    branch: outcome.worktree.branch.clone(),
                };
            }
        }
        match self.config.checkout {
            CheckoutKind::NewWorktree => CheckoutPlan::NewWorktree {
                // None stays implicit so the engine resolves the remote default,
                // even if refs have not loaded yet.
                base: self.config.branch.clone(),
            },
            CheckoutKind::Local => match self.selected_ref_worktree() {
                Some(path) => CheckoutPlan::ReuseWorktree {
                    path,
                    branch: self.effective_ref_name().unwrap_or_default(),
                },
                None => CheckoutPlan::CurrentCheckout {
                    branch: self.effective_ref_name(),
                },
            },
        }
    }

    /// Workspace mode is independent of the selected base branch.
    fn checkout_label(&self) -> &'static str {
        match self.config.checkout {
            CheckoutKind::NewWorktree => "Worktree",
            CheckoutKind::Local => "Local",
        }
    }

    // ---- the project picker (new-session canvas) ----

    /// The picker's project rows: one per project across every device —
    /// clones and worktrees sharing a repository identity are one row, named
    /// for their representative. The device chip then picks which checkout.
    fn project_rows(&self, cx: &App) -> Vec<ProjectRow> {
        let state = self.state.read(cx);
        let labels = state.project_labels(self.cloud_project_list());
        let mut rows: Vec<ProjectRow> = Vec::new();
        for space in &state.spaces {
            let key = zuse_protocol::view::project_key(space);
            if rows.iter().any(|row| row.key == key) {
                continue;
            }
            let name =
                labels.local.get(&key).cloned().unwrap_or_else(|| {
                    state.representative_space(space).display_name().to_string()
                });
            rows.push(ProjectRow { key, name });
        }
        // Projects only another computer holds, merged by repository: picking
        // one runs the chat there.
        let here: std::collections::HashSet<String> = state
            .spaces
            .iter()
            .map(crate::shell::shared_project_key)
            .collect();
        let local = state.local_device_id.as_deref();
        for computer in &self.computers {
            if local == Some(computer.device_id.as_str()) {
                continue;
            }
            for (project, name) in &computer.project_names {
                let key = elsewhere_project_key(project);
                if here.contains(project) || rows.iter().any(|row| row.key == key) {
                    continue;
                }
                rows.push(ProjectRow {
                    key,
                    name: name.clone(),
                });
            }
        }
        rows.sort_by_key(|row| (row.name.to_lowercase(), row.key.clone()));
        rows
    }

    /// [`Self::project_rows`] matching the search query, ranked
    /// (`popover::filter_indices`).
    fn filtered_project_rows(&self, cx: &App) -> Vec<ProjectRow> {
        let query = self.search.read(cx).text().to_string();
        let rows = self.project_rows(cx);
        let names: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
        popover::filter_indices(&query, &names)
            .into_iter()
            .map(|ix| rows[ix].clone())
            .collect()
    }

    /// Current project row on an unsearched open, or the final opt-out row.
    /// An implicit empty selection has no highlight until the user navigates.
    fn selected_space_menu_index(&self, cx: &App) -> usize {
        let state = self.state.read(cx);
        if let Some(project) = &state.cloud_project {
            let Some(id) = project["projectId"].as_str() else {
                return NO_ACTIVE_ROW;
            };
            if let Some(index) = self
                .filtered_cloud_projects(cx)
                .iter()
                .position(|row| row["projectId"].as_str() == Some(id))
            {
                return self.filtered_project_rows(cx).len() + index + 1;
            }
            // A linked repository is its local project's row.
            if state.selected_space_row().is_none() {
                return NO_ACTIVE_ROW;
            }
        }
        if state.no_project {
            0
        } else {
            // The missing-selection sentinel is not a project row ordinal.
            self.selected_project_index(cx)
                .checked_add(1)
                .unwrap_or(NO_ACTIVE_ROW)
        }
    }

    fn selected_project_index(&self, cx: &App) -> usize {
        if self.state.read(cx).no_project {
            return self.project_rows(cx).len();
        }
        let selected = self
            .state
            .read(cx)
            .selected_space_row()
            .map(zuse_protocol::view::project_key);
        selected
            .and_then(|key| self.project_rows(cx).iter().position(|row| row.key == key))
            .unwrap_or(NO_ACTIVE_ROW)
    }

    /// Pick a project, keeping the device when it has a checkout of it:
    /// the current checkout, else one on the current device, else this
    /// device's, else the first.
    fn pick_project(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(project) = key.strip_prefix(ELSEWHERE_PROJECT) {
            self.pick_project_elsewhere(project.to_owned(), cx);
            return;
        }
        let space_id = {
            let state = self.state.read(cx);
            let Some(member) = state
                .spaces
                .iter()
                .find(|s| zuse_protocol::view::project_key(s) == key)
            else {
                return;
            };
            let members = state.project_members(member);
            let selected = state.selected_space_row().map(|s| s.id.clone());
            let device = state.effective_device_id();
            members
                .iter()
                .find(|s| selected.as_deref() == Some(s.id.as_str()))
                .or_else(|| {
                    members
                        .iter()
                        .find(|s| device.as_deref() == Some(s.device_id.as_str()))
                })
                .or(members.first())
                .map(|s| s.id.clone())
        };
        if let Some(space_id) = space_id {
            self.pick_space(space_id, cx);
        }
    }

    /// A project only other computers hold: the new chat goes to the one
    /// last used for it if it holds it, else one that is online, else the
    /// first.
    fn pick_project_elsewhere(&mut self, project: String, cx: &mut Context<Self>) {
        let local = self.state.read(cx).local_device_id.clone();
        let holders: Vec<&ComputerChoice> = self
            .computers
            .iter()
            .filter(|computer| local.as_deref() != Some(computer.device_id.as_str()))
            .filter(|computer| computer.projects.contains(&project))
            .collect();
        let Some(computer) = holders
            .iter()
            .find(|computer| computer.online)
            .or(holders.first())
            .map(|computer| computer.key.clone())
        else {
            return;
        };
        self.close(cx);
        cx.emit(ComputerPicked(computer, ComputerProject::Shared(project)));
    }

    /// Re-home the canvas onto another project. The state observer does the
    /// heavy lifting: branch draft, ref cache, and the per-device
    /// harness/model catalogs all invalidate on the project change.
    fn pick_space(&mut self, space_id: String, cx: &mut Context<Self>) {
        self.apply_canvas_project(Some(space_id), None, cx);
        // The project's chats run where it was last used, even offline.
        if let Some(computer) = self.default_computer_elsewhere(cx) {
            cx.emit(ComputerPicked(computer, self.computer_project(cx)));
        }
    }

    fn pick_no_project(&mut self, cx: &mut Context<Self>) {
        self.apply_canvas_project(None, None, cx);
    }

    pub(crate) fn apply_canvas_project(
        &mut self,
        space: Option<String>,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.leave_cloud(cx);
        self.state.update(cx, |s, cx| {
            // A late chats frame must keep the explicit new-chat target.
            s.auto_selected = true;
            s.select_space(space, cx);
            if let Some(device) = device {
                s.select_device(device, cx);
            }
        });
        self.remember_target(cx);
        self.close(cx);
    }

    fn target_repository(&self, cx: &App) -> Option<crate::state::MissingRepository> {
        use crate::state::MissingRepository;
        let state = self.state.read(cx);
        if let Some(project) = &state.cloud_project {
            return MissingRepository::new(
                project["repositoryIdentity"].as_str()?,
                project["repositoryUrl"].as_str(),
            );
        }
        if let Some(repository) = &state.missing_repository {
            return Some(repository.clone());
        }
        let space = state.selected_space_row()?;
        let endpoint = state
            .selected_project_creation()
            .and_then(|op| match &op.request.source {
                zuse_protocol::project_creation::ProjectSource::Clone { url }
                    if op.id == space.id =>
                {
                    Some(url.as_str())
                }
                _ => None,
            });
        MissingRepository::new(space.remote_repository.as_deref()?, endpoint)
    }

    fn pick_repository(
        &mut self,
        repository: crate::state::MissingRepository,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        if let Some(space) = device.as_deref().and_then(|id| {
            zuse_protocol::presentation::repository_checkout(&state.spaces, id, &repository.key)
        }) {
            self.apply_canvas_project(Some(space.id.clone()), device, cx);
            return;
        }
        self.leave_cloud(cx);
        self.state.update(cx, |state, cx| {
            state.auto_selected = true;
            state.select_space(None, cx);
            state.selected_device = device;
            state.missing_repository = Some(repository);
        });
        self.close(cx);
    }

    fn pick_device(&mut self, device_id: String, cx: &mut Context<Self>) {
        if let Some(repository) = self.target_repository(cx) {
            self.pick_repository(repository, Some(device_id), cx);
            return;
        }
        if self.state.read(cx).cloud_project.is_some() {
            self.apply_canvas_project(None, Some(device_id), cx);
            return;
        }
        self.leave_cloud(cx);
        self.state.update(cx, |s, cx| {
            s.auto_selected = true;
            s.select_device(device_id, cx);
        });
        self.remember_target(cx);
        self.close(cx);
    }

    /// Persist the device/project picks — the "last selected" defaults the
    /// next boot's canvas restores.
    fn remember_target(&mut self, cx: &App) {
        // Device and project ids name this computer's devices and projects;
        // picks on another computer's view are not saved over them.
        if !crate::computers::is_this_computer(self.state.entity_id(), cx) {
            return;
        }
        {
            let state = self.state.read(cx);
            self.defaults.device = state
                .selected_device
                .clone()
                .or_else(|| state.local_device_id.clone());
            self.defaults.project = state.selected_space.clone();
            self.defaults.no_project = state.no_project;
        }
        // A project or device pick heads the chat to a computer.
        self.defaults.destination = Some(NewChatDestination::Computer);
        if let Some(dir) = &self.data_dir {
            if let Err(err) = self.defaults.save(dir) {
                tracing::warn!(error = %err, "composer-defaults save failed");
            }
        }
    }

    /// The selected project's repository identity, matched across computers.
    fn selected_project_key(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        if state.cloud_project.is_some() {
            return None;
        }
        state
            .selected_space_row()
            .map(crate::shell::shared_project_key)
    }

    /// The computers a new chat for the selected project can run on, this
    /// computer first (see [`crate::computers::run_on`]).
    pub(crate) fn run_on_candidates(&self, cx: &App) -> Vec<crate::computers::run_on::Candidate> {
        use crate::computers::run_on::Candidate;
        let state = self.state.read(cx);
        let now = chrono::Utc::now();
        let mut candidates = self
            .device_rows(cx)
            .into_iter()
            .map(|row| {
                let computer = self.computers.iter().find(|c| c.device_id == row.device_id);
                Candidate {
                    key: row
                        .computer
                        .clone()
                        .unwrap_or_else(|| row.device_id.clone()),
                    device: Some(row.device_id.clone()),
                    online: computer.map_or_else(
                        || {
                            state.local_device_id.as_deref() == Some(row.device_id.as_str())
                                && !state.computer_offline()
                                || state.device_online(&row.device_id, now)
                        },
                        |c| c.online,
                    ),
                    often_offline: computer.is_some_and(|c| c.often_offline),
                }
            })
            .collect::<Vec<_>>();
        // This computer first.
        let local = state.local_device_id.clone();
        candidates.sort_by_key(|candidate| candidate.device != local);
        candidates
    }

    /// The selected project is on one computer only: nothing to choose.
    fn project_on_one_computer(&self, cx: &App) -> bool {
        self.selected_project_key(cx).is_some() && self.device_rows(cx).len() <= 1
    }

    /// The computer (device id) last used for `space`'s project.
    pub(crate) fn last_computer_for(&self, space: &Space) -> Option<String> {
        let saved = &self.defaults.computer_by_project;
        saved
            .get(&crate::shell::shared_project_key(space))
            .or_else(|| saved.get(&zuse_protocol::view::legacy_project_key(space)?))
            .cloned()
    }

    /// The computer last used for the selected project, by device id.
    fn last_computer_for_project(&self, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        if state.cloud_project.is_some() {
            return None;
        }
        self.last_computer_for(state.selected_space_row()?)
    }

    /// Remember `device` as the computer last used for the selected project.
    fn remember_project_computer(&mut self, device: String, cx: &App) {
        let Some(project) = self.selected_project_key(cx) else {
            return;
        };
        if self.defaults.computer_by_project.get(&project) == Some(&device) {
            return;
        }
        // Other windows' pickers write this file too: start from what it holds.
        self.reload_defaults();
        self.defaults.computer_by_project.insert(project, device);
        self.save_defaults();
    }

    /// The selected project's default computer, when it is another computer
    /// than the one this picker's canvas is on. The caller moves the canvas
    /// there; an offline default stays the default.
    pub(crate) fn default_computer_elsewhere(&self, cx: &App) -> Option<String> {
        // Without a remembered computer the project stays where it was picked.
        let last = self.last_computer_for_project(cx)?;
        let last = Some(last);
        let run_on =
            crate::computers::run_on::default_for(&self.run_on_candidates(cx), last.as_deref())?;
        let here = self.state.read(cx).effective_device_id();
        let computer = self
            .computers
            .iter()
            .find(|c| c.key == run_on.key || c.device_id == run_on.key)?;
        (here.as_deref() != Some(computer.device_id.as_str())
            && self.state.read(cx).local_device_id.as_deref() != Some(computer.device_id.as_str()))
        .then(|| computer.key.clone())
    }

    /// Every known computer, keeping a matching project checkout when present.
    fn device_rows(&self, cx: &App) -> Vec<DeviceRow> {
        let mut rows = self.engine_device_rows(cx);
        let local = self.state.read(cx).local_device_id.as_deref();
        let project = self.selected_project_key(cx);
        for computer in &self.computers {
            // For a project, only the computers holding it can take the chat.
            if local != Some(computer.device_id.as_str())
                && project
                    .as_ref()
                    .is_some_and(|project| !computer.projects.contains(project))
            {
                continue;
            }
            if local == Some(computer.device_id.as_str()) {
                if !rows.iter().any(|row| row.device_id == computer.device_id) {
                    rows.push(DeviceRow {
                        device_id: computer.device_id.clone(),
                        name: computer.label.clone(),
                        space: None,
                        computer: None,
                    });
                }
                continue;
            }
            // The authenticated connection owns execution even when this
            // engine also has synced metadata for the same device.
            rows.retain(|row| row.device_id != computer.device_id);
            rows.push(DeviceRow {
                device_id: computer.device_id.clone(),
                name: computer.label.clone(),
                space: None,
                computer: Some(computer.key.clone()),
            });
        }
        rows
    }

    fn engine_device_rows(&self, cx: &App) -> Vec<DeviceRow> {
        let state = self.state.read(cx);
        let local = state.local_device_id.clone();
        let device_name = |id: &str| {
            state
                .device_name(id)
                .unwrap_or("Unknown device")
                .to_string()
        };
        let mut rows = if let Some(space) = state.selected_space_row() {
            let mut rows: Vec<DeviceRow> = Vec::new();
            for member in state.project_members(space) {
                if let Some(row) = rows
                    .iter_mut()
                    .find(|row| row.device_id == member.device_id)
                {
                    if member.id == space.id {
                        row.space = Some(member.clone());
                    }
                    continue;
                }
                rows.push(DeviceRow {
                    device_id: member.device_id.clone(),
                    name: device_name(&member.device_id),
                    space: Some(member.clone()),
                    computer: None,
                });
            }
            rows
        } else {
            Vec::new()
        };
        let mut devices: Vec<&zuse_protocol::Device> = state.devices.iter().collect();
        devices.sort_by_key(|d| {
            (
                local.as_deref() != Some(d.id.as_str()),
                d.name.to_lowercase(),
                d.id.clone(),
            )
        });
        for device in devices {
            if rows.iter().any(|row| row.device_id == device.id) {
                continue;
            }
            rows.push(DeviceRow {
                device_id: device.id.clone(),
                name: device.name.clone(),
                space: None,
                computer: None,
            });
        }
        rows
    }

    /// [`Self::device_rows`] filtered by the search box (same ranked
    /// substring match as the project rows).
    fn filtered_device_rows(&self, cx: &App) -> Vec<DeviceRow> {
        let query = self.search.read(cx).text().to_string();
        let rows = self.device_rows(cx);
        let names: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
        popover::filter_indices(&query, &names)
            .into_iter()
            .map(|ix| rows[ix].clone())
            .collect()
    }

    fn selected_device_index(&self, cx: &App) -> usize {
        // On Cloud the highlight starts on the Cloud row, after the devices.
        if self.state.read(cx).cloud_project.is_some() {
            return self.device_rows(cx).len();
        }
        let (selected, effective) = {
            let state = self.state.read(cx);
            (
                state.selected_space_row().map(|s| s.id.clone()),
                state.effective_device_id(),
            )
        };
        self.device_rows(cx)
            .iter()
            .position(|row| match &row.space {
                Some(space) => selected.as_deref() == Some(space.id.as_str()),
                None => effective.as_deref() == Some(row.device_id.as_str()),
            })
            .unwrap_or(0)
    }

    /// A device row picks the project's checkout there, or — without a
    /// project — the device itself.
    fn pick_device_row(&mut self, row: DeviceRow, cx: &mut Context<Self>) {
        self.remember_project_computer(row.device_id.clone(), cx);
        if let Some(computer) = row.computer {
            self.dismiss(cx);
            cx.emit(ComputerPicked(computer, self.computer_project(cx)));
            return;
        }
        // Cloud may still have a different local project underneath it.
        if self.state.read(cx).cloud_project.is_some() {
            self.pick_device(row.device_id, cx);
            return;
        }
        match row.space {
            Some(space) => self.pick_space(space.id, cx),
            None => self.pick_device(row.device_id, cx),
        }
    }

    /// Known computers, followed by the prepared Cloud destination.
    fn render_device_popover(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let rows = self.filtered_device_rows(cx);
        let computer_count = rows.len();
        let state = self.state.read(cx);
        let selected_space = state.selected_space_row().map(|s| s.id.clone());
        let effective = state.effective_device_id();
        let cloud = state.cloud_project.is_some();
        let mut body = div().flex().flex_col();
        for (i, row) in rows.into_iter().enumerate() {
            let selected = !cloud
                && match &row.space {
                    Some(space) => selected_space.as_deref() == Some(&space.id),
                    None => effective.as_deref() == Some(&row.device_id),
                };
            let online = self
                .computers
                .iter()
                .find(|c| c.device_id == row.device_id)
                .map_or_else(
                    || state.device_online(&row.device_id, chrono::Utc::now()),
                    |c| c.online,
                );
            let label = self.computer_label(&row.device_id, &row.name, cx);
            body = body.child(
                zuse_viewport::creation_style::option(
                    ("device-row", i),
                    label,
                    "monitor",
                    selected,
                )
                .debug_selector({
                    let id = row.device_id.clone();
                    move || format!("creation-computer-{id}")
                })
                .when(self.active == i, |v| v.bg(theme.element_hover))
                .when(!online, |v| {
                    v.child(zuse_viewport::creation_style::meta("Offline"))
                })
                .child(zuse_viewport::creation_style::selection(selected))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_device_row(row.clone(), cx))),
            );
        }
        body.child(self.cloud_rows(computer_count, cx))
            .into_any_element()
    }

    /// The project popover: search + one row per project across devices
    /// (check on the current pick), then "New project" and the opt-out rows.
    /// No per-row `@ device` tag — the device chip next door picks the host.
    fn render_space_popover(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let cloud_rows = self.cloud_project_rows(cx);
        let rows = self.filtered_project_rows(cx);
        let has_cloud = !self.filtered_cloud_projects(cx).is_empty();
        let state = self.state.read(cx);
        let selected = state
            .cloud_project
            .is_none()
            .then(|| {
                state
                    .selected_space_row()
                    .map(zuse_protocol::view::project_key)
            })
            .flatten();
        let no_project =
            state.no_project && state.cloud_project.is_none() && state.missing_repository.is_none();
        let mut choices = div()
            .id("creation-native-projects")
            .max_h(px(240.))
            .gap(px(1.))
            .overflow_y_scroll()
            .track_scroll(&self.menu_scroll)
            .flex()
            .flex_col()
            .child(
                zuse_viewport::creation_style::option("project-none", "No project", "", no_project)
                    .h(px(32.))
                    .when(self.active == 0, |v| v.bg(theme.element_hover))
                    .child(zuse_viewport::creation_style::selection(no_project))
                    .on_click(cx.listener(|this, _, _, cx| this.pick_no_project(cx))),
            );
        if rows.is_empty() && !has_cloud {
            choices = choices.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(if self.search.read(cx).text().is_empty() {
                        crate::localization::text("chat-chat_landing_no_projects_yet", cx)
                    } else {
                        ("No projects match.").to_string()
                    }),
            );
        }
        for (i, row) in rows.into_iter().enumerate() {
            let selected = selected.as_deref() == Some(row.key.as_str());
            choices = choices.child(
                zuse_viewport::creation_style::option(
                    ("space-row", i),
                    row.name,
                    "folder",
                    selected,
                )
                .h(px(32.))
                .when(self.active == i + 1, |v| v.bg(theme.element_hover))
                .child(zuse_viewport::creation_style::selection(selected))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.pick_project(row.key.clone(), cx)),
                ),
            );
        }
        choices = choices.child(cloud_rows);
        div()
            .flex()
            .flex_col()
            .child(
                div().pb(px(6.)).child(
                    div()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(8.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg)
                        .child(
                            crate::icons::icon(crate::icons::MAGNIFER)
                                .size(px(14.))
                                .text_color(theme.text_muted),
                        )
                        .child(div().flex_1().min_w_0().child(self.search.clone())),
                ),
            )
            .child(choices)
            .child(zuse_viewport::creation_style::separator())
            .child(
                zuse_viewport::creation_style::option(
                    "project-new",
                    "Add new project…",
                    "plus",
                    false,
                )
                .h(px(32.))
                .role(gpui::Role::Button)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.dismiss(cx);
                    window.dispatch_action(Box::new(crate::shell::AddSpacePalette), cx);
                })),
            )
            .into_any_element()
    }
    fn on_search_submit(&mut self, cx: &mut Context<Self>) {
        if self.open_kind() == Some(PickerKind::Branch)
            && let Some(row) = self.filtered_ref_rows(cx).into_iter().nth(self.active)
        {
            self.pick_ref(row, cx);
        }
        if self.open_kind() == Some(PickerKind::Space) {
            let rows = self.filtered_project_rows(cx);
            if self.active == 0 {
                self.pick_no_project(cx);
            } else if let Some(row) = rows.get(self.active - 1) {
                self.pick_project(row.key.clone(), cx);
            } else {
                self.select_cloud_index(self.active - 1 - rows.len(), cx);
            }
        }
        if self.open_kind() == Some(PickerKind::Device) {
            let rows = self.filtered_device_rows(cx);
            if let Some(row) = rows.get(self.active).cloned() {
                self.pick_device_row(row, cx);
            } else if self.active == rows.len() {
                self.select_cloud_destination(cx);
            }
        }
        // Palette-search Enter submits the highlighted model or setting.
        if self.open_kind() == Some(PickerKind::HarnessModel) {
            self.activate_model_row(cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_setting_hover();
        // The frame stays mounted (and possibly focused) through the exit
        // animation — keys must not drive a dying popover.
        if !self.open.is_open() {
            return;
        }
        if self.open_kind() == Some(PickerKind::Checkout) {
            match event.keystroke.key.as_str() {
                "home" | "end" => {
                    self.workspace_keyboard = true;
                    self.active = usize::from(event.keystroke.key == "end");
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "up" | "down" => self.workspace_keyboard = true,
                _ => {}
            }
        }
        if self.open_kind() == Some(PickerKind::HarnessModel) && self.compact_model_picker(cx) {
            // Escape only steps back a page or closes a submenu: it should
            // not light focus rings on the controls it returns to. The next
            // navigation key brings them back.
            self.model_menu.hover.reset();
            self.compact_keyboard = event.keystroke.key != "escape";
            if self.compact_model_list
                && event.keystroke.modifiers.platform
                && event.keystroke.modifiers.shift
                && event.keystroke.key.eq_ignore_ascii_case("f")
            {
                if let Some(row) = self.model_rows(cx).get(self.active).cloned() {
                    self.toggle_model_favorite(row.harness, &row.model.id, cx);
                }
                cx.stop_propagation();
                return;
            }
        }
        if self.credit_check_key(event.keystroke.key.as_str(), cx) {
            cx.stop_propagation();
            return;
        }
        if self.setting_menu.is_some() {
            match event.keystroke.key.as_str() {
                "escape" | "left" => {
                    self.setting_menu = None;
                    self.setting_bounds = None;
                }
                "up" | "down" => {
                    let count = self
                        .scope_groups(self.setting_scope, cx)
                        .into_iter()
                        .find(|g| Some(&g.id) == self.setting_menu.as_ref())
                        .map(|g| g.choices.len())
                        .unwrap_or(0);
                    self.setting_active = popover::menu_step(
                        Some(self.setting_active),
                        count,
                        if event.keystroke.key == "up" { -1 } else { 1 },
                    )
                    .unwrap_or(0);
                    self.setting_scroll.scroll_to_item(self.setting_active);
                }
                "enter" => self.activate_setting_choice(cx),
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.open_kind() == Some(PickerKind::HarnessModel) && self.compact_model_picker(cx) {
            if !self.compact_model_list {
                self.compact_panel_key(event, cx);
                return;
            }
            if event.keystroke.key == "escape" {
                self.close(cx);
                cx.stop_propagation();
                return;
            }
            let search = self.search.read(cx).focus_handle(cx);
            if !search.is_focused(window) {
                let modifiers = &event.keystroke.modifiers;
                // Typing anywhere in the menu searches.
                if !modifiers.platform
                    && !modifiers.control
                    && !modifiers.alt
                    && let Some(text) = event
                        .keystroke
                        .key_char
                        .as_deref()
                        .filter(|text| text.chars().all(|c| !c.is_control()) && *text != " ")
                {
                    let query = format!("{}{text}", self.search.read(cx).text());
                    self.search
                        .update(cx, |input, cx| input.set_text(query, cx));
                    window.focus(&search, cx);
                    cx.stop_propagation();
                    return;
                }
                // Left and Right step the highlighted model's reasoning.
                if matches!(event.keystroke.key.as_str(), "left" | "right")
                    && !modifiers.modified()
                    && let Some(detail) = self.model_detail(cx)
                    && let Some(effort) = detail.effort
                {
                    let last = effort.labels.len().saturating_sub(1);
                    let index = if event.keystroke.key == "left" {
                        effort.selected.saturating_sub(1)
                    } else {
                        (effort.selected + 1).min(last)
                    };
                    let row = detail.row;
                    self.set_detail_effort(row.harness, &row.model.id, index, cx);
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if event.keystroke.key == "right"
            && !self.compact_model_picker(cx)
            && self.open_kind() == Some(PickerKind::HarnessModel)
            && self.active >= self.model_rows_len(cx)
        {
            self.activate_model_row(cx);
            cx.stop_propagation();
            return;
        }
        // ⌘1…⌘9 jump-picks the Nth visible model row (the chips on the rows
        // advertise these).
        if self.open_kind() == Some(PickerKind::HarnessModel)
            && event.keystroke.modifiers.platform
            && let Ok(n) = event.keystroke.key.parse::<usize>()
            && (1..=9).contains(&n)
        {
            self.activate_model_index(n - 1, cx);
            cx.notify();
            return;
        }
        let key = popover::classify_key(
            event.keystroke.key.as_str(),
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        );

        match key {
            MenuKey::Escape => {
                self.animate_close(cx);
                cx.notify();
                cx.stop_propagation();
            }
            MenuKey::Up | MenuKey::Down => {
                let delta = if key == MenuKey::Up { -1 } else { 1 };
                let count = match self.open_kind() {
                    Some(PickerKind::Branch) => self.filtered_ref_rows(cx).len().min(MAX_REF_ROWS),
                    Some(PickerKind::Checkout) => self.workspace_choices(cx).len(),
                    // Continue from model rows into the pinned settings triggers.
                    Some(PickerKind::HarnessModel) => {
                        self.model_rows_len(cx)
                            + if self.compact_model_picker(cx) {
                                0
                            } else {
                                self.setting_groups(cx).len()
                            }
                    }
                    Some(PickerKind::Space) => {
                        self.filtered_project_rows(cx).len()
                            + self.filtered_cloud_projects(cx).len()
                            + 1
                    }
                    Some(PickerKind::Device) => {
                        self.filtered_device_rows(cx).len()
                            + usize::from(self.cloud_offer_selectable(cx))
                    }
                    None => 0,
                };
                let current = (self.active != NO_ACTIVE_ROW).then_some(self.active);
                self.active = popover::menu_step(current, count, delta).unwrap_or(0);
                // Keep the highlighted MODEL row in view (the rows are the
                // scroll container's direct children, so indices map 1:1);
                // the traits chips below live in the pinned tray and never
                // need scrolling into view.
                if self.open_kind() == Some(PickerKind::HarnessModel)
                    && self.active < self.model_rows_len(cx)
                {
                    self.scroll_to_model_row(self.active, gpui::ScrollStrategy::Nearest, cx);
                }
                cx.notify();
                cx.stop_propagation();
            }
            MenuKey::Enter | MenuKey::ModEnter => {
                if self.open_kind() == Some(PickerKind::HarnessModel) {
                    self.activate_model_row(cx);
                } else if self.open_kind() == Some(PickerKind::Checkout) {
                    if let Some(choice) = self.workspace_choices(cx).get(self.active).copied() {
                        self.pick_workspace(choice, cx);
                    }
                } else {
                    self.on_search_submit(cx);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn menu_geometry(&self) -> popover::MenuGeometry {
        self.mounted_kind()
            .and_then(|kind| self.menu_geometry.get(&kind).copied())
            .unwrap_or(popover::MenuGeometry {
                height: 320.0,
                below: false,
            })
    }

    fn measure_trigger(&self, kind: PickerKind, cx: &Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        let compact = kind == PickerKind::HarnessModel && self.compact_model_picker(cx);
        let this_setting = self.is_settings_model();
        let settings_height = this_setting.then(|| self.settings_menu_height(cx));
        // New-thread model and workspace menus open down, matching the
        // centered composer's layout. In-thread menus retain adaptive placement.
        let centered = self.title.is_some() || self.state.read(cx).selected_chat.is_none();
        let below = (self.is_automation() && kind == PickerKind::HarnessModel)
            || centered && matches!(kind, PickerKind::Branch | PickerKind::Space);
        gpui::canvas(
            move |bounds, window, cx| {
                let mut geometry = popover::menu_geometry(
                    f32::from(bounds.top()),
                    f32::from(bounds.bottom()),
                    f32::from(window.viewport_size().height),
                );
                let space_below = (f32::from(window.viewport_size().height - bounds.bottom())
                    - 14.0)
                    .clamp(0.0, 640.0);
                // Prefer below on the new-chat canvas only when it can fit
                // useful content. Tall drafts/attachments can put the trigger
                // near the window bottom; retain adaptive placement there.
                let prefer_below = below && space_below >= 180.0;
                if prefer_below {
                    geometry = popover::MenuGeometry {
                        height: space_below,
                        below: true,
                    };
                }
                // The compact card opens down on the new-chat canvas like the
                // standard menu, and up from the docked composer.
                if compact && !this_setting {
                    let above = (f32::from(bounds.top()) - 14.).clamp(0., 640.);
                    let below = (centered && space_below >= model_menu::MENU_HEIGHT)
                        || (above < model_menu::MENU_HEIGHT && space_below > above);
                    geometry = popover::MenuGeometry {
                        height: if below { space_below } else { above },
                        below,
                    };
                }
                if let Some(required) = settings_height {
                    let above = (f32::from(bounds.top()) - 14.).max(0.);
                    let below =
                        (f32::from(window.viewport_size().height - bounds.bottom()) - 14.).max(0.);
                    let prefer_below = below >= required || below > above;
                    geometry = popover::MenuGeometry {
                        height: (if prefer_below { below } else { above }).min(640.),
                        below: prefer_below,
                    };
                }
                entity
                    .update(cx, |this, cx| {
                        if kind == PickerKind::HarnessModel {
                            this.model_trigger_bounds = Some(bounds);
                        }
                        if this.menu_geometry.get(&kind) != Some(&geometry) {
                            this.menu_geometry.insert(kind, geometry);
                            cx.notify();
                        }
                    })
                    .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    // ---- render ----

    /// The model chip's content width (padding, brand slot, label, effort
    /// and fast mark), eased toward on every change. The chip is anchored at
    /// its trailing edge beside Send, as is its popover, so only its leading
    /// edge moves and an open card stays put while the selection updates.
    #[allow(clippy::too_many_arguments)]
    fn model_chip_width(
        &mut self,
        window: &mut Window,
        label: &SharedString,
        suffix: Option<&SharedString>,
        label_loading: bool,
        fast: bool,
        cx: &App,
    ) -> f32 {
        const GAP: f32 = 6.0;
        let size = crate::typography::text_xs().to_pixels(window.rem_size());
        let mut font = window.text_style().font();
        font.weight = gpui::FontWeight::MEDIUM;
        let measure = |text: &SharedString| -> f32 {
            let run = gpui::TextRun {
                len: text.len(),
                font: font.clone(),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(
                window
                    .text_system()
                    .shape_line(text.clone(), size, &[run], None)
                    .width,
            )
            .ceil()
        };
        let label_width = if label_loading { 56.0 } else { measure(label) };
        // Pill: 10px sides, 12px brand icon, label, 12px chevron.
        let mut width = 2.0 * 10.0 + 12.0 + GAP + label_width + GAP + 12.0;
        if let Some(suffix) = suffix {
            width += GAP + measure(suffix);
        }
        if fast {
            width += GAP + 13.0;
        }
        let target = width.min(248.0);
        let (value, moving) = compact::ScalarTransition::sample(
            &mut self.chip_width,
            target,
            std::time::Instant::now(),
            cx.reduce_motion(),
        );
        self.chip_resizing = moving;
        if moving {
            window.request_animation_frame();
        }
        value
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger_chip(
        &self,
        kind: PickerKind,
        label: SharedString,
        set: bool,
        chip_icon: Option<(&'static str, Option<gpui::Hsla>)>,
        // The chip never collapses while identity resolves (user report):
        // `icon_loading` swaps the brand slot for the pixel-glyph loader
        // (harness unknown), `label_loading` swaps the text for a ghost bar
        // (model unknown).
        icon_loading: bool,
        label_loading: bool,
        suffix: Option<(SharedString, Option<gpui::Hsla>)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let base = match kind {
            PickerKind::Branch => "picker-branch",
            PickerKind::Checkout => "picker-checkout",
            PickerKind::HarnessModel => "picker-model",
            PickerKind::Space => "picker-space",
            PickerKind::Device => "picker-device",
        };
        // Hover state is keyed globally: two composers on screen (main +
        // side chat) must not light each other's chips, so the key carries
        // this picker's entity.
        let id: SharedString = format!("{base}-{}", cx.entity_id()).into();
        let open = self.open_kind() == Some(kind);
        let resizing = kind == PickerKind::HarnessModel && self.chip_resizing;
        // The composer's model trigger is a filled pill (`h-7 rounded-full
        // bg-muted/65 px-2.5 text-[11px]`, 12px brand icon, trailing caret);
        // the destination triggers stay quiet ghost chips.
        let model = kind == PickerKind::HarnessModel;
        let pill_rest = theme.muted_fill().opacity(0.65);
        let pill_hover = theme.muted_fill();
        // Ghost pill (zuse composer/styles.tsx `pill`): `h-8 rounded-lg px-2.5
        // gap-1.5 text-[12px] font-medium text-muted-foreground`, icons size-4,
        // hover/open wash — no border, no caret; the actions row stays quiet.
        div()
            .relative()
            .child(self.measure_trigger(kind, cx))
            .id(id.clone())
            .h(px(if model { 28.0 } else { 32.0 }))
            .max_w(px(248.0))
            // Shrinkable under row pressure — four footer chips share one
            // line; without min_w_0 they overflowed and painted overlapped.
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            // The model trigger sits beside the right-hand composer actions.
            // Its own padding participates in that visible gap; footer and
            // destination triggers keep their wider independent hit areas.
            .px(px(10.0))
            .when(model, |el| el.rounded_full())
            .when(!model, |el| el.rounded(px(8.0)))
            .text_size(crate::typography::text_xs())
            .font_weight(gpui::FontWeight::MEDIUM)
            // zuse composer/styles.tsx `pill`: `transition-colors` — the wash
            // and text brighten fade over 150ms.
            .text_color(motion::hover_blend(
                &id,
                if model || set {
                    theme.text
                } else {
                    theme.text_muted
                },
                theme.text_strong,
            ))
            .bg(match (model, open) {
                (true, true) => pill_hover,
                (true, false) => motion::hover_blend(&id, pill_rest, pill_hover),
                (false, true) => theme.element_hover,
                (false, false) => {
                    motion::hover_blend(&id, gpui::transparent_black(), theme.element_hover)
                }
            })
            .on_hover(motion::hover_listener(id.clone()))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    this.open.note_trigger_press_matching(|open| *open == kind)
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.toggle(kind, window, cx)))
            .when(icon_loading, |el| {
                el.child(div().flex_none().child(crate::loaders::mini_glyph_spinner(
                    "picker-chip-loader",
                    2.0,
                    theme.loader_glyph(),
                    cx.entity_id(),
                    cx,
                )))
            })
            .when_some(
                (!icon_loading).then_some(chip_icon).flatten(),
                |el, (path, tint)| {
                    el.child(crate::icons::brand_icon(
                        path,
                        if model { 12.0 } else { 16.0 },
                        tint.unwrap_or(theme.text_muted),
                    ))
                },
            )
            .when(label_loading, |el| {
                // Nothing is named on screen: the label rolls in from empty.
                rolling(format!("{id}-label"), SharedString::default(), true);
                el.child(popover::skeleton_bar(56.0, cx.entity_id(), cx))
            })
            .when(!label_loading, |el| {
                // A changing label rolls (Scritto-style); at rest it is the
                // plain truncating label, or the clip-don't-ellipsize variant
                // while the model chip's width glides.
                let rolling = rolling(format!("{id}-label"), label.clone(), cx.reduce_motion());
                el.child(match rolling {
                    Some(rolling) => rolling,
                    None if resizing => {
                        resizing_chip_text(format!("{id}-label").into(), 1.0, None, label)
                    }
                    None => div()
                        .min_w_0()
                        .truncate()
                        .child(SensitiveText::new(label))
                        .into_any_element(),
                })
            })
            // The effort half of the combined model+effort chip (and the space
            // chip's "@ device" tag): muted, no icon — one button, two tones.
            // `tint` overrides the muted tone (the offline warning). Under row
            // pressure the suffix yields FIRST (large shrink factor) so the
            // model name — the run's identity — truncates last.
            .when_some(suffix, |el, (suffix, tint)| {
                let color = tint.unwrap_or(theme.text_muted.opacity(0.7));
                let rolling = rolling(format!("{id}-suffix"), suffix.clone(), cx.reduce_motion());
                el.child(if let Some(rolling) = rolling {
                    div()
                        .flex()
                        .flex_shrink(1000.0)
                        .min_w_0()
                        .text_color(color)
                        .child(rolling)
                        .into_any_element()
                } else if resizing {
                    resizing_chip_text(format!("{id}-suffix").into(), 1000.0, Some(color), suffix)
                } else {
                    div()
                        .flex_shrink(1000.0)
                        .min_w_0()
                        .text_color(color)
                        .truncate()
                        .child(suffix)
                        .into_any_element()
                })
            })
    }

    /// A context-tray trigger (the new-session destination and checkout
    /// chips on the tab behind the composer): `h-7 px-2.5 text-[12px]`, a
    /// 14px icon and a faint chevron, foreground text so the tray reads as
    /// the chat's context rather than as footnotes.
    fn tray_chip(
        &self,
        kind: PickerKind,
        id: &'static str,
        icon_path: &'static str,
        label: SharedString,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let open = self.open_kind() == Some(kind);
        // Per-picker hover key, like the trigger chips.
        let id: SharedString = format!("{id}-{}", cx.entity_id()).into();
        div()
            .relative()
            .child(self.measure_trigger(kind, cx))
            .id(id.clone())
            .border_1()
            .border_color(gpui::transparent_black())
            .h(px(28.0))
            .max_w(px(224.0))
            .min_w(px(60.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .rounded_full()
            .text_size(px(11.))
            .line_height(px(14.85))
            .font_weight(gpui::FontWeight::NORMAL)
            .text_color(motion::hover_blend(&id, theme.text, theme.text_strong))
            .bg(if open {
                theme.element_hover
            } else {
                motion::hover_blend(&id, gpui::transparent_black(), theme.element_hover)
            })
            .on_hover(motion::hover_listener(id.clone()))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    this.open.note_trigger_press_matching(|open| *open == kind)
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.toggle(kind, window, cx)))
            .child(
                crate::icons::icon(icon_path)
                    .size(px(if icon_path == crate::icons::CLOUD {
                        16.
                    } else {
                        14.
                    }))
                    .flex_none()
                    .text_color(theme.text),
            )
            .child(roll_text(format!("{id}-label"), label, cx.reduce_motion()))
            .child(
                crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.text_muted.opacity(0.6)),
            )
    }
    /// New-session destination controls: the project, then the device it
    /// runs on, as a chip-only cluster floating above the composer's trailing
    /// edge.
    pub fn render_new_thread_target_selectors(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let closing = (self.open.closing_since(), self.menu_geometry().below);
        let mut overlay: Option<(PickerKind, AnyElement)> = match self.mounted_kind() {
            Some(PickerKind::Space) => {
                let content = self.render_space_popover(cx);
                Some((PickerKind::Space, self.popover_frame(280.0, content, cx)))
            }
            Some(PickerKind::Device) => {
                let content = self.render_device_popover(cx);
                Some((PickerKind::Device, self.popover_frame(280.0, content, cx)))
            }
            _ => None,
        };
        let (mut device_label, mut project_label, mut offline) = {
            let state = self.state.read(cx);
            let device_id = state.effective_device_id();
            let device_label: SharedString = device_id
                .as_deref()
                .and_then(|id| state.device_name(id))
                .map(str::to_string)
                .unwrap_or_else(|| "This device".to_string())
                .into();
            let offline = device_id
                .as_deref()
                .is_some_and(|id| !state.device_online(id, chrono::Utc::now()));
            let project_label: SharedString = state
                .selected_space_row()
                .map(|s| s.display_name().to_string())
                .or_else(|| {
                    state
                        .missing_repository
                        .as_ref()
                        .map(|repo| repo.clone_url.as_str())
                        .and_then(zuse_protocol::presentation::repository_owner_and_name)
                })
                .unwrap_or_else(|| "No project".to_string())
                .into();
            (device_label, project_label, offline)
        };
        if let Some(device) = self.state.read(cx).effective_device_id() {
            device_label = self.computer_label(&device, &device_label, cx).into();
            if let Some(computer) = self
                .computers
                .iter()
                .find(|computer| computer.device_id == device)
            {
                offline = !computer.online;
            }
        }
        if let Some(project) = &self.state.read(cx).cloud_project {
            device_label = SharedString::from("Cloud");
            project_label = SharedString::from(
                project["displayName"]
                    .as_str()
                    .unwrap_or("Repository")
                    .to_owned(),
            );
            offline = false;
        }
        let chip_tip = if offline {
            crate::computers::run_on::offline_note(&device_label)
        } else {
            format!(
                "Run on {}",
                crate::computers::run_on::mid_sentence(&device_label)
            )
        };
        let device_chip = self
            .tray_chip(
                PickerKind::Device,
                "picker-device",
                if self.state.read(cx).cloud_project.is_some() {
                    crate::icons::CLOUD
                } else {
                    let state = self.state.read(cx);
                    let platform = state.effective_device_id().and_then(|device| {
                        state
                            .devices
                            .iter()
                            .find(|known| known.id == device)
                            .map(|known| known.platform.clone())
                    });
                    crate::computers::run_on::device_icon(platform.as_deref())
                },
                device_label,
                &theme,
                cx,
            )
            .when(offline, |el| el.text_color(theme.warning.opacity(0.8)))
            .tip(chip_tip)
            .debug_selector(|| "picker-device".into());
        let show_device_chip =
            self.shows_device_chip(zuse_viewport::cloud_gate::remote_enabled(), cx);
        let project_chip = self.tray_chip(
            PickerKind::Space,
            "picker-project",
            crate::icons::FOLDER,
            project_label,
            &theme,
            cx,
        );
        div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(attach_creation_overlay(
                project_chip,
                &mut overlay,
                PickerKind::Space,
                "project-popover",
                closing,
            ))
            // Without remote access or Cloud there is only this computer.
            .when(show_device_chip, |row| {
                row.child(attach_creation_overlay(
                    device_chip,
                    &mut overlay,
                    PickerKind::Device,
                    "device-popover",
                    closing,
                ))
            })
            .children(self.render_creation_workspace(cx))
            .children(self.render_import_chat(cx))
            .child(div().flex_1())
            .children(self.render_new_thread_git_selectors(cx))
            .into_any_element()
    }

    /// The computer chip: always with remote access; otherwise only when
    /// Cloud can be picked. Cloud's destinations load here, so the chip
    /// doesn't wait for a picker to open, and until they arrive a
    /// subscriber's GitHub project already counts as able to use Cloud.
    fn shows_device_chip(&mut self, remote: bool, cx: &mut Context<Self>) -> bool {
        if self.state.read(cx).cloud_project.is_some()
            || (remote && !self.project_on_one_computer(cx))
        {
            return true;
        }
        self.ensure_cloud(cx);
        if self.cloud_offer_selectable(cx) {
            return true;
        }
        let state = self.state.read(cx);
        crate::cloud_beta()
            && zuse_viewport::cloud_gate::enabled()
            && self.cloud_account(cx).cloud_access().offers_cloud()
            && !self.cloud_context_known()
            && state
                .selected_space_row()
                .and_then(|space| space.remote_repository.as_deref())
                .and_then(crate::cloud_destination::github_repository)
                .is_some()
    }

    /// Prepare a source checkout or issue context before the first send.
    pub fn render_new_thread_git_selectors(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.cloud_launch_frozen() {
            return None;
        }
        let git = self
            .state
            .read(cx)
            .selected_space_row()
            .is_some_and(|space| space.git_detected);
        if !git {
            return None;
        }
        self.ensure_refs(false, cx);
        let target = self.creation_source_target(cx)?;
        self.source_picker
            .update(cx, |picker, cx| picker.set_target(Some(target), cx));
        Some(self.source_picker.clone().into_any_element())
    }

    fn popover_frame(&self, width: f32, content: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        popover::popover_card(&theme)
            .w(px(width))
            .when(self.mounted_kind() == Some(PickerKind::Checkout), |v| {
                v.p(px(8.)).border_0().rounded(px(10.)).gap(px(0.))
            })
            .when(
                matches!(
                    self.mounted_kind(),
                    Some(PickerKind::Device | PickerKind::Space)
                ),
                |v| v.p(px(7.)).gap(px(0.)).rounded(px(10.)).text_size(px(12.)),
            )
            // zuse caps its tallest picker at min(640px, 75vh).
            .max_h(px(self.menu_geometry().height))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_key_down(event, window, cx)
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.is_open() && !this.focus.contains_focused(window, cx) {
                        window.focus(&this.focus, cx);
                    }
                }),
            )
            .on_mouse_down_out(
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    if this.setting_menu.is_some()
                        && this
                            .setting_bounds
                            .is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        return;
                    }
                    if this.mounted_kind() == Some(PickerKind::Device)
                        && this.cloud.sizes_expanded
                        && this
                            .cloud
                            .size_menu_bounds
                            .is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        return;
                    }
                    let workspace = this.mounted_kind() == Some(PickerKind::Checkout);
                    let previous = window.focused(cx);
                    this.dismiss(cx);
                    if workspace {
                        let entity = cx.entity().downgrade();
                        window.defer(cx, move |window, cx| {
                            if window.focused(cx) == previous {
                                let _ = entity
                                    .update(cx, |_, cx| cx.emit(ReturnComposerFocus::default()));
                            }
                        });
                    } else if this.focus.contains_focused(window, cx) {
                        window.blur();
                    }
                }),
            )
            .flex()
            .flex_col()
            .child(content)
            .into_any_element()
    }
    /// [`Self::popover_frame`] without the p-1 inset — the harness/model
    /// picker's rail + list panes bleed to the card edge (zuse
    /// harness-model-picker.tsx `className="w-80 p-0"`).
    fn popover_frame_flush(
        &self,
        width: f32,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.model_popover_frame(
            popover::popover_card_flush(&Theme::of(cx).for_popup()),
            width,
            content,
            cx,
        )
    }

    fn model_popover_frame(
        &self,
        frame: gpui::Div,
        width: f32,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        frame
            .w(px(width))
            .h(px(self.menu_geometry().height.min(self.open_model_height)))
            .when(self.compact_model_picker(cx), |el| {
                el.h(px(self.compact_motion.frame_height))
            })
            .when(self.is_settings_model(), |el| {
                el.on_action(
                    cx.listener(|this, jump: &crate::shell::JumpSession, _, cx| {
                        if this.jump_model_slot(jump.0, cx) {
                            cx.stop_propagation();
                        }
                    }),
                )
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_key_down(event, window, cx)
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.is_open() && !this.focus.contains_focused(window, cx) {
                        window.focus(&this.focus, cx);
                    }
                }),
            )
            .on_mouse_down_out(
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    if this.setting_menu.is_some()
                        && this
                            .setting_bounds
                            .is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        return;
                    }
                    // The detail card floats beside the list but belongs to it.
                    if this
                        .model_menu
                        .card_bounds
                        .is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        return;
                    }
                    let previous = window.focused(cx);
                    this.dismiss(cx);
                    cx.emit(ReturnComposerFocus {
                        pointer: Some(event.position),
                    });
                    let entity = cx.entity().downgrade();
                    let menu_focus = this.focus.clone();
                    let settings_trigger = this
                        .is_settings_model()
                        .then(|| this.settings_model.trigger.clone());
                    window.defer(cx, move |window, cx| {
                        let empty = window.focused(cx).is_none();
                        let unchanged = window.focused(cx) == previous;
                        let retained = menu_focus.contains_focused(window, cx);
                        // The search field and focusable rows can hand focus to
                        // each other as the menu closes. Keep a clicked control's
                        // focus, and return any focus left in the menu to the composer.
                        if empty || unchanged || retained {
                            if let Some(trigger) = settings_trigger {
                                window.focus(&trigger, cx);
                            } else {
                                let _ = entity
                                    .update(cx, |_, cx| cx.emit(ReturnComposerFocus::default()));
                            }
                        }
                    });
                }),
            )
            .flex()
            .flex_col()
            .child(content)
            .into_any_element()
    }

    fn notice_control(
        &self,
        id: &'static str,
        focus: &FocusHandle,
        theme: &Theme,
        window: &Window,
    ) -> gpui::Stateful<gpui::Div> {
        self.drawn_notices.borrow_mut().push(focus.clone());
        let keyboard_focus = focus.is_focused(window) && window.last_input_was_keyboard();
        div()
            .id(id)
            .debug_selector(move || match keyboard_focus {
                true => format!("{id} focused"),
                false => id.into(),
            })
            .role(gpui::Role::Button)
            .track_focus(focus)
            .tab_index(0)
            .flex_none()
            .px(px(Theme::SPACE_SM))
            .py(px(3.0))
            .rounded(px(Theme::CONTROL_RADIUS))
            .border_1()
            .border_color(if keyboard_focus {
                theme.accent
            } else {
                theme.border
            })
            .text_color(theme.text)
            .cursor_pointer()
            .hover(|s| s.bg(theme.element_hover))
            .when(keyboard_focus, |el| el.bg(theme.muted_fill().opacity(0.6)))
    }

    fn retry_row(
        &self,
        id: &'static str,
        message: &str,
        kind: PickerKind,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        popover::error_row(theme, message)
            .child(
                self.notice_control(id, &self.retry_focus, theme, window)
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            this.retry(kind, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.retry(kind, cx)))
                    .child(SharedString::from("Retry")),
            )
            .into_any_element()
    }

    fn retry(&mut self, kind: PickerKind, cx: &mut Context<Self>) {
        match kind {
            PickerKind::Branch | PickerKind::Checkout => self.ensure_refs(true, cx),
            PickerKind::HarnessModel => {
                if self.cloud_models_active(cx) {
                    self.refresh_cloud_models(cx);
                    return;
                }
                if self.catalog_unreachable(cx).is_some() {
                    // The lists load once the computer is back.
                    AppState::retry_computer(self.state.clone(), cx);
                    cx.notify();
                    return;
                }
                self.harnesses = Loadable::Idle;
                self.models.clear();
                self.model_refresh_errors.clear();
                self.catalog_rev += 1;
                self.ensure_harnesses(false, cx);
            }
            // Projects/devices load nothing; no retry surface exists.
            PickerKind::Space | PickerKind::Device => {}
        }
    }

    /// The virtualized list's plain scroll handle (bounds/offset for the
    /// floating scrollbar; `UniformList` tracks it internally).
    fn model_scroll_base(&self) -> gpui::ScrollHandle {
        self.model_scroll.0.borrow().base_handle.clone()
    }

    /// The scroll handle of whichever picker menu is mounted. The popups are
    /// mutually exclusive: the model list owns its virtualized handle, the
    /// plain-div menus (branch / project / device) share `menu_scroll`.
    /// Keys on the MOUNTED menu, not `open_kind` — popovers keep rendering
    /// through the exit animation, and the rail must keep measuring the
    /// closing menu's own handle, not `menu_scroll`'s idle geometry.
    fn active_menu_scroll(&self) -> gpui::ScrollHandle {
        if self.mounted_kind() == Some(PickerKind::HarnessModel)
            && (self.model_rail != ModelRail::All || self.compact_model_list)
        {
            self.model_scroll_base()
        } else {
            self.menu_scroll.clone()
        }
    }

    /// The list-hover half of the rail treatment; the strip's own hover,
    /// press, drag, and mouse-up listeners come from [`popover::rail`].
    fn on_menu_list_hover(
        &mut self,
        hovered: &bool,
        _window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_bar.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// Model picker with a provider rail beside a scoped search.
    /// Existing chats show only their own harness tab and models.
    fn render_harness_model_popover(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let height = self.menu_geometry().height.min(self.open_model_height);
        let (list_height, tray_height) = model_menu_budgets(height, self.tray_group_count(cx));

        let theme = Theme::of(cx).for_popup();

        // Catalog-level loading/error take over the whole card — the tabs ARE
        // the catalog, so there is nothing stable to draw above the skeleton.
        match &self.harnesses {
            Loadable::Loading | Loadable::Idle => {
                return div()
                    .h(px(list_height))
                    .p(px(8.0))
                    .child(popover::skeleton_menu_rows(
                        "harness-skeleton",
                        &theme,
                        5,
                        cx.entity_id(),
                        cx,
                    ))
                    .into_any_element();
            }
            Loadable::Error(message) => {
                let message = message.clone();
                return div()
                    .h(px(list_height))
                    .p(px(8.0))
                    .child(self.retry_row(
                        "harness-retry",
                        &message,
                        PickerKind::HarnessModel,
                        &theme,
                        window,
                        cx,
                    ))
                    .into_any_element();
            }
            Loadable::Ready(_) => {}
        }

        let effective = self.selection(cx).harness;
        let model_scroll = self.model_scroll.clone();
        let query = self.search.read(cx).text().trim().to_string();
        let searching = !query.is_empty();
        let all_view = self.model_rail == ModelRail::All;
        let descriptors = self.rail_descriptors(cx);
        // No-agents empty state: the catalog loaded but offers nothing
        // runnable (every enabled harness is missing its CLI, or nothing is
        // enabled) and there's no committed chat harness to force-include —
        // guidance instead of an empty tab row.
        if descriptors.is_empty() {
            return div()
                .p(px(16.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    crate::icons::icon(crate::icons::TERMINAL)
                        .size(px(20.0))
                        .text_color(theme.text_muted),
                )
                .child(
                    div()
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text)
                        .child(SharedString::from("No agents available")),
                )
                .child(
                    div()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .text_center()
                        .child(SharedString::from(
                            "Enable an installed agent in Settings → Local agents, \
                             or install an agent CLI.",
                        )),
                )
                .into_any_element();
        }
        let rows = self.model_rows(cx);

        // Provider rail stays beside the searchable model list.
        let mut tabs = div()
            .flex_none()
            .w(px(44.0))
            .p(px(6.0))
            .border_r_1()
            .border_color(theme.border.opacity(0.5))
            .bg(theme.muted_fill().opacity(0.2))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0));
        tabs = tabs.child(
            div()
                .id("model-tab-favorites")
                .relative()
                .w(px(32.0))
                .h(px(32.0))
                .flex_none()
                .rounded(px(MODEL_ROW_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(all_view, |el| model_selected(el, &theme))
                .when(!all_view, |el| {
                    el.hover(|s| s.bg(theme.muted_fill().opacity(0.6)))
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.setting_menu = None;
                    this.model_rail = ModelRail::All;
                    // Anchor on the selected row when it's starred, else
                    // the top — never a stray second highlight.
                    this.active = this.selected_model_index(cx);
                    this.model_scroll_base().set_offset(gpui::Point::default());
                    this.scroll_to_model_row(this.active, gpui::ScrollStrategy::Nearest, cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if all_view {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .child(tr(cx, msg::settings::pokedex_pane_all)),
                ),
        );
        for (ix, descriptor) in descriptors.iter().enumerate() {
            let harness = descriptor.id;
            let is_viewed = !all_view && effective == Some(harness);
            let live = descriptor.installed && descriptor.enabled != Some(false);
            let (icon_path, tint) = harness_brand_icon(harness);
            tabs = tabs.child(
                div()
                    .id(("harness-tab", ix))
                    .relative()
                    .w(px(32.0))
                    .h(px(32.0))
                    .flex_none()
                    .rounded(px(MODEL_ROW_RADIUS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(is_viewed, |el| model_selected(el, &theme))
                    .when(!is_viewed, |el| {
                        el.hover(|s| s.bg(theme.muted_fill().opacity(0.6)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.setting_menu = None;
                        this.model_rail = ModelRail::Harness;
                        this.pick_harness(harness, cx);
                        cx.notify();
                    }))
                    .child(crate::icons::brand_icon(
                        icon_path,
                        14.0,
                        tint.unwrap_or(if is_viewed {
                            theme.text
                        } else {
                            theme.text_muted
                        }),
                    ))
                    // Live: the provider's CLI is installed and enabled.
                    .when(live, |el| {
                        el.child(
                            div()
                                .absolute()
                                .right(px(4.0))
                                .bottom(px(4.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(theme.accent),
                        )
                    }),
            );
        }

        // ── search row: icon + borderless input over a full-bleed hairline.
        //    The placeholder names the scope — the query never leaves the
        //    viewed tab (user request; the old global search hid the rail).
        let search_row = div()
            .flex_none()
            .p(px(10.0))
            .border_b_1()
            .border_color(theme.border.opacity(0.5))
            .child(
                div()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(MODEL_ROW_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        crate::icons::icon(crate::icons::MAGNIFER)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::typography::text_xs())
                            .child(self.search.clone()),
                    ),
            );

        // ── model rows: a VIRTUALIZED uniform list — only the visible slice
        //    renders, so a 7k-model catalog scrolls as smoothly as seven
        //    (field report: the un-virtualized stack was the picker's lag).
        //    Keyboard nav scrolls via the UniformListScrollHandle.
        let effective_models = effective.and_then(|h| self.catalog(cx).models.get(&h));
        let proxy_down = self.proxy_down_note(effective, &theme, window, cx);
        // The compact list interleaves its section label and provider
        // headings with the rows (`compact::CompactItem`).
        let items = self
            .compact_model_picker(cx)
            .then(|| std::sync::Arc::new(self.compact_items(cx)));
        let model_list: Option<AnyElement> = if !rows.is_empty() {
            let entity = cx.entity();
            let row_data = rows.clone();
            let count = items.as_ref().map_or(rows.len(), |items| items.len());
            Some(
                gpui::uniform_list("model-menu-scroll", count, move |range, _window, app| {
                    entity.update(app, |this, cx| {
                        range
                            .filter_map(|ix| {
                                let row = match items.as_ref().map(|items| &items[ix]) {
                                    None => ix,
                                    Some(compact::CompactItem::Row(row)) => *row,
                                    Some(item) => {
                                        return Some(this.render_compact_item(ix, item, cx));
                                    }
                                };
                                row_data
                                    .get(row)
                                    .map(|data| this.render_model_row(row, data, cx))
                            })
                            .collect::<Vec<AnyElement>>()
                    })
                })
                .size_full()
                .px(px(popover::CARD_INSET))
                .track_scroll(&model_scroll)
                .into_any_element(),
            )
        } else {
            None
        };
        let list_children: Vec<AnyElement> = if !rows.is_empty() {
            Vec::new()
        } else if searching {
            vec![empty_list_note(&theme, "No models found")]
        } else if all_view {
            vec![empty_list_note(
                &theme,
                "No models available for this agent.",
            )]
        } else {
            match effective_models {
                Some(Loadable::Error(_)) if proxy_down.is_some() => Vec::new(),
                Some(Loadable::Error(message)) => {
                    let message = model_catalog_notice(message);
                    vec![self.retry_row(
                        "model-retry",
                        &message,
                        PickerKind::HarnessModel,
                        &theme,
                        window,
                        cx,
                    )]
                }
                _ => vec![popover::skeleton_menu_rows(
                    "model-skeleton",
                    &theme,
                    5,
                    cx.entity_id(),
                    cx,
                )],
            }
        };

        let refresh_error = proxy_down.or_else(|| {
            effective
                .and_then(|harness| self.model_refresh_errors.get(&harness))
                .filter(|_| !rows.is_empty())
                .cloned()
                .map(|message| {
                    self.retry_row(
                        "model-refresh-retry",
                        &model_catalog_notice(&message),
                        PickerKind::HarnessModel,
                        &theme,
                        window,
                        cx,
                    )
                })
        });

        let model_scrollbar = popover::rail(self, "model-scrollbar", &theme, cx);
        let list_host = div()
            .id("model-list-scroll-host")
            .relative()
            .flex_none()
            .h(px(list_height))
            .py(px(popover::CARD_INSET))
            .on_hover(cx.listener(Self::on_menu_list_hover))
            .child(match model_list {
                Some(list) => {
                    popover::faded_menu_list(&self.model_scroll_base(), list).into_any_element()
                }
                // Empty/loading/error notes: a plain static stack.
                None => div()
                    .id("model-menu-scroll")
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .px(px(popover::CARD_INSET))
                    .children(list_children)
                    .into_any_element(),
            })
            // Absolute child: the hit rail and thumb float above the
            // scroll content without consuming any list width.
            .children(model_scrollbar);

        // ── traits tray: the reasoning ladder + model options PINNED under
        //    the list (the separate Traits popover folded in here — user
        //    request). Hidden entirely when the selected model has neither.
        // The effort slider carries reasoning; with nothing else to set, no
        // empty tray band sits above it.
        let has_tray = self.title.is_none() && self.tray_group_count(cx) > 0;
        let tray: Option<AnyElement> = has_tray.then(|| {
            let sections = self.render_traits_sections(cx);
            div()
                .id("model-traits-tray")
                .flex_none()
                .border_t_1()
                .border_color(crate::theme::hairline(0.08))
                // Long option stacks scroll inside the tray rather than
                // growing the card past the viewport.
                .h(px(tray_height))
                .overflow_y_scroll()
                .px(px(popover::CARD_INSET))
                .child(sections)
                .into_any_element()
        });

        let effort_slider = self.render_effort_slider(cx);
        div()
            .flex()
            .flex_row()
            .min_w_0()
            .child(tabs)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(search_row)
                    .children(refresh_error)
                    .child(list_host)
                    .children(tray)
                    .children(effort_slider),
            )
            .into_any_element()
    }

    /// One model row for the virtualized list. `ix` is the row's GLOBAL index
    /// (⌘N chips, hover-cursor, and activation all key on it). The 2px
    /// inter-row gap is baked into each item's bottom padding so every item
    /// is the same height (uniform_list measures the first).
    fn render_model_row(
        &mut self,
        ix: usize,
        row: &ModelRowData,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.compact_model_picker(cx) {
            return self.render_compact_model_row(ix, row, cx);
        }
        let theme = Theme::of(cx).for_popup();
        let is_selected = self.row_is_selected(row, cx);
        let is_active = ix == self.active;
        let is_fav = self.defaults.is_favorite(row.harness, &row.model.id);
        let (icon_path, tint) = ModelGroup::of(row.harness, &row.model).icon();
        let label: SharedString = row.model.label.clone().into();
        let harness_name = row.harness_name.clone();
        let harness = row.harness;
        let star_model = row.model.id.clone();
        // Rows show only the model name. The description appears only to
        // tell identically-named rows apart (field report: "GLM-5.2" exists
        // under 64 connected opencode providers, whose driver ships the
        // provider name in `description`).
        let attribution: Option<SharedString> = row
            .model
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| {
                row.ambiguous && !d.is_empty() && !d.eq_ignore_ascii_case(harness_name.as_ref())
            })
            .map(|d| SharedString::from(d.to_owned()));
        let compact = self.model_rail == ModelRail::Harness;
        // Single-line rows drop the identity subline; the account's short
        // name tells two accounts' copies of a model apart.
        let attribution =
            attribution.or_else(|| compact.then(|| self.account_tag(row, cx)).flatten());
        let mut el = div()
            .id(("model-row", ix))
            .min_h(px(32.0))
            .px(px(8.0))
            .py(px(if compact { 4.0 } else { 6.0 }))
            .rounded(px(MODEL_ROW_RADIUS))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer();
        // ONE moving highlight (combobox-style): hovering moves the
        // keyboard cursor instead of painting its own wash, so hover + arrow
        // cursor can never wear two washes at once. Selection is the
        // distinct stronger treatment (wash + ring).
        if is_selected {
            el = model_selected(el, &theme);
        } else if is_active {
            el = el.bg(theme.muted_fill().opacity(0.6));
        }
        el = el.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered && this.active != ix {
                this.active = ix;
                cx.notify();
            }
        }));
        // Compact single-line rows on a harness tab (user request): every
        // row there shares the tab's harness, so the identity subline is
        // dead weight — attribution rides inline instead (opencode ships
        // identically-named models under 64 providers; it must stay
        // visible). The favorites tab mixes harnesses and keeps the
        // two-line layout with the brand subline.
        let body: AnyElement = if compact {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .text_size(crate::typography::text_xs())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_strong)
                        .child(label),
                )
                .when_some(attribution, |el, attribution| {
                    el.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(SensitiveText::new(attribution)),
                    )
                })
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(crate::typography::text_xs())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_strong)
                        .child(label),
                )
                .child(
                    // Harness identity subline, plus
                    // the model's own attribution when it carries one.
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(crate::icons::brand_icon(
                            icon_path,
                            11.0,
                            tint.unwrap_or(theme.text_muted),
                        ))
                        .child(
                            div()
                                .flex_none()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(harness_name),
                        )
                        .when_some(attribution, |el, attribution| {
                            el.child(
                                div()
                                    .flex_none()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from("·")),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(SensitiveText::new(attribution)),
                            )
                        }),
                )
                .into_any_element()
        };
        el = el
            .on_click(cx.listener(move |this, _, _, cx| {
                this.activate_model_index(ix, cx);
            }))
            .child(body);
        if is_selected {
            el = el.child(model_check(&theme));
        }
        if ix < 9 {
            el = el.child(popover::kbd_hint(&theme, &format!("⌘{}", ix + 1)));
        }
        // A model configured in place opens its settings card on hover.
        // The title picker has no settings, so no card either.
        let configurable =
            self.title.is_none() && configured_in_place(&row.model) && !row.selected_only;
        let card_open = configurable && self.config_row == Some(ix);
        if configurable {
            let entity = cx.entity().downgrade();
            let exit_entity = cx.entity().downgrade();
            el = el.relative().child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        let left = bounds.right() + px(CONFIG_CARD_WIDTH + 12.0)
                            > window.viewport_size().width;
                        let _ = entity.update(cx, |this, cx| {
                            if this.config_on_left != left {
                                this.config_on_left = left;
                                cx.notify();
                            }
                        });
                    },
                    move |trigger, _, window, _| {
                        if !card_open {
                            return;
                        }
                        window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Bubble {
                                return;
                            }
                            let _ = exit_entity.update(cx, |this, cx| {
                                if this.config_row != Some(ix) {
                                    return;
                                }
                                let pointer = event.position;
                                // An open card choice list — including the cone
                                // from its trigger row toward it — is inside the card.
                                let in_choices = this.setting_scope == SettingScope::Card
                                    && this.setting_menu.is_some()
                                    && this.setting_hover.contains_pointer(
                                        gpui::Bounds::default(),
                                        this.setting_bounds,
                                        pointer,
                                        this.setting_on_left,
                                    );
                                if this.config_bounds.is_some_and(|b| b.contains(&pointer)) {
                                    this.config_grace = None;
                                }
                                let in_grace =
                                    this.config_grace.is_some_and(|b| b.contains(&pointer));
                                if in_choices
                                    || in_grace
                                    || this.config_hover.contains_pointer(
                                        trigger,
                                        this.config_bounds,
                                        pointer,
                                        this.config_on_left,
                                    )
                                {
                                    return;
                                }
                                this.close_config();
                                cx.notify();
                            });
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
            if card_open {
                let card = self.render_config_card(cx);
                el = el.child(popover::nested_menu(
                    format!("model-config-{ix}"),
                    card,
                    self.config_on_left,
                ));
            }
        }
        el = el.child(
            div()
                .id(("model-star", ix))
                .flex_none()
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(popover::MENU_ITEM_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(crate::theme::ink(0.08)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_model_favorite(harness, &star_model, cx);
                }))
                .child(
                    crate::icons::icon(if is_fav {
                        crate::icons::STAR_BOLD
                    } else {
                        crate::icons::STAR
                    })
                    .size(px(13.0))
                    .text_color(if is_fav {
                        theme.warning
                    } else {
                        theme.text_muted
                    }),
                ),
        );
        if !configurable {
            return div().pb(px(2.0)).child(el).into_any_element();
        }
        // Hover intent on a stable wrapper, as for the setting triggers.
        div()
            .id(("model-config-hover", ix))
            .pb(px(2.0))
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                if *hovered {
                    let pointer = window.mouse_position();
                    let action = this.config_hover.enter(
                        this.config_row.as_ref(),
                        &ix,
                        pointer,
                        this.config_bounds,
                        this.config_on_left,
                    );
                    this.apply_config_hover(action, ix, pointer, cx);
                } else {
                    this.config_hover.leave(&ix);
                }
            }))
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    let action = this.config_hover.moved(
                        this.config_row.as_ref(),
                        &ix,
                        event.position,
                        this.config_bounds,
                        this.config_on_left,
                    );
                    this.apply_config_hover(action, ix, event.position, cx);
                }),
            )
            .child(el)
            .into_any_element()
    }

    /// The hover card of a model configured in place: its setting triggers
    /// (each with nested choices) and its switches.
    fn render_config_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let Some(row) = self.card_row(cx) else {
            return div().into_any_element();
        };
        let settings = self.render_setting_rows(SettingScope::Card, cx);
        let toggles: Vec<AnyElement> = self
            .card_groups(cx)
            .into_iter()
            .filter(is_toggle)
            .enumerate()
            .map(|(i, group)| {
                let on = toggle_group_is_on(&group);
                let label = SharedString::from(group.label.clone());
                popover::menu_row_nav(&theme, false, false, format!("card-toggle-{i}"))
                    .id(("card-toggle", i))
                    .h(px(30.0))
                    .py(px(0.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_card_option(group.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(div().flex_1().child(label))
                    .child(crate::settings::widgets::toggle_switch(
                        &theme,
                        on,
                        format!("model-card-{i}"),
                    ))
                    .into_any_element()
            })
            .collect();
        let entity = cx.entity().downgrade();
        popover::popover_card(&theme)
            .w(px(CONFIG_CARD_WIDTH))
            .relative()
            .child(
                div()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .text_size(crate::typography::text_sm())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(SharedString::from(row.model.label.clone())),
            )
            .child(settings)
            .when(!toggles.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .pb(px(popover::CARD_INSET))
                        .children(toggles),
                )
            })
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ = entity.update(cx, |this, _| this.config_bounds = Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    /// The tray's settings. A model configured in place keeps them in its
    /// hover card only — except in the compact picker, whose panel is the
    /// one place the selected model's settings live.
    fn setting_groups(&self, cx: &App) -> Vec<SettingGroup> {
        // Titles always run at minimal reasoning with no model options.
        if self.is_settings_model() || !self.model_configuration_available(cx) {
            return Vec::new();
        }
        if self.selection(cx).model.is_some_and(configured_in_place) {
            return if self.compact_model_picker(cx) {
                card_order(self.live_groups(cx))
            } else {
                Vec::new()
            };
        }
        self.live_groups(cx)
    }

    /// The selected model's settings with the current picks.
    fn live_groups(&self, cx: &App) -> Vec<SettingGroup> {
        let selection = self.selection(cx);
        build_setting_groups(
            selection.ladder(),
            selection.reasoning(),
            selection.model,
            &selection.options(),
        )
    }

    /// Settings the pinned tray lists: the effort slider owns reasoning (and
    /// an effort-shaped option), so those never take a tray row.
    fn tray_group_count(&self, cx: &App) -> usize {
        let hidden = self.compact_hidden_options(cx);
        self.setting_groups(cx)
            .iter()
            .filter(|group| Self::compact_option_visible(&group.id, &hidden))
            .count()
    }

    fn scope_groups(&self, scope: SettingScope, cx: &App) -> Vec<SettingGroup> {
        match scope {
            SettingScope::Tray => self.setting_groups(cx),
            SettingScope::Card => self.card_groups(cx),
        }
    }

    /// The row whose settings card is open, while it still lists a model
    /// configured in place.
    fn card_row(&self, cx: &App) -> Option<ModelRowData> {
        self.config_row
            .and_then(|ix| self.model_rows(cx).get(ix).cloned())
            .filter(|row| {
                self.title.is_none() && !row.selected_only && configured_in_place(&row.model)
            })
    }

    fn row_is_selected(&self, row: &ModelRowData, cx: &App) -> bool {
        self.row_matches_selection(row, &self.selection(cx), cx)
    }

    fn row_matches_selection(
        &self,
        row: &ModelRowData,
        selection: &run_selection::Selection<'_>,
        cx: &App,
    ) -> bool {
        Some(row.harness) == selection.harness
            && selection
                .model_id
                .or_else(|| selection.model.map(|m| m.id.as_str()))
                == Some(row.model.id.as_str())
            && row.account_id.as_deref().is_none_or(|id| {
                let agent = self.row_agent(row, cx);
                self.effective_account_id(agent, cx).as_deref() == Some(id)
            })
    }

    /// The card's settings: the live ones when its model is the selected
    /// one, otherwise what picking it would start from (the remembered
    /// options, the current effort clamped to its ladder).
    fn card_groups(&self, cx: &App) -> Vec<SettingGroup> {
        let Some(row) = self.card_row(cx) else {
            return Vec::new();
        };
        if self.row_is_selected(&row, cx) {
            return card_order(self.live_groups(cx));
        }
        let levels = self.row_ladder(&row, cx);
        let reasoning = clamp_reasoning(self.selection(cx).reasoning(), &levels);
        let selections = offered_options(
            &row.model,
            self.defaults
                .model_options_for(row.harness, &row.model.id)
                .cloned()
                .unwrap_or_default(),
        );
        card_order(build_setting_groups(
            levels,
            reasoning,
            Some(&row.model),
            &selections,
        ))
    }

    /// A choice made in the card selects its model first.
    fn select_card_model(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.config_row
            && let Some(row) = self.card_row(cx)
            && !self.row_is_selected(&row, cx)
        {
            self.activate_model_index(ix, cx);
        }
    }

    fn open_config(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.config_hover.cancel();
        self.config_hover.reset();
        if self.setting_scope == SettingScope::Card {
            self.setting_menu = None;
            self.setting_bounds = None;
        }
        self.config_row = Some(ix);
        self.config_bounds = None;
        cx.notify();
    }

    fn close_config(&mut self) {
        self.config_hover.cancel();
        self.config_hover.reset();
        self.config_row = None;
        self.config_bounds = None;
        self.config_grace = None;
        if self.setting_scope == SettingScope::Card {
            self.setting_menu = None;
            self.setting_bounds = None;
        }
    }

    fn apply_config_hover(
        &mut self,
        action: popover::HoverAction,
        ix: usize,
        pointer: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        match action {
            popover::HoverAction::None => {}
            popover::HoverAction::Open => {
                self.open_config(ix, cx);
                self.config_hover.record_origin(pointer);
            }
            popover::HoverAction::Defer => {
                let source = self.config_row;
                self.config_hover.defer(cx, move |this, cx| {
                    if this.is_open()
                        && this.config_row == source
                        && this.config_hover.pending() == Some(&ix)
                    {
                        this.open_config(ix, cx);
                        this.config_hover.record_origin(pointer);
                    }
                });
            }
        }
    }

    fn cancel_setting_hover(&mut self) {
        self.setting_hover.cancel();
    }

    fn hover_setting(
        &mut self,
        scope: SettingScope,
        id: ModelSetting,
        index: usize,
        pointer: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .setting_menu
            .as_ref()
            .filter(|_| self.setting_scope == scope);
        let action = self.setting_hover.enter(
            current,
            &id,
            pointer,
            self.setting_bounds,
            self.setting_on_left,
        );
        self.apply_setting_hover(scope, action, id, index, pointer, cx);
    }

    fn apply_setting_hover(
        &mut self,
        scope: SettingScope,
        action: popover::HoverAction,
        id: ModelSetting,
        index: usize,
        pointer: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        match action {
            popover::HoverAction::None => {}
            popover::HoverAction::Open => {
                if scope == SettingScope::Tray {
                    self.active = index;
                }
                self.open_setting(scope, id, cx);
                self.setting_hover.record_origin(pointer);
            }
            popover::HoverAction::Defer => {
                let source = self.setting_menu.clone();
                self.setting_hover.defer(cx, move |this, cx| {
                    if this.is_open()
                        && this.setting_menu == source
                        && this.setting_hover.pending() == Some(&id)
                    {
                        if scope == SettingScope::Tray {
                            this.active = index;
                        }
                        this.open_setting(scope, id, cx);
                        this.setting_hover.record_origin(pointer);
                    }
                });
            }
        }
    }

    fn open_setting(&mut self, scope: SettingScope, id: ModelSetting, cx: &mut Context<Self>) {
        self.cancel_setting_hover();
        self.setting_hover.reset();
        self.setting_active = self
            .scope_groups(scope, cx)
            .iter()
            .find(|g| g.id == id)
            .and_then(|g| g.choices.iter().position(|c| c.selected))
            .unwrap_or(0);
        self.setting_scope = scope;
        self.setting_menu = Some(id);
        self.setting_bounds = None;
        self.setting_scroll = gpui::ScrollHandle::new();
        self.setting_scroll.scroll_to_item(self.setting_active);
        cx.notify();
    }

    fn activate_setting_choice(&mut self, cx: &mut Context<Self>) {
        let scope = self.setting_scope;
        let Some(group) = self
            .scope_groups(scope, cx)
            .into_iter()
            .find(|g| Some(&g.id) == self.setting_menu.as_ref())
        else {
            return;
        };
        let Some(choice) = group.choices.get(self.setting_active) else {
            return;
        };
        if scope == SettingScope::Card {
            // Keep the card: the pointer rests where this list was.
            self.config_grace = self.setting_bounds;
            self.select_card_model(cx);
        }
        match group.id {
            ModelSetting::Reasoning => {
                if let Some(level) = choice.reasoning {
                    self.pick_reasoning(level, cx);
                }
            }
            ModelSetting::Option(id) => {
                self.pick_option(id, choice.value.clone(), choice.default, cx)
            }
        }
        self.setting_menu = None;
        self.setting_bounds = None;
        cx.notify();
    }

    /// Flip a card switch (Fast Mode): selects the card's model first.
    fn toggle_card_option(&mut self, group: SettingGroup, cx: &mut Context<Self>) {
        let ModelSetting::Option(id) = group.id else {
            return;
        };
        let Some(next) = group.choices.into_iter().find(|c| !c.selected) else {
            return;
        };
        self.select_card_model(cx);
        self.pick_option(id, next.value, next.default, cx);
    }

    fn toggle_tray_option(&mut self, group: SettingGroup, cx: &mut Context<Self>) {
        let ModelSetting::Option(id) = group.id else {
            return;
        };
        let Some(next) = group.choices.into_iter().find(|choice| !choice.selected) else {
            return;
        };
        self.cancel_setting_hover();
        self.setting_menu = None;
        self.setting_bounds = None;
        self.pick_option(id, next.value, next.default, cx);
        cx.notify();
    }

    /// Each model setting gets a compact trigger and its own nested choices.
    fn render_traits_sections(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.render_setting_rows(SettingScope::Tray, cx)
    }

    /// Setting triggers for the tray or a hover card. Card rows stay out of
    /// the keyboard cursor, and its switches render separately.
    fn render_setting_rows(&mut self, scope: SettingScope, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        let tray = scope == SettingScope::Tray;
        let base_index = if tray {
            self.model_rows_len(cx)
        } else {
            NO_ACTIVE_ROW / 2
        };
        let (row_id, hover_id, choice_id, key) = if tray {
            (
                "model-setting",
                "model-setting-hover",
                "setting-choice",
                "model",
            )
        } else {
            (
                "card-setting",
                "card-setting-hover",
                "card-setting-choice",
                "card",
            )
        };
        let mut rows = Vec::new();
        let groups = self.scope_groups(scope, cx).into_iter().filter(|g| {
            (tray || !is_toggle(g))
                && (!tray || Self::compact_option_visible(&g.id, &self.compact_hidden_options(cx)))
        });
        for (ix, group) in groups.enumerate() {
            let mode_icon = match &group.id {
                ModelSetting::Option(id) if id.to_ascii_lowercase().contains("context") => {
                    crate::icons::EXPAND_ARROWS
                }
                _ => crate::icons::TUNING,
            };
            if tray
                && self.compact_model_picker(cx)
                && !Self::compact_option_visible(&group.id, &self.compact_hidden_options(cx))
            {
                continue;
            }
            if tray && is_toggle(&group) {
                let on = toggle_group_is_on(&group);
                let label = SharedString::from(group.label.clone());
                let value = group
                    .choices
                    .iter()
                    .find(|choice| choice.selected)
                    .map(|choice| choice.label.clone())
                    .unwrap_or_default();
                let key_group = group.clone();
                rows.push(
                    popover::menu_row_nav(
                        &theme,
                        false,
                        self.active == base_index + ix,
                        format!("model-toggle-{ix}"),
                    )
                    .id(("model-toggle", ix))
                    .role(gpui::Role::Switch)
                    .aria_label(label.clone())
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .tab_index(0)
                    .h(px(30.))
                    .py(px(0.))
                    .gap(px(8.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active = base_index + ix;
                        this.toggle_tray_option(group.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if !event.is_held
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            this.toggle_tray_option(key_group.clone(), cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        crate::icons::icon(mode_icon)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.text_muted)
                            .child(SharedString::from(value)),
                    )
                    .child(crate::settings::widgets::toggle_switch(
                        &theme,
                        on,
                        format!("model-tray-{ix}"),
                    ))
                    .into_any_element(),
                );
                continue;
            }
            let open = self.setting_scope == scope && self.setting_menu.as_ref() == Some(&group.id);
            let value = group
                .choices
                .iter()
                .find(|c| c.selected)
                .map(|c| c.label.clone())
                .unwrap_or_default();
            let id = group.id.clone();
            let outside_id = id.clone();
            let move_id = id.clone();
            let exit_id = id.clone();
            let exit_entity = cx.entity().downgrade();
            let entity = cx.entity().downgrade();
            let mut row = popover::menu_row(
                &theme,
                open || (tray && self.active == base_index + ix),
                format!("{key}-setting-{ix}"),
            )
            .id((row_id, ix))
            .relative()
            .h(px(if self.compact_model_picker(cx) {
                26.0
            } else {
                30.0
            }))
            .py(px(0.0))
            .when(tray, |row| {
                row.h(px(30.))
                    .gap(px(8.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .child(
                        crate::icons::icon(mode_icon)
                            .size(px(14.))
                            .text_color(theme.text_muted),
                    )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if tray {
                    this.active = base_index + ix;
                }
                this.cancel_setting_hover();
                this.setting_menu = None;
                this.setting_bounds = None;
                window.focus(&this.focus, cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down_out(
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    // The trigger dismisses its own child. Elsewhere in the parent,
                    // close this child during capture and let that control receive
                    // the same click. Clicks inside the floating child stay local.
                    if this.setting_scope == scope
                        && this.setting_menu.as_ref() == Some(&outside_id)
                        && !this
                            .setting_bounds
                            .is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        this.cancel_setting_hover();
                        this.setting_menu = None;
                        this.setting_bounds = None;
                        cx.notify();
                    }
                }),
            )
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        let left = bounds.right() + px(244.0) > window.viewport_size().width;
                        let _ = entity.update(cx, |this, cx| {
                            if this.setting_on_left != left {
                                this.setting_on_left = left;
                                cx.notify();
                            }
                        });
                    },
                    move |trigger, _, window, _| {
                        if !open {
                            return;
                        }
                        window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Bubble {
                                return;
                            }
                            let _ = exit_entity.update(cx, |this, cx| {
                                if this.setting_scope != scope
                                    || this.setting_menu.as_ref() != Some(&exit_id)
                                {
                                    return;
                                }
                                if this.setting_hover.contains_pointer(
                                    trigger,
                                    this.setting_bounds,
                                    event.position,
                                    this.setting_on_left,
                                ) {
                                    return;
                                }
                                this.cancel_setting_hover();
                                this.setting_menu = None;
                                this.setting_bounds = None;
                                this.setting_hover.reset();
                                // Do not leave a keyboard-style selection on the
                                // trigger after pointer navigation dismisses it.
                                if tray {
                                    this.active = 0;
                                }
                                cx.notify();
                            });
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(group.label.clone())),
            )
            .child(
                div()
                    .max_w(px(100.0))
                    .truncate()
                    .text_color(theme.text_muted)
                    .child(SharedString::from(value)),
            )
            .child(
                crate::icons::icon(crate::icons::ALT_ARROW_RIGHT)
                    .size(px(12.0))
                    .text_color(theme.text_muted),
            );
            if open {
                let entity = cx.entity().downgrade();
                let menu = popover::popover_card(&theme)
                    .w(px(232.0))
                    .relative()
                    .child(
                        div()
                            .id("model-setting-choices")
                            .max_h(px(240.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.setting_scroll)
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(group.choices.into_iter().enumerate().map(
                                |(choice_ix, choice)| {
                                    popover::menu_row(
                                        &theme,
                                        choice_ix == self.setting_active,
                                        format!("{key}-setting-choice-{ix}-{choice_ix}"),
                                    )
                                    .id((choice_id, choice_ix))
                                    .h(px(30.0))
                                    .py(px(0.0))
                                    .flex_none()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.setting_active = choice_ix;
                                        this.activate_setting_choice(cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(SharedString::from(choice.label))
                                    .child(div().flex_1())
                                    .when(choice.default, |el| el.child(default_badge(&theme)))
                                    .when(
                                        choice.selected,
                                        |el| {
                                            el.child(
                                                crate::icons::icon(crate::icons::CHECK)
                                                    .size(px(14.0))
                                                    .text_color(theme.text),
                                            )
                                        },
                                    )
                                },
                            )),
                    )
                    .child(
                        gpui::canvas(
                            move |bounds, _, cx| {
                                let _ =
                                    entity.update(cx, |this, _| this.setting_bounds = Some(bounds));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    );
                row = row.child(popover::nested_menu(
                    format!("{key}-setting-menu-{ix}"),
                    menu.into_any_element(),
                    self.setting_on_left,
                ));
            }
            // Keep hover ownership on a stable wrapper: menu_row already
            // owns its hover animation, and changing the open row's styling
            // must not reopen a child just dismissed by clicking its trigger.
            rows.push(
                div()
                    .id((hover_id, ix))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            this.hover_setting(
                                scope,
                                id.clone(),
                                base_index + ix,
                                window.mouse_position(),
                                cx,
                            );
                        } else {
                            this.setting_hover.leave(&id);
                        }
                    }))
                    .on_mouse_move(
                        cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                            let current = this
                                .setting_menu
                                .as_ref()
                                .filter(|_| this.setting_scope == scope);
                            let action = this.setting_hover.moved(
                                current,
                                &move_id,
                                event.position,
                                this.setting_bounds,
                                this.setting_on_left,
                            );
                            this.apply_setting_hover(
                                scope,
                                action,
                                move_id.clone(),
                                base_index + ix,
                                event.position,
                                cx,
                            );
                        }),
                    )
                    .child(row)
                    .into_any_element(),
            );
        }
        // The compact panel's own inset already closes the card below the
        // last row; a second one left the bottom twice as deep as the sides.
        let compact = tray && self.compact_model_picker(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .pt(px(popover::CARD_INSET))
            .when(!compact, |el| el.pb(px(popover::CARD_INSET)))
            .children(rows)
            .into_any_element()
    }
}

/// Readable interaction state for the isolated compact-picker fixture.
#[cfg(feature = "compact-picker-fixture")]
pub struct CompactPickerFixtureState {
    pub model_list: bool,
    pub explicit_reasoning: Option<ReasoningLevel>,
    pub reasoning: Option<ReasoningLevel>,
    pub fast: bool,
    pub focused_model: Option<String>,
    pub focused_model_favorite: bool,
}

/// Synthetic catalog and assertions for the isolated compact-picker fixture.
/// None of this is linked into production builds.
#[cfg(feature = "compact-picker-fixture")]
impl Pickers {
    pub fn fixture_compact_catalog(&mut self, cx: &mut Context<Self>) {
        self.config.harness = Some(HarnessId::Codex);
        self.config.model = Some("gpt-5.4".into());
        self.config.reasoning = None;
        self.defaults
            .model_options_mut(HarnessId::Codex, "gpt-5.4")
            .clear();
        self.harnesses = Loadable::Ready(
            serde_json::from_value(serde_json::json!([
                {"id":"codex","name":"Codex","installed":true,"enabled":true,
                 "supportsSteering":true,"steeringMode":"step-boundary","reasoningLevels":[]},
                {"id":"claude-code","name":"Claude Code","installed":true,"enabled":true,
                 "supportsSteering":true,"steeringMode":"step-boundary","reasoningLevels":[]},
                {"id":"zuse","name":"Zuse","installed":true,"enabled":true,
                 "supportsSteering":true,"steeringMode":"step-boundary","reasoningLevels":[]},
                {"id":"devin","name":"Devin","installed":true,"enabled":true,
                 "supportsSteering":true,"steeringMode":"step-boundary","reasoningLevels":[]}
            ]))
            .unwrap(),
        );
        self.models.insert(
            HarnessId::Codex,
            Loadable::Ready(
                serde_json::from_value(serde_json::json!([
                    {
                        "id":"gpt-5.4",
                        "label":"GPT-5.4",
                        "description":"Best for complex coding and reasoning",
                        "reasoningLevels":["low","medium","high","xhigh"],
                        "options":[
                            {"id":"serviceTier","label":"Service tier","defaultChoice":"default",
                             "choices":[{"id":"default","label":"Standard"},{"id":"fast","label":"Fast"}]}
                        ]
                    },
                    {"id":"gpt-5.3-codex","label":"GPT-5.3 Codex",
                     "description":"Optimized for agentic coding",
                     "reasoningLevels":["low","medium","high","xhigh"]},
                    {"id":"gpt-5.2","label":"GPT-5.2","description":"General purpose reasoning",
                     "reasoningLevels":["low","medium","high"]},
                    {"id":"gpt-5.1-codex-mini","label":"GPT-5.1 Codex Mini",
                     "description":"Fast, efficient coding"}
                ]))
                .unwrap(),
            ),
        );
        self.models.insert(
            HarnessId::ClaudeCode,
            Loadable::Ready(
                serde_json::from_value(serde_json::json!([
                    {
                        "id":"opus",
                        "label":"Opus",
                        "description":"Most capable for complex work",
                        "reasoningLevels":["low","medium","high","xhigh","max"],
                        "options":[
                            {"id":"fastMode","label":"Fast mode","defaultChoice":"off",
                             "choices":[{"id":"off","label":"Off"},{"id":"on","label":"On"}]},
                            {"id":"contextWindow","label":"Context window","defaultChoice":"400k",
                             "choices":[{"id":"200k","label":"200K"},{"id":"400k","label":"400K"},
                                        {"id":"600k","label":"600K"},{"id":"800k","label":"800K"},
                                        {"id":"1m","label":"1M"}]}
                        ]
                    },
                    {"id":"sonnet","label":"Sonnet","description":"Fast and capable",
                     "reasoningLevels":["low","medium","high"]},
                    {"id":"haiku","label":"Haiku","description":"Fastest for quick answers"}
                ]))
                .unwrap(),
            ),
        );
        self.models.insert(
            HarnessId::Zuse,
            Loadable::Ready(
                serde_json::from_value(serde_json::json!([
                    {"id":"zuse-balanced","label":"Balanced"},
                    {"id":"auto","label":"Auto"}
                ]))
                .unwrap(),
            ),
        );
        self.models.insert(
            HarnessId::Devin,
            Loadable::Ready(
                serde_json::from_value(serde_json::json!([
                    {"id":"adaptive","label":"Adaptive",
                     "description":"Automatically balances quality and cost"},
                    {
                        "id":"fusion",
                        "label":"Fusion",
                        "description":"A lead model with a sidekick for parallel work",
                        "reasoningLevels":["low","medium","high","xhigh","max"],
                        "options":[
                            {"id":"lead","label":"Lead","defaultChoice":"claude-opus-5-5",
                             "choices":[
                                {"id":"claude-opus-5-5","label":"Claude Opus 5.5"},
                                {"id":"claude-fable-5-2","label":"Claude Fable 5.2"},
                                {"id":"claude-sonnet-5-5","label":"Claude Sonnet 5.5"},
                                {"id":"gpt-6-2-astra","label":"GPT-6.2 Astra"},
                                {"id":"gpt-6-2-sol","label":"GPT-6.2 Sol"},
                                {"id":"gemini-4-neon","label":"Gemini 4 Neon"}
                             ]},
                            {"id":"sidekick","label":"Sidekick","defaultChoice":"swe-2-medium",
                             "choices":[
                                {"id":"swe-2-medium","label":"SWE-2 Medium"},
                                {"id":"swe-2-1-medium","label":"SWE-2.1 Medium"},
                                {"id":"gpt-6-luna-high","label":"GPT-6 Luna High"},
                                {"id":"gpt-6-1-terra-high","label":"GPT-6.1 Terra High"},
                                {"id":"glm-5-2-high","label":"GLM-5.2 High"},
                                {"id":"gpt-5-6-sol-high","label":"GPT-5.6 Sol High"},
                                {"id":"swe-2-high","label":"SWE-2 High"},
                                {"id":"swe-2-flash-max","label":"SWE-2 Flash Max"},
                                {"id":"claude-sonnet-5-5-medium","label":"Claude Sonnet 5.5 Medium"},
                                {"id":"claude-haiku-5-5-medium","label":"Claude Haiku 5.5 Medium"}
                             ]},
                            {"id":"speed","label":"Fast Mode","defaultChoice":"standard",
                             "choices":[
                                {"id":"standard","label":"Standard"},
                                {"id":"fast","label":"Fast"}
                             ]}
                        ]
                    }
                ]))
                .unwrap(),
            ),
        );
        for (harness, model) in [
            (HarnessId::ClaudeCode, "opus"),
            (HarnessId::Codex, "gpt-5.3-codex"),
        ] {
            if !self.defaults.is_favorite(harness, model) {
                self.defaults.toggle_favorite(harness, model);
            }
        }
        self.compact_model_list = false;
        self.compact_keyboard = false;
        self.active = 0;
        self.catalog_rev += 1;
        cx.notify();
    }

    /// Fixture: CLIProxyAPI on this computer (`set_up`), shown as Claude
    /// Code's chosen way, else none.
    pub fn fixture_cliproxyapi(&mut self, set_up: bool, cx: &mut Context<Self>) {
        let Loadable::Ready(list) = &mut self.harnesses else {
            return;
        };
        list.retain(|d| d.id != HarnessId::ClaudeProxy);
        if set_up {
            let mut proxy = list
                .iter()
                .find(|d| d.id == HarnessId::ClaudeCode)
                .cloned()
                .expect("the fixture lists Claude Code");
            proxy.id = HarnessId::ClaudeProxy;
            proxy.name = "CLIProxyAPI".into();
            list.push(proxy);
            let models = self.models.get(&HarnessId::ClaudeCode).cloned();
            if let Some(models) = models {
                self.models.insert(HarnessId::ClaudeProxy, models);
            }
        }
        self.catalog_rev += 1;
        self.model_scope = set_up.then_some(HarnessId::ClaudeCode);
        if set_up {
            self.ways_view
                .insert(HarnessId::ClaudeCode, accounts::Way::Proxy);
        }
        self.model_maker = None;
        self.model_rail = if set_up {
            ModelRail::Harness
        } else {
            ModelRail::All
        };
        cx.notify();
    }

    /// Fixture: highlight the row naming `model`, as hovering it would.
    pub fn fixture_highlight_model(&mut self, model: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.model_rows(cx).iter().position(|r| r.model.id == model) {
            self.active = ix;
            cx.notify();
        }
    }

    /// Open the detail card's inline choice list for `option` (screenshot
    /// fixtures): the same state the select row's click toggles.
    pub fn fixture_open_detail_option(&mut self, option: &str, cx: &mut Context<Self>) {
        if let Some(row) = self.model_rows(cx).get(self.active) {
            let model = row.model.id.to_string();
            self.model_menu.open_option = Some((model, option.to_owned()));
            cx.notify();
        }
    }

    pub fn fixture_compact_state(&self, cx: &App) -> CompactPickerFixtureState {
        let focused = self
            .compact_model_list
            .then(|| self.model_rows(cx).get(self.active).cloned())
            .flatten();
        CompactPickerFixtureState {
            model_list: self.compact_model_list,
            explicit_reasoning: self.config.reasoning,
            reasoning: self.selection(cx).reasoning(),
            fast: self
                .compact_fast_choice(cx)
                .is_some_and(|(_, _, _, fast)| fast),
            focused_model_favorite: focused
                .as_ref()
                .is_some_and(|row| self.defaults.is_favorite(row.harness, &row.model.id)),
            focused_model: focused.map(|row| row.model.id),
        }
    }
}

/// The floating-scrollbar treatment for every picker list
/// ([`popover::rail`] folds the note/hide/metrics/render + pointer listeners
/// into one call): one shared rail state, fed by whichever handle
/// [`Pickers::active_menu_scroll`] resolves for the mounted menu.
impl popover::ScrollRailHost for Pickers {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        &mut self.menu_bar
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        Some(self.active_menu_scroll())
    }
}

/// The "Default" marker beside a section's default choice: a ghost badge —
/// bare muted text, no border or fill (user request).
/// Reasoning plus each offered option, with the current picks marked.
fn build_setting_groups(
    levels: Vec<ReasoningLevel>,
    reasoning: Option<ReasoningLevel>,
    model: Option<&Model>,
    selections: &serde_json::Map<String, serde_json::Value>,
) -> Vec<SettingGroup> {
    let mut groups = Vec::new();
    if !levels.is_empty() {
        let default = default_reasoning(&levels);
        groups.push(SettingGroup {
            id: ModelSetting::Reasoning,
            label: "Reasoning".into(),
            choices: levels
                .into_iter()
                .map(|level| SettingChoice {
                    label: reasoning_label(level).into(),
                    value: String::new(),
                    reasoning: Some(level),
                    selected: reasoning == Some(level),
                    default: default == Some(level),
                })
                .collect(),
        });
    }
    for option in model.map(|m| m.options.as_slice()).unwrap_or_default() {
        if option.choices.is_empty() {
            continue;
        }
        let selected = selections
            .get(&option.id)
            .and_then(|v| v.as_str())
            .unwrap_or(&option.default_choice);
        groups.push(SettingGroup {
            id: ModelSetting::Option(option.id.clone()),
            label: option.label.clone(),
            choices: option
                .choices
                .iter()
                .map(|choice| SettingChoice {
                    label: choice.label.clone(),
                    value: choice.id.clone(),
                    reasoning: None,
                    selected: selected == choice.id,
                    default: option.default_choice == choice.id,
                })
                .collect(),
        });
    }
    groups
}

fn default_badge(theme: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .text_size(crate::typography::text_xs())
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.for_popup().text_muted)
        .child(SharedString::from("Default"))
}

/// Brand mark + optional tint for a harness (the Claude mark keeps its brand
/// orange even on the monochrome surface; the mock harness scripts
/// Claude-flavoured runs, so it wears the Claude mark).
/// Flatten the picker's visible rows for one tab. The QUERY NEVER LEAVES THE
/// VIEWED TAB (user request; the old global search spanned every harness and
/// hid the rail): on a harness tab it ranks that harness's models only, on
/// the favorites tab it ranks the starred set. Without a query, a harness
/// tab lists its catalog stars-first and the favorites tab lists every star.
fn scoped_model_rows<'a>(
    query: &str,
    rail: ModelRail,
    effective: Option<HarnessId>,
    descriptors: &[HarnessDescriptor],
    models_for: impl Fn(HarnessId) -> Option<&'a [Model]>,
    is_favorite: impl Fn(HarnessId, &str) -> bool,
) -> Vec<ModelRowData> {
    let row = |descriptor: &HarnessDescriptor, model: &Model| ModelRowData {
        account_id: None,
        harness: descriptor.id,
        harness_name: SharedString::from(descriptor.name.clone()),
        model: model.clone(),
        selected_only: false,
        ambiguous: false,
    };
    let in_scope = |descriptor: &HarnessDescriptor, model: &Model| match rail {
        ModelRail::All => true,
        ModelRail::Favorites => is_favorite(descriptor.id, &model.id),
        ModelRail::Harness => Some(descriptor.id) == effective,
    };
    if !query.is_empty() {
        // Rank: label prefix < label substring < description hit; stars,
        // then input order, break ties (a field ladder plus a favorite
        // boost, collapsed to our ranks). The description stays
        // in the haystack — opencode's provider attribution ("anthropic")
        // must find its models even inside one tab.
        let mut ranked: Vec<(usize, usize, usize, ModelRowData)> = Vec::new();
        let mut input_ix = 0usize;
        for descriptor in descriptors {
            let Some(models) = models_for(descriptor.id) else {
                continue;
            };
            for model in models {
                if !in_scope(descriptor, model) {
                    continue;
                }
                let by_label = popover::match_rank(query, &model.label);
                let by_description = popover::match_rank(
                    query,
                    &format!(
                        "{} {}",
                        model.description.as_deref().unwrap_or(""),
                        model.label
                    ),
                )
                .map(|rank| rank + 2);
                if let Some(rank) = by_label.into_iter().chain(by_description).min() {
                    let starred = !is_favorite(descriptor.id, &model.id);
                    ranked.push((rank, starred as usize, input_ix, row(descriptor, model)));
                }
                input_ix += 1;
            }
        }
        ranked.sort_by_key(|(rank, unstarred, ix, _)| {
            if rail == ModelRail::All {
                (*unstarred, *rank, *ix)
            } else {
                (*rank, *unstarred, *ix)
            }
        });
        return ranked.into_iter().map(|(_, _, _, row)| row).collect();
    }
    match rail {
        ModelRail::All | ModelRail::Favorites => {
            let mut rows = Vec::new();
            for descriptor in descriptors {
                let Some(models) = models_for(descriptor.id) else {
                    continue;
                };
                for model in models {
                    if rail == ModelRail::All || is_favorite(descriptor.id, &model.id) {
                        rows.push(row(descriptor, model));
                    }
                }
            }
            if rail == ModelRail::All {
                rows.sort_by_key(|row| !is_favorite(row.harness, &row.model.id));
            }
            rows
        }
        ModelRail::Harness => {
            let Some(descriptor) = descriptors.iter().find(|d| Some(d.id) == effective) else {
                return Vec::new();
            };
            let Some(models) = models_for(descriptor.id) else {
                return Vec::new();
            };
            let (starred, rest): (Vec<&Model>, Vec<&Model>) = models
                .iter()
                .partition(|m| is_favorite(descriptor.id, &m.id));
            starred
                .into_iter()
                .chain(rest)
                .map(|model| row(descriptor, model))
                .collect()
        }
    }
}

/// Centered muted note filling an empty model list ("No models found").
fn empty_list_note(theme: &Theme, copy: &str) -> AnyElement {
    div()
        .px(px(8.0))
        .py(px(24.0))
        .text_size(crate::typography::text_xs())
        .text_color(theme.for_popup().text_muted)
        .text_center()
        .child(SharedString::from(copy.to_string()))
        .into_any_element()
}

/// A `ListModels` reply as the rows to offer and the ones the engine marks
/// `hidden` (turned off in Settings). Older engines never mark any.
fn split_hidden_rows(value: serde_json::Value) -> serde_json::Result<(Vec<Model>, Vec<Model>)> {
    let rows: Vec<serde_json::Value> = serde_json::from_value(value)?;
    let (mut shown, mut hidden) = (Vec::new(), Vec::new());
    for row in rows {
        let rows = if row["hidden"] == true {
            &mut hidden
        } else {
            &mut shown
        };
        rows.push(serde_json::from_value(row)?);
    }
    Ok((shown, hidden))
}

/// Display-side model-list hygiene, mirroring the engine's discovery-side
/// fold (`models_from_session`) for catalogs served by OLDER engines (the
/// space's device may run any version): the `default` alias row drops when a
/// real row exists, an orphan `<model>[1m]` variant presents as its base id
/// with the Context Window trait pinned to 1M, and Claude rows adopt the
/// curated catalog's labels so the version number always shows ("Opus 5.5",
/// not the wire's terse "Opus" alias — user request). Idempotent over
/// already-clean lists. The send path recomposes the advertised id from the
/// base + trait (`pick_model_value`), so a folded pick still runs.
pub(crate) fn normalize_model_rows(harness: HarnessId, models: Vec<Model>) -> Vec<Model> {
    fn strip_1m(id: &str) -> Option<&str> {
        id.strip_suffix("[1m]").or_else(|| id.strip_suffix("-1m"))
    }
    fn norm(id: &str) -> String {
        id.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase()
    }
    let catalog = match harness {
        HarnessId::ClaudeCode => zuse_providers::claude::catalog::static_models(),
        _ => Vec::new(),
    };
    // Curated label for an id: exact normalized match, else — for bare
    // alphabetic aliases like `opus` — the first (flagship-ordered) family
    // row. Versioned foreign ids never fuzzy-match.
    let curated_label = |id: &str| -> Option<String> {
        let id_norm = norm(id);
        if let Some(row) = catalog.iter().find(|m| norm(&m.id) == id_norm) {
            return Some(row.label.clone());
        }
        (!id_norm.is_empty() && id_norm.chars().all(|c| c.is_ascii_alphabetic()))
            .then(|| catalog.iter().find(|m| norm(&m.id).contains(&id_norm)))
            .flatten()
            .map(|m| m.label.clone())
    };
    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    let has_real = ids.iter().any(|id| !id.eq_ignore_ascii_case("default"));
    models
        .into_iter()
        .filter_map(|mut model| {
            if has_real && model.id.eq_ignore_ascii_case("default") {
                return None;
            }
            if let Some(base) = strip_1m(&model.id.clone()) {
                if ids.iter().any(|other| other == base) {
                    // The bare base is listed too — the engine already gave
                    // it the Context Window trait; the variant row is noise.
                    return None;
                }
                model.id = base.to_string();
                // "Opus (1M context)" → "Opus".
                if let Some(at) = model.label.rfind(" (")
                    && model.label.ends_with(')')
                {
                    model.label.truncate(at);
                    while model.label.ends_with(' ') {
                        model.label.pop();
                    }
                }
                if !model.options.iter().any(|o| o.id == "contextWindow") {
                    model.options.push(zuse_protocol::ModelOption {
                        id: "contextWindow".into(),
                        label: "Context Window".into(),
                        choices: vec![
                            zuse_protocol::ModelOptionChoice {
                                id: "200k".into(),
                                label: "200K".into(),
                            },
                            zuse_protocol::ModelOptionChoice {
                                id: "1m".into(),
                                label: "1M".into(),
                            },
                        ],
                        default_choice: "1m".into(),
                    });
                }
            }
            if let Some(label) = curated_label(&model.id) {
                model.label = label;
            }
            Some(model)
        })
        .collect()
}

/// The agent's product name, as status lines and update notices say it.
pub(crate) fn entry(
    harness: HarnessId,
    options: &serde_json::Map<String, serde_json::Value>,
) -> HarnessId {
    let proxied = options
        .get(zuse_providers::claude::CONNECTION_OPTION)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|c| c.starts_with(zuse_providers::claude::PROXY_CONNECTION));
    if harness == HarnessId::ClaudeCode && proxied {
        HarnessId::ClaudeProxy
    } else {
        harness
    }
}

pub(crate) fn chat_provider(config: &ChatConfig) -> HarnessId {
    entry(config.harness, &config.model_options)
}

pub(crate) fn to_wire(
    harness: &mut HarnessId,
    options: &mut serde_json::Map<String, serde_json::Value>,
) {
    use zuse_providers::claude::{CONNECTION_OPTION, DIRECT_CONNECTION, PROXY_CONNECTION};
    match harness {
        HarnessId::ClaudeProxy => {
            *harness = HarnessId::ClaudeCode;
            options.remove(accounts::OPTION);
            options.insert(CONNECTION_OPTION.into(), PROXY_CONNECTION.into());
        }
        HarnessId::ClaudeCode if options.contains_key(accounts::OPTION) => {
            options.remove(CONNECTION_OPTION);
        }
        HarnessId::ClaudeCode => {
            options
                .entry(CONNECTION_OPTION)
                .or_insert(DIRECT_CONNECTION.into());
        }
        _ => {}
    }
}

/// How the model picker names CLIProxyAPI: one of Claude Code's ways to run.
pub(crate) const PROXY_ENTRY_NAME: &str = "Claude Code · CLIProxyAPI";

pub(crate) fn harness_display_name(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::ClaudeCode => "Claude Code",
        HarnessId::Codex => "Codex",
        HarnessId::Cursor => "Cursor",
        HarnessId::Devin => "Devin",
        HarnessId::Grok => "Grok",
        HarnessId::Hermes => "Hermes",
        HarnessId::Pi => "Pi",
        HarnessId::OhMyPi => "Oh My Pi",
        HarnessId::Muse => "Muse Code",
        HarnessId::ClaudeProxy => "CLIProxyAPI",
        HarnessId::Opencode => "OpenCode",
        HarnessId::Antigravity => "Antigravity",
        HarnessId::Gemini => "Gemini CLI",
        HarnessId::Kiro => "Kiro CLI",
        HarnessId::Zuse => "Zuse",
        HarnessId::Mock => "Mock",
        HarnessId::CustomAcp(_) => "ACP agent",
    }
}

pub(crate) fn harness_brand_icon(harness: HarnessId) -> (&'static str, Option<gpui::Hsla>) {
    match harness {
        HarnessId::Zuse => (
            crate::icons::ZUSE_LOGO,
            Some(zuse_viewport::palette::rgb(0x89ca21).into()),
        ),
        HarnessId::Gemini => (crate::icons::GEMINI_MARK, Some(gpui::rgb(0x4285f4).into())),
        HarnessId::Kiro => (crate::icons::KIRO_MARK, Some(gpui::rgb(0x9b6df3).into())),
        HarnessId::CustomAcp(id) if id.as_str() == "acp-gemini" => {
            (crate::icons::GEMINI_MARK, Some(gpui::rgb(0x4285f4).into()))
        }
        HarnessId::CustomAcp(_) => (crate::icons::TERMINAL, None),
        HarnessId::ClaudeCode | HarnessId::Mock => (
            crate::icons::CLAUDE_MARK,
            Some(crate::icons::claude_brand()),
        ),
        HarnessId::ClaudeProxy => (crate::icons::CLAUDE_MARK, None),
        HarnessId::Codex => (crate::icons::CODEX_MARK, Some(gpui::rgb(0x8b5cf6).into())),
        HarnessId::Cursor => (crate::icons::CURSOR_MARK, None),
        // Cognition's mark (the Devin product icon), monochrome.
        HarnessId::Devin => (crate::icons::DEVIN_MARK, None),
        // Monochrome mark, tinted by the surface like OpenAI's.
        HarnessId::Grok => (crate::icons::GROK_MARK, None),
        // Nous Research's mark (the Hermes product icon), monochrome.
        HarnessId::Hermes => (crate::icons::HERMES_MARK, None),
        HarnessId::Pi => (crate::icons::PI_MARK, None),
        // omp's own gradient pi mark (brand colours baked into the asset).
        HarnessId::OhMyPi => (crate::icons::OMP_MARK, None),
        // The Meta symbol Muse Code ships under, monochrome.
        HarnessId::Muse => (crate::icons::MUSE_MARK, None),
        // The pixel-"o" from opencode's wordmark (their favicon), monochrome.
        HarnessId::Opencode => (crate::icons::OPENCODE_MARK, None),
        HarnessId::Antigravity => (crate::icons::ANTIGRAVITY_MARK, None),
    }
}

/// `ZUSE_HARNESS=mock` (the e2e/dev rig) opts the mock harness into the UI;
/// production launches never set it, so the mock never surfaces there.
fn mock_harness_enabled() -> bool {
    std::env::var("ZUSE_HARNESS").ok().as_deref().map(str::trim) == Some("mock")
}

/// Production pickers AND chip resolution hide the mock harness — the
/// registry always lists it, but it must never surface in real UI (neither in
/// the picker rail nor as the eager default the chips resolve against).
/// `ZUSE_HARNESS=mock` shows it; otherwise it only remains when it's
/// literally all there is (a dev build with no real harness registered).
pub fn visible_harnesses(list: &[HarnessDescriptor]) -> Vec<HarnessDescriptor> {
    visible_harnesses_impl(list, mock_harness_enabled())
}

fn visible_harnesses_impl(list: &[HarnessDescriptor], allow_mock: bool) -> Vec<HarnessDescriptor> {
    if allow_mock {
        return list.to_vec();
    }
    let real: Vec<HarnessDescriptor> = list
        .iter()
        .filter(|d| d.id != HarnessId::Mock)
        .cloned()
        .collect();
    if real.is_empty() { list.to_vec() } else { real }
}

/// What the composer actually offers: [`visible_harnesses`] narrowed to the
/// catalog device's enabled set AND installed CLIs (Settings → Providers is
/// per-device state, so a space on another device follows THAT device's
/// toggles; a default-enabled agent whose CLI is missing would only
/// manufacture NotInstalled errors at send, and one that needs a login it
/// doesn't have would only fail on auth). The dev-rig mock opt-in
/// survives the filter. There is NO fallback: a catalog where nothing is
/// both enabled and installed offers nothing, and the composer surfaces the
/// no-agents empty state + blocks new sends — resurrecting descriptors that
/// can only fail with NotInstalled is the #128 bug.
pub fn offered_harnesses(list: &[HarnessDescriptor]) -> Vec<HarnessDescriptor> {
    offered_harnesses_impl(list, mock_harness_enabled())
}

/// Agents whose models now run inside the Zuse agent on the same sign-in.
/// Chats already using them keep them; new chats are not offered them.
pub(crate) const RUN_THROUGH_ZUSE: [HarnessId; 2] = [HarnessId::Codex, HarnessId::Grok];

fn offered_harnesses_impl(list: &[HarnessDescriptor], allow_mock: bool) -> Vec<HarnessDescriptor> {
    runnable_harnesses_impl(list, allow_mock, true)
}
fn runnable_harnesses_impl(
    list: &[HarnessDescriptor],
    allow_mock: bool,
    migrate: bool,
) -> Vec<HarnessDescriptor> {
    let replacement = list.iter().any(|d| {
        d.id == HarnessId::Zuse && d.installed && zuse_engine::registry::descriptor_enabled(d)
    });
    visible_harnesses_impl(list, allow_mock)
        .into_iter()
        .filter(|d| {
            (!migrate || !replacement || !RUN_THROUGH_ZUSE.contains(&d.id))
                && d.installed
                // An agent that only runs signed in, without a login (or a
                // key standing in for one), would only fail at send.
                && (d.signed_in != Some(false) || d.id == HarnessId::ClaudeProxy)
                && (zuse_engine::registry::descriptor_enabled(d)
                    || (allow_mock && d.id == HarnessId::Mock))
        })
        .collect()
}

// Tabs and search consume 80px, with 2px reserved for the card border.
// Keep one model row where possible; long option stacks scroll in the tray.
/// The model card's fixed chrome: the bordered search header (10px padding
/// around a 32px field, plus its hairline), the effort slider band and the
/// card border.
const MODEL_MENU_CHROME: f32 = 120.0;

/// Model picker rows, rail items and the search field share one radius.
const MODEL_ROW_RADIUS: f32 = 7.0;

/// The selected model row / provider treatment: a lime-tinted wash and ring.
fn model_selected<E: Styled>(el: E, theme: &Theme) -> E {
    el.bg(theme.accent.opacity(0.12))
        .shadow(vec![gpui::BoxShadow {
            color: theme.accent.opacity(0.2),
            offset: gpui::point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(1.0),
            inset: true,
        }])
}

/// The lime check marking the selected model row.
fn model_check(theme: &Theme) -> gpui::Svg {
    crate::icons::icon(crate::icons::CHECK)
        .size(px(14.0))
        .flex_none()
        .text_color(theme.accent)
}

fn model_menu_height(setting_count: usize) -> f32 {
    let tray = if setting_count == 0 {
        0.0
    } else {
        (setting_count as f32 * 32.0 + 7.0).min(236.0)
    };
    MODEL_MENU_CHROME + 216.0 + tray
}

fn model_menu_budgets(height: f32, setting_count: usize) -> (f32, f32) {
    let body = (height - MODEL_MENU_CHROME).max(0.0);
    let desired_tray = if setting_count == 0 {
        0.0
    } else {
        (setting_count as f32 * 32.0 + 7.0).min(236.0)
    };
    let tray = desired_tray.min((body - 30.0).max(0.0));
    // The list absorbs changes in tray height, keeping the card's top edge
    // and search field stationary while choosing models and options.
    (body - tray, tray)
}

/// Chip text while the chip's width animates: clipped rather than
/// ellipsized (an ellipsis would flicker in and out each frame), with the
/// clip edge faded so a half-shown glyph never ends in a hard cut. The ramp
/// is as wide as the hidden text, so it is zero exactly at the clip edge.
fn resizing_chip_text(
    id: SharedString,
    shrink: f32,
    color: Option<gpui::Hsla>,
    text: SharedString,
) -> AnyElement {
    let overflow = gpui::ScrollHandle::new();
    crate::edge_fade::edge_faded(
        16.0,
        false,
        false,
        div()
            .id(id)
            .flex_shrink(shrink)
            .min_w_0()
            .overflow_hidden()
            .track_scroll(&overflow)
            .flex()
            .when_some(color, |el, color| el.text_color(color))
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .child(SensitiveText::new(text)),
            ),
    )
    .fade_right(true)
    .fade_scroll_x(&overflow)
    .into_any_element()
}

/// Fast mode's `(on, off)` choices, whatever form a harness gives it: a
/// `fastMode`/`fast_mode` on/off toggle (Claude), Cursor's `fast` true/false,
/// or a tier/speed option offering `fast` (Codex, Devin). Off is the default
/// when fast isn't, else the other choice — Cursor runs some models fast by
/// default. Every model then gets the same fast-mode UI.
fn fast_mode_values(option: &zuse_protocol::ModelOption) -> Option<(&str, &str)> {
    // A switch cannot represent a third tier; keep the full option menu.
    if option.choices.len() != 2 {
        return None;
    }
    let has = |id: &str| option.choices.iter().any(|choice| choice.id == id);
    let on = if matches!(option.id.as_str(), "fastMode" | "fast_mode") && has("on") {
        "on"
    } else if option.id == "fast" && has("true") {
        "true"
    } else if has("fast") {
        "fast"
    } else {
        return None;
    };
    let off = if option.default_choice != on && has(&option.default_choice) {
        option.default_choice.as_str()
    } else {
        option
            .choices
            .iter()
            .map(|choice| choice.id.as_str())
            .find(|id| *id != on)?
    };
    Some((on, off))
}

/// Attach the model menu to the trigger's trailing edge.
fn attach_overlay_end(
    chip: gpui::Stateful<gpui::Div>,
    overlay: &mut Option<(PickerKind, AnyElement)>,
    kind: PickerKind,
    id: &'static str,
    closing: (Option<std::time::Instant>, bool),
    self_frosted: bool,
    layer: usize,
) -> gpui::Stateful<gpui::Div> {
    if overlay.as_ref().is_some_and(|(k, _)| *k == kind)
        && let Some((_, element)) = overlay.take()
    {
        // The reference menu frosts its list and detail cards one by one, so
        // the empty corner beside the shorter card stays clear.
        return chip.relative().child(match (closing.1, self_frosted) {
            (true, false) => popover::anchored_menu_below_end(id, element, closing.0),
            (false, false) => popover::anchored_menu_above_end(id, element, closing.0),
            (true, true) => popover::anchored_menu_below_end_bare(id, element, closing.0, layer),
            (false, true) => popover::anchored_menu_above_end_bare(id, element, closing.0, layer),
        });
    }
    chip
}

fn attach_creation_overlay(
    chip: gpui::Stateful<gpui::Div>,
    overlay: &mut Option<(PickerKind, AnyElement)>,
    kind: PickerKind,
    id: &'static str,
    closing: (Option<std::time::Instant>, bool),
) -> gpui::Stateful<gpui::Div> {
    if overlay.as_ref().is_some_and(|(k, _)| *k == kind)
        && let Some((_, element)) = overlay.take()
    {
        return chip.relative().child(if closing.1 {
            popover::anchored_menu_below(id, element, closing.0)
        } else {
            popover::anchored_menu_above(id, element, closing.0)
        });
    }
    chip
}

impl Render for Pickers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        // A ZUSE_OPEN_PICKER popover never went through `toggle`, so claim
        // its keyboard focus here (re-claim until it sticks — the shell's
        // first-paint fallback focuses the composer after our first render).
        if self.boot_focus_pending {
            match self.open_kind() {
                Some(PickerKind::Branch) => {
                    self.search.update(cx, |input, cx| {
                        input.set_placeholder("Search refs…", cx);
                    });
                    let handle = self.search.read(cx).focus_handle(cx);
                    if handle.is_focused(window) {
                        self.boot_focus_pending = false;
                    } else {
                        window.focus(&handle, cx);
                    }
                }
                Some(_) => {
                    if self.focus.is_focused(window) {
                        self.boot_focus_pending = false;
                    } else {
                        window.focus(&self.focus, cx);
                    }
                }
                None => self.boot_focus_pending = false,
            }
        }

        let focus_on_mount = std::mem::take(&mut self.focus_on_mount) && self.is_open();
        if focus_on_mount {
            // The frame exists even when loading/error/empty content omits
            // the input. Claim it during mount, after any pre-frame shell
            // recovery has handled the old dispatch tree.
            window.focus(&self.focus, cx);
        }
        if self.is_open() {
            let search = self.search.focus_handle(cx);
            let frame = self.focus.clone();
            let autofocus_search = self.open_kind() != Some(PickerKind::HarnessModel);
            window.defer(cx, move |window, cx| {
                let has_search = frame.contains(&search, window);
                if autofocus_search && focus_on_mount && frame.is_focused(window) && has_search {
                    // Transfer to the filter only once it is actually mounted.
                    window.focus(&search, cx);
                } else if search.is_focused(window) && !has_search {
                    // Loading, empty, and error states can omit the search box.
                    // Keep Escape/arrow keys on the mounted menu in those states.
                    window.focus(&frame, cx);
                }
            });
        }

        // Resolve the selected model before opening a picker. Unselected
        // agents wait until the picker is actually needed.
        self.ensure_harnesses(false, cx);
        self.prefetch_models(false, cx);
        // A popover opened data-side (ZUSE_OPEN_PICKER) never went through
        // `toggle`, so kick its loads here (all ensure_* are idempotent).
        if matches!(
            self.open_kind(),
            Some(PickerKind::Branch) | Some(PickerKind::Checkout)
        ) && matches!(self.refs, Loadable::Idle)
        {
            self.ensure_refs(false, cx);
        }
        // Chip shows the model's display name alone (zuse `modelText`); the
        // harness reads from the brand mark beside it. Never "Default model":
        // before the catalog lands the remembered label (or the configured id)
        // names the pick; the loaded list then resolves it to a concrete row.
        // No-agents state: nothing runnable resolved (and the catalog is
        // loaded, so that's a conclusion, not a loading gap) — the chip says
        // so instead of wearing a brand mark for an agent that can't run.
        self.settings_model.window = Some(window.window_handle());
        let selection = self.selection(cx);
        let no_agents = selection.no_agents() && selection.harness.is_none();
        // An offline computer sends no catalog, so nothing waits on one.
        let offline = self.state.read(cx).computer_offline();
        let model_name = match selection.name() {
            ModelName::Loading if offline => ModelName::None { no_agents: false },
            name => name,
        };
        let model_label: SharedString = if let Some(pending) = self.settings_model.pending {
            pending.into()
        } else if let Some(saved) = selection.saved_label() {
            match saved {
                run_selection::SavedLabel::Named(label) => label.into(),
                run_selection::SavedLabel::AgentDefault => "Agent default".into(),
                run_selection::SavedLabel::SessionAgent => "Session agent".into(),
            }
        } else if self.is_automation() && self.selection(cx).model_id.is_none() {
            "Agent default".into()
        } else {
            match &model_name {
                ModelName::Named(label) => label.clone().into(),
                ModelName::None { no_agents: true } => "No agents available".into(),
                // Only credit-billed models remain: they are never picked for the user.
                ModelName::None { .. } if selection.harness.is_some() => "Choose a model".into(),
                ModelName::Loading | ModelName::None { .. } => SharedString::default(),
            }
        };
        let model_label = match selection.model {
            Some(model)
                if !self.is_settings_model() && model_label.as_ref() == model.label.as_str() =>
            {
                model_menu::display_label(model).0.to_owned().into()
            }
            _ => model_label,
        };
        let model_label = if !self.is_settings_model()
            && !model_label.is_empty()
            && let Some(account) = self.selected_account_label(cx)
        {
            // A long account name is cut off, never the model's.
            format!("{model_label} · {account}").into()
        } else {
            model_label
        };
        // Harness unknown while the catalog resolves: the pixel-glyph loader
        // instead of guessing a brand mark.
        let chip_icon_loading = self.title.is_none()
            && selection.harness.is_none()
            && !no_agents
            && !offline
            && selection.catalog().harnesses_loading();
        // Harness known but nothing names the model yet (fresh install, no
        // remembered pick): a ghost label instead of a bare icon.
        let chip_label_loading =
            !self.is_automation() && self.title.is_none() && model_name == ModelName::Loading;
        let chip_harness = selection.chip_harness();
        let harness_icon: (&'static str, Option<gpui::Hsla>) = match chip_harness {
            // The Zuse agent shows the model's maker, never a mark of its own.
            Some(HarnessId::Zuse) => match selection.model {
                Some(model) => ModelGroup::of(HarnessId::Zuse, model).icon(),
                None => (crate::icons::CHAT_ROUND_LINE, Some(theme.text_muted)),
            },
            Some(harness) => harness_brand_icon(harness),
            None if self.title.is_some() || offline => {
                (crate::icons::CHAT_ROUND_LINE, Some(theme.text_muted))
            }
            None if no_agents => (crate::icons::TERMINAL, Some(theme.text_muted)),
            None => (
                crate::icons::CLAUDE_MARK,
                Some(crate::icons::claude_brand()),
            ),
        };
        // The chip names the model and its effort only; the other options
        // (context, fast mode, ...) live in the popover. The effort always
        // reads in the muted second tone, default or not (user request).
        // Render the open popover's body first (mutable borrow), then the
        // chips. Branch/Checkout render in the new-session context tray (see
        // `render_new_thread_git_selectors`), not here.
        let closing = (self.open.closing_since(), self.menu_geometry().below);
        let self_frosted = self.compact_model_picker(cx);
        let mut overlay: Option<(PickerKind, AnyElement)> = match self.mounted_kind() {
            // Context-tray pickers — their popovers mount up there.
            Some(PickerKind::Branch)
            | Some(PickerKind::Checkout)
            | Some(PickerKind::Space)
            | Some(PickerKind::Device) => None,
            Some(PickerKind::HarnessModel) => {
                let menu = if self.compact_model_picker(cx) {
                    self.render_compact_menu(window, cx)
                } else {
                    let content = self.render_harness_model_popover(window, cx);
                    self.popover_frame_flush(380.0, content, cx)
                };
                Some((PickerKind::HarnessModel, menu))
            }
            None => None,
        };
        let drawn = std::mem::take(self.drawn_notices.get_mut());
        if self.is_open()
            && [&self.retry_focus, &self.proxy_settings_focus]
                .into_iter()
                .any(|notice| notice.is_focused(window) && !drawn.contains(notice))
        {
            window.focus(&self.focus, cx);
        }

        // The composer places this model chip beside microphone and Send:
        // brand icon + model name, then the effort as the chip's muted second
        // tone — the ladder's level, else an effort option's choice (Cursor).
        // None for the title picker (titles always run at minimal reasoning).
        let fast = !self.is_settings_model()
            && self.selection(cx).model.is_some_and(|model| {
                model.options.iter().any(|option| {
                    fast_mode_values(option).is_some_and(|(on, _)| {
                        self.resolved(cx)
                            .model_options
                            .get(&option.id)
                            .and_then(|value| value.as_str())
                            .unwrap_or(&option.default_choice)
                            == on
                    })
                })
            });
        // One trigger: the model, then its reasoning level in the muted
        // second tone. The level is set in the picker's detail card.
        let effort_label = self.chip_reasoning_label(cx);
        let chip_width = self.model_chip_width(
            window,
            &model_label,
            effort_label.as_ref(),
            chip_label_loading,
            fast,
            cx,
        );
        let model_chip = self
            .trigger_chip(
                PickerKind::HarnessModel,
                model_label,
                true,
                Some(harness_icon),
                chip_icon_loading,
                chip_label_loading,
                effort_label.map(|label| (label, None)),
                &theme,
                cx,
            )
            .when(fast, |chip| {
                chip.child(motion::fast_tier(
                    "composer-fast-tier",
                    div().flex_none().child(
                        crate::icons::icon(crate::icons::FAST_TIER_BOLD)
                            .size(px(13.0))
                            .text_color(theme.accent),
                    ),
                ))
            })
            .child(
                crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                    .size(px(12.0))
                    .ml_auto()
                    .text_color(theme.text_muted),
            );
        let automation_open = self.is_automation() && self.is_open();
        let in_dialog = self.in_dialog();
        let model_chip = model_chip
            .w(px(chip_width))
            .when(self.is_automation(), |view| {
                view.track_focus(&self.settings_model.trigger)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if this.settings_model.trigger.is_focused(window)
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                            && !event.keystroke.modifiers.modified()
                        {
                            window.prevent_default();
                            this.toggle(PickerKind::HarnessModel, window, cx);
                            cx.stop_propagation();
                        }
                    }))
            })
            // A dialog field, like the ones beside it.
            .when(in_dialog, |view| {
                use zuse_viewport::onboarding::look;
                view.w_full()
                    .max_w_full()
                    .h(px(look::CONTROL_HEIGHT))
                    .gap(px(10.))
                    .px(px(12.))
                    .rounded(px(look::RADIUS))
                    .border_1()
                    .border_color(if automation_open {
                        theme.border_strong
                    } else {
                        look::hairline()
                    })
                    .bg(look::surface())
                    .hover(|view| view.bg(theme.element_hover.opacity(0.5)))
                    .focus_visible(|view| view.border_color(theme.accent))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .text_size(px(14.))
                    .role(gpui::Role::ComboBox)
                    .aria_label("Model")
            })
            // An automation editor field: the form's select trigger, full width.
            .when(
                self.is_automation() && !self.is_cloud_choice() && !in_dialog,
                |view| {
                    let fill = crate::settings::widgets::select_fill(&theme, automation_open);
                    let lifted = crate::settings::widgets::select_fill(&theme, true);
                    view.w_full()
                        .max_w_full()
                        .h(px(crate::settings::widgets::SELECT_HEIGHT))
                        .pl(px(10.))
                        .pr(px(8.))
                        .rounded(px(7.))
                        .bg(fill)
                        .hover(move |view| view.bg(lifted))
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_size(crate::typography::text_xs())
                        .role(gpui::Role::Button)
                        .focus_visible(|view| view.border_1().border_color(theme.border_strong))
                        .aria_label("Automation model")
                },
            )
            // A settings row's select (Slack's agent): the settings select
            // look, filling the row's control column.
            .when(self.is_cloud_choice() && !in_dialog, |view| {
                view.w_full()
                    .max_w_full()
                    .h(px(28.))
                    .pl(px(10.))
                    .pr(px(8.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(zuse_viewport::palette::tone(
                        gpui::hsla(128. / 360., 0.05, 0.17, 1.),
                        gpui::hsla(112. / 360., 0.12, 0.82, 1.),
                    ))
                    .bg(zuse_viewport::settings_style::card_bg())
                    .hover(|view| view.bg(theme.settings_frame_bg()))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .text_size(px(12.))
                    .role(gpui::Role::ComboBox)
                    .aria_label("Agent for Slack tasks")
            })
            .when(self.is_settings_model(), |view| {
                view.w(px(256.))
                    .max_w(window.viewport_size().width * 0.4)
                    .h(px(28.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(zuse_viewport::palette::tone(
                        gpui::hsla(128. / 360., 0.05, 0.17, 1.),
                        gpui::hsla(112. / 360., 0.12, 0.82, 1.),
                    ))
                    .bg(zuse_viewport::settings_style::card_bg())
                    .font_weight(gpui::FontWeight::NORMAL)
                    .text_size(px(12.))
                    .hover(|view| view.bg(theme.settings_frame_bg()))
                    .track_focus(&self.settings_model.trigger)
                    .aria_label(if self.settings_model.defaults {
                        crate::localization::text("onboarding-defaults_default_model", cx)
                    } else {
                        ("Thread naming model").to_string()
                    })
                    .when(self.settings_model.pending.is_some(), |view| {
                        view.opacity(0.6)
                    })
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if this.settings_model.trigger.is_focused(window)
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            this.toggle(PickerKind::HarnessModel, window, cx);
                            cx.stop_propagation();
                        }
                    }))
            });
        // Both presentations align to the chip's trailing edge beside Send.
        let model_chip = attach_overlay_end(
            model_chip,
            &mut overlay,
            PickerKind::HarnessModel,
            "model-popover",
            closing,
            self_frosted,
            // Above the dialog, which is itself on layer 2.
            if in_dialog { 3 } else { 1 },
        );
        div()
            .flex()
            .flex_row()
            .items_center()
            // Shrinkable under row pressure, like the footer chips: the chip's
            // own `min_w_0().truncate()` label/suffix only engage when this
            // cluster is allowed to give up width — `flex_none` here let the
            // labels paint over the attach/send buttons at narrow widths
            // instead of truncating (user report).
            .min_w_0()
            .when(self.is_automation(), |row| row.w_full())
            .gap(px(4.0))
            .child(model_chip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::Model;

    #[test]
    fn target_catalog_keeps_agents_without_a_runnable_replacement() {
        let agents = vec![
            descriptor(HarnessId::Codex, "Codex"),
            descriptor(HarnessId::Grok, "Grok"),
        ];
        assert_eq!(offered_harnesses_impl(&agents, false).len(), 2);
        let mut catalog = agents;
        catalog.push(descriptor(HarnessId::Zuse, "Zuse"));
        let offered = offered_harnesses_impl(&catalog, false);
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].id, HarnessId::Zuse);
        catalog[2].enabled = Some(false);
        assert_eq!(offered_harnesses_impl(&catalog, false).len(), 2);
        catalog[2].enabled = Some(true);
        catalog[2].installed = false;
        assert_eq!(offered_harnesses_impl(&catalog, false).len(), 2);
    }

    #[test]
    fn credit_rows_say_unlimited_only_when_the_plan_covers_them() {
        let mut covered = bare_model("managed/qwen/qwen4-35b-a3b", "Qwen");
        assert_eq!(payment_badge(&covered).unwrap().0, "Credits");
        covered.unlimited = true;
        assert_eq!(payment_badge(&covered).unwrap().0, "Unlimited");
        let mut subscription = bare_model("claude-sonnet-5", "Sonnet");
        subscription.unlimited = true;
        assert!(payment_badge(&subscription).is_none());
    }

    #[test]
    fn this_computer_lists_no_credit_models_but_the_unlimited_ones() {
        let mut unlimited = bare_model("managed/qwen4-35b-a3b", "Qwen4 35B");
        unlimited.unlimited = true;
        let mut closed = bare_model("managed/claude-sonnet-5", "Sonnet");
        closed.unlimited = true;
        let rows = vec![
            bare_model("managed/kimi-k3", "Kimi K3"),
            unlimited,
            closed,
            bare_model("claude-sonnet-5", "Sonnet"),
        ];
        let ids = |placement| {
            let mut rows = rows.clone();
            offered_rows(placement, &mut rows);
            rows.into_iter().map(|row| row.id).collect::<Vec<_>>()
        };
        // Local: no credit model; an Unlimited open model only; never a
        // closed model, even marked Unlimited.
        assert_eq!(
            ids(Placement::Local),
            vec!["managed/qwen4-35b-a3b", "claude-sonnet-5"]
        );
        // Cloud keeps the full credit list.
        assert_eq!(ids(Placement::Cloud).len(), 4);
    }

    #[test]
    fn without_the_add_on_this_computer_lists_no_credit_model_at_all() {
        // What an engine lists without the add-on, or an older engine.
        let mut rows = vec![
            bare_model("managed/kimi-k3", "Kimi K3"),
            bare_model("managed/qwen4-35b-a3b", "Qwen4 35B"),
        ];
        offered_rows(Placement::Local, &mut rows);
        assert!(rows.is_empty());
    }

    pub(super) fn bare_model(id: &str, label: &str) -> Model {
        Model {
            id: id.into(),
            label: label.into(),
            description: None,
            reasoning_levels: Vec::new(),
            options: Vec::new(),
            unlimited: false,
        }
    }

    pub(super) fn descriptor(id: HarnessId, name: &str) -> HarnessDescriptor {
        HarnessDescriptor {
            id,
            name: name.into(),
            installed: true,
            can_install: false,
            enabled: Some(true),
            reasoning_levels: Vec::new(),
            steering_mode: zuse_protocol::SteeringMode::StepBoundary,
            supports_steering: false,
            signed_in: None,
            claude_default: false,
        }
    }
    /// Until its computer lists an Intern's chat, a message there carries
    /// the Intern's settings, all of them: agent, model, effort, options and
    /// access. None is this composer's last pick, made in another chat.
    #[gpui::test]
    fn an_unlisted_intern_chat_takes_every_setting_from_the_intern(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let picker = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.interns = vec![
                    serde_json::from_value(serde_json::json!({
                        "id":"release","revision":1,"status":"active",
                        "config":{"name":"Release","purpose":"","homeDeviceId":"local",
                            "repositories":[],
                            "coordinatorModel":{"harness":"codex","model":"gpt-6.1-sol",
                                "modelOptions":{"serviceTier":"fast"}},
                            "workerDeviceId":"local","maxConcurrentWorkers":1,"maxFollowups":1},
                        "coordinatorChatId":"c","previousCoordinatorChats":[],"workers":[],
                        "decisions":[]
                    }))
                    .unwrap(),
                ];
                state.local_device_id = Some("local".into());
                state.selected_chat = Some("c".into());
                state
            });
            Pickers::new(state, cx)
        });
        picker
            .update(cx, |picker, _, cx| {
                // What this composer last ran with, in another chat.
                picker.config.harness = Some(HarnessId::ClaudeCode);
                picker.config.model = Some("opus".into());
                picker.config.reasoning = Some(ReasoningLevel::High);
                picker.config.sandbox = Some(SandboxLevel::WorkspaceWrite);
                picker.config.plan = true;
                picker
                    .defaults
                    .model_options_mut(HarnessId::ClaudeCode, "opus")
                    .insert("contextWindow".into(), "1m".into());
                picker
                    .defaults
                    .model_options_mut(HarnessId::Codex, "gpt-6.1-sol")
                    .insert("contextWindow".into(), "1m".into());
                let resolved = picker.resolved(cx);
                let options = serde_json::json!({"serviceTier":"fast"});
                assert_eq!(resolved.harness, Some(HarnessId::Codex));
                assert_eq!(resolved.model.as_deref(), Some("gpt-6.1-sol"));
                assert_eq!(resolved.reasoning, None);
                assert_eq!(serde_json::Value::Object(resolved.model_options), options);
                assert_eq!(resolved.sandbox, SandboxLevel::Auto);
                assert!(!resolved.plan);
            })
            .unwrap();
    }

    #[gpui::test]
    fn changing_destination_revalidates_the_model_draft_and_rail(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::composer::init(cx, Default::default());
        });
        let picker = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.apply_cloud_account(serde_json::json!({"user":{"id":"actor"},"orgId":null}));
                state
            });
            Pickers::new(state, cx)
        });
        picker
            .update(cx, |picker, _, cx| {
                picker.harnesses = Loadable::Ready(vec![
                    descriptor(HarnessId::Codex, "Codex"),
                    descriptor(HarnessId::Zuse, "Zuse"),
                ]);
                picker.models.insert(
                    HarnessId::Zuse,
                    Loadable::Ready(vec![bare_model("local/codex/local-model", "Local model")]),
                );
                picker.pick_model("local/codex/local-model".into(), cx);
                picker.defaults.remember_model(
                    HarnessId::Codex,
                    "cloud-model".into(),
                    "Cloud model".into(),
                );
                assert_eq!(picker.resolved(cx).harness, Some(HarnessId::Zuse));
                picker.seed_cloud_creation_for_test(
                    serde_json::json!({
                        "accountId":"actor","ownerId":"actor","organizationId":null,
                        "providerAgentCatalogs": {"boxd": {"providers":[
                            {"id":"grok","name":"Grok","defaultModel":"grok-model",
                             "models":[{"id":"grok-model","label":"Grok model"}]},
                            {"id":"codex","name":"Codex","defaultModel":"cloud-default",
                             "models":[{"id":"cloud-default","label":"Cloud default"},
                                       {"id":"cloud-model","label":"Cloud model"}]}
                        ]}}
                    }),
                    serde_json::json!({"projectId":"repository","accountId":"actor","providerId":"boxd",
                        "defaultBranch":"main","canCreate":true}),
                    cx,
                );
                assert_eq!(picker.resolved(cx).harness, Some(HarnessId::Codex));
                assert_eq!(picker.resolved(cx).model.as_deref(), Some("cloud-model"));
                picker.pick_model("cloud-model".into(), cx);

                picker.leave_cloud_canvas(cx);

                assert_eq!(picker.resolved(cx).harness, Some(HarnessId::Zuse));
                assert_eq!(
                    picker.resolved(cx).model.as_deref(),
                    Some("local/codex/local-model")
                );
                assert_eq!(
                    picker.rail_descriptors(cx).iter().map(|d| d.id).collect::<Vec<_>>(),
                    vec![HarnessId::Zuse]
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn returning_from_cloud_keeps_the_remembered_agent_and_waits_to_send(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.cloud_project = Some(serde_json::json!({"projectId":"repository"}));
            state
        });
        let composer = cx.new(|cx| crate::composer::Composer::new(state, cx));
        composer.update(cx, |composer, cx| {
            composer.pickers().update(cx, |picker, cx| {
                picker.config.harness = Some(HarnessId::Codex);
                picker.defaults.remember_harness(HarnessId::Zuse);
                picker.leave_cloud_canvas(cx);
            });
            for catalog in [Loadable::Loading, Loadable::Error("unavailable".into())] {
                composer.pickers().update(cx, |picker, cx| {
                    picker.harnesses = catalog;
                    assert_eq!(picker.resolved(cx).harness, Some(HarnessId::Zuse));
                });
                assert!(composer.send_blocked(cx));
            }
            composer.pickers().update(cx, |picker, cx| {
                picker.harnesses = Loadable::Ready(vec![descriptor(HarnessId::Zuse, "Zuse")]);
                picker.harnesses_stale = true;
                assert_eq!(picker.resolved(cx).harness, Some(HarnessId::Zuse));
            });
            assert!(composer.send_blocked(cx));

            composer.pickers().update(cx, |picker, cx| {
                picker.harnesses_stale = false;
                assert_eq!(picker.resolved(cx).harness, Some(HarnessId::Zuse));
            });
            assert!(!composer.send_blocked(cx));
        });
    }

    #[gpui::test]
    fn an_effort_edit_after_returning_from_cloud_is_saved_for_the_local_fallback(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.cloud_project = Some(serde_json::json!({"projectId":"repository"}));
            state
        });
        let picker = cx.new(|cx| Pickers::new(state, cx));
        picker.update(cx, |picker, cx| {
            picker.harnesses = Loadable::Ready(vec![descriptor(HarnessId::Zuse, "Zuse")]);
            let mut local_model = bare_model("local-model", "Local model");
            local_model.reasoning_levels = vec![ReasoningLevel::Low, ReasoningLevel::High];
            picker.models.insert(
                HarnessId::Zuse,
                Loadable::Ready(vec![bare_model("managed/fixture", "Fixture"), local_model]),
            );
            picker.config.harness = Some(HarnessId::Zuse);
            picker.config.model = Some("cloud-model".into());
            picker.defaults.remember_reasoning(
                HarnessId::Zuse,
                Some("local-model"),
                ReasoningLevel::High,
            );
            picker.leave_cloud_canvas(cx);
            assert_eq!(picker.resolved(cx).model.as_deref(), Some("local-model"));
            picker.pick_reasoning(ReasoningLevel::Low, cx);

            // Picking the same model explicitly clears the draft effort.
            picker.pick_model("local-model".into(), cx);
            assert_eq!(picker.resolved(cx).reasoning, Some(ReasoningLevel::Low));
        });
    }

    #[gpui::test]
    fn project_setup_cloud_to_local_never_retargets_a_namesake(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        });
        let picker = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, _| {
                state.local_device_id = Some("desk".into());
                state.cloud_project = Some(
                    serde_json::json!({"projectId":"p","repositoryIdentity":"github.com/acme/api"}),
                );
                state.spaces.push(zuse_protocol::Space {
                    id: "other".into(),
                    device_id: "desk".into(),
                    path: "/elsewhere/api".into(),
                    name: None,
                    git_detected: true,
                    git_checked_at: None,
                    checkout_id: None,
                    repository_id: Some("commit:abc".into()),
                    remote_repository: Some("github.com/other/api".into()),
                    created_at: chrono::Utc::now(),
                });
                state.selected_space = Some("other".into());
            });
            Pickers::new(state, cx)
        });
        picker
            .update(cx, |picker, _, cx| {
                let row = picker.engine_device_rows(cx).remove(0);
                picker.pick_device_row(row, cx);
                let state = picker.state.read(cx);
                assert!(state.cloud_project.is_none());
                assert_eq!(state.effective_device_id().as_deref(), Some("desk"));
                assert_eq!(
                    state
                        .missing_repository
                        .as_ref()
                        .map(|repo| repo.key.as_str()),
                    Some("github.com/acme/api")
                );
                assert!(state.selected_space_row().is_none());
                assert!(state.project_blocks_execution());
                picker.state.update(cx, |state, _| {
                    let mut checkout = state.spaces[0].clone();
                    checkout.id = "right".into();
                    checkout.path = "/custom/folder".into();
                    checkout.repository_id = Some("commit:def".into());
                    checkout.remote_repository = Some("git@github.com:Acme/API.git".into());
                    state.spaces.push(checkout);
                });
                picker.pick_device("desk".into(), cx);
                let state = picker.state.read(cx);
                assert_eq!(state.selected_space.as_deref(), Some("right"));
                assert!(!state.project_blocks_execution());
            })
            .unwrap();
    }

    /// The new-chat project picker lists projects every computer holds;
    /// one only another computer has runs the chat there.
    #[gpui::test]
    fn a_project_only_another_computer_holds_is_listed_and_runs_there(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        });
        let picker = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, _| {
                state.data_dir = Some(dir.path().into());
                state.local_device_id = Some("desk".into());
            });
            Pickers::new(state, cx)
        });
        let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|cx| {
            let entity = picker.entity(cx).unwrap();
            let picked = picked.clone();
            cx.subscribe(&entity, move |_, event: &ComputerPicked, _| {
                picked.borrow_mut().push((event.0.clone(), event.1.clone()))
            })
            .detach();
        });
        picker
            .update(cx, |p, _, cx| {
                p.set_computers(
                    vec![ComputerChoice {
                        key: "build".into(),
                        device_id: "build".into(),
                        label: "Build server".into(),
                        online: true,
                        often_offline: false,
                        projects: vec!["github.com/acme/api".into()],
                        project_names: vec![("github.com/acme/api".into(), "api".into())],
                    }],
                    cx,
                );
                let rows = p.project_rows(cx);
                let row = rows
                    .iter()
                    .find(|row| row.name == "api")
                    .expect("another computer's project is listed")
                    .clone();
                p.pick_project(row.key, cx);
            })
            .unwrap();
        assert_eq!(
            picked.borrow().as_slice(),
            &[(
                "build".to_owned(),
                ComputerProject::Shared("github.com/acme/api".to_owned())
            )],
            "Run on moves to the computer holding it"
        );
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_save_never_replaces_composer_defaults_it_could_not_read(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
        });
        let saved = |project: &str| {
            let defaults = ComposerDefaults {
                project: Some(project.into()),
                ..Default::default()
            };
            defaults.save(dir.path()).unwrap();
        };
        saved("old-project");
        let picker = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            state.update(cx, |state, _| state.data_dir = Some(dir.path().into()));
            Pickers::new(state, cx)
        });
        let file = ComposerDefaults::path(dir.path());
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(file.file_name().unwrap(), &file).unwrap();
        let star = |cx: &mut gpui::TestAppContext| {
            picker
                .update(cx, |p, _, cx| {
                    p.toggle_model_favorite(HarnessId::ClaudeCode, "opus", cx)
                })
                .unwrap();
        };
        star(cx);
        assert!(
            std::fs::symlink_metadata(&file)
                .unwrap()
                .file_type()
                .is_symlink(),
            "a star never replaces composer defaults that couldn't be read"
        );
        std::fs::remove_file(&file).unwrap();
        saved("new-project");
        star(cx);
        let after = ComposerDefaults::read(dir.path()).unwrap();
        assert_eq!(after.project.as_deref(), Some("new-project"));
        assert!(after.favorites.iter().any(|f| f.model == "opus"));

        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(file.file_name().unwrap(), &file).unwrap();
        let reopen = |cx: &mut gpui::TestAppContext| {
            picker
                .update(cx, |p, window, cx| {
                    p.close(cx);
                    p.open_model_menu(window, cx)
                })
                .unwrap();
        };
        let pick = |cx: &mut gpui::TestAppContext| {
            picker
                .update(cx, |p, _, cx| p.pick_reasoning(ReasoningLevel::High, cx))
                .unwrap();
            ComposerDefaults::read(dir.path()).unwrap()
        };
        reopen(cx);
        std::fs::remove_file(&file).unwrap();
        saved("newest-project");
        assert_eq!(
            pick(cx).project.as_deref(),
            Some("newest-project"),
            "a pick after a failed reload never replaces newer composer defaults"
        );
        reopen(cx);
        let after = pick(cx);
        assert_eq!(after.project.as_deref(), Some("newest-project"));
        assert_eq!(after.reasoning, Some(ReasoningLevel::High));
    }

    struct ProxyHost {
        legacy: std::sync::atomic::AtomicBool,
        config: std::sync::Mutex<ChatConfig>,
        snapshots: tokio::sync::watch::Sender<serde_json::Value>,
        accounts: serde_json::Value,
    }
    impl ProxyHost {
        fn snapshot(config: &ChatConfig) -> serde_json::Value {
            serde_json::json!({"chatId":"chat","deviceId":"host","config":config})
        }
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for ProxyHost {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use futures::StreamExt;
            use zuse_rpc::RpcReply;
            let reply = match method {
                methods::LIST_HARNESSES => {
                    let mut proxy = descriptor(HarnessId::ClaudeProxy, "CLIProxyAPI");
                    proxy.claude_default = self.legacy.load(std::sync::atomic::Ordering::SeqCst);
                    serde_json::json!([descriptor(HarnessId::ClaudeCode, "Claude Code"), proxy])
                }
                methods::LIST_MODELS => match params["harness"].as_str() {
                    Some("cliproxyapi") => {
                        serde_json::json!([bare_model("claude-haiku-4-5", "Haiku 4.5")])
                    }
                    _ => serde_json::json!([bare_model("claude-opus-5-5", "Opus 5.5")]),
                },
                methods::WATCH_CHAT_CONFIG => {
                    let rx = self.snapshots.subscribe();
                    return Ok(RpcReply::Stream(
                        futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
                            if emitted {
                                rx.changed().await.ok()?;
                            }
                            let value = rx.borrow_and_update().clone();
                            Some((value, (rx, true)))
                        })
                        .boxed(),
                    ));
                }
                methods::LIST_AGENT_ACCOUNTS => self.accounts.clone(),
                methods::MUTATE if params["op"] == "setChatConfig" => {
                    let mut config = self.config.lock().unwrap();
                    *config = serde_json::from_value(params["config"].clone()).unwrap();
                    self.snapshots.send_replace(Self::snapshot(&config));
                    serde_json::json!({"ok":true})
                }
                _ => return Err(zuse_rpc::RpcError::UnknownMethod(method.into())),
            };
            Ok(RpcReply::Value(reply))
        }
    }

    struct SavedChat {
        runtime: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
        host: std::sync::Arc<ProxyHost>,
        handle: gpui::WindowHandle<Pickers>,
        accounts: usize,
    }

    impl SavedChat {
        fn open(
            cx: &mut gpui::TestAppContext,
            options: serde_json::Value,
            accounts: serde_json::Value,
        ) -> Self {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let guard = runtime.enter();
            let dir = tempfile::tempdir().unwrap();
            cx.update(|cx| {
                gpui_base::init(cx);
                cx.set_global(Theme::dark());
                crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            });
            let saved = ChatConfig {
                harness: HarnessId::ClaudeCode,
                model: Some("claude-opus-5-5".into()),
                reasoning: None,
                model_options: serde_json::from_value(options).unwrap(),
                sandbox: SandboxLevel::WorkspaceWrite,
                plan: false,
            };
            let listed = accounts["accounts"].as_array().map_or(0, Vec::len);
            let host = std::sync::Arc::new(ProxyHost {
                legacy: false.into(),
                config: std::sync::Mutex::new(saved.clone()),
                snapshots: tokio::sync::watch::channel(ProxyHost::snapshot(&saved)).0,
                accounts,
            });
            let handle = cx.add_window(|_, cx| {
                let state = cx.new(|_| AppState::new());
                state.update(cx, |state, _| {
                    state.chats = vec![
                        serde_json::from_value(serde_json::json!({
                            "id":"chat", "deviceId":"host", "createdAt":"2026-01-01T00:00:00Z",
                            "archived":false, "config":saved
                        }))
                        .unwrap(),
                    ];
                    state.data_dir = Some(dir.path().into());
                    state.set_test_engine(EngineHandle::from_test_client(zuse_rpc::memory_client(
                        host.clone(),
                    )));
                });
                Pickers::new(state, cx)
            });
            handle
                .update(cx, |p, _, cx| {
                    p.state.update(cx, |state, cx| {
                        state.selected_chat = Some("chat".into());
                        state.reconcile_configuration_watch(cx);
                        cx.notify();
                    });
                })
                .unwrap();
            drop(guard);
            let chat = Self {
                runtime,
                _dir: dir,
                host,
                handle,
                accounts: listed,
            };
            chat.settle(cx, &|p, cx| {
                !p.state.read(cx).configuration_blocked()
                    && p.harnesses.ready().is_some()
                    && p.selection(cx).harness == Some(HarnessId::ClaudeCode)
            });
            chat
        }

        fn settle(&self, cx: &mut gpui::TestAppContext, done: &dyn Fn(&Pickers, &App) -> bool) {
            let _guard = self.runtime.enter();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                cx.run_until_parked();
                self.runtime.block_on(tokio::task::yield_now());
                cx.update_window(self.handle.into(), |_, window, cx| window.draw(cx).clear())
                    .unwrap();
                if self.handle.read_with(cx, |p, cx| done(p, cx)).unwrap() {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the picker never settled"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// Open the model menu and click each of `targets` in turn (a way's
        /// chip, then a model row).
        fn click(&self, cx: &mut gpui::TestAppContext, targets: &[&'static str]) {
            self.handle
                .update(cx, |p, window, cx| p.open_model_menu(window, cx))
                .unwrap();
            self.settle(cx, &|p, cx| {
                [HarnessId::ClaudeCode, HarnessId::ClaudeProxy]
                    .iter()
                    .all(|h| p.models.get(h).is_some_and(|m| m.ready().is_some()))
                    && p.rail_descriptors(cx).len() == 2
                    && p.accounts.rows.len() == self.accounts
                    && !p.state.read(cx).configuration_blocked()
            });
            for target in targets {
                self.settle(cx, &|_, _| true);
                let mut visual = gpui::VisualTestContext::from_window(self.handle.into(), cx);
                let bounds = visual
                    .debug_bounds(target)
                    .unwrap_or_else(|| panic!("{target} is not in the model picker"));
                visual.simulate_click(bounds.center(), gpui::Modifiers::default());
            }
        }

        fn written(
            &self,
            cx: &mut gpui::TestAppContext,
            done: &dyn Fn(&ChatConfig) -> bool,
        ) -> ChatConfig {
            self.settle(cx, &|p, cx| {
                done(&self.host.config.lock().unwrap()) && !p.state.read(cx).configuration_saving()
            });
            self.host.config.lock().unwrap().clone()
        }
    }

    #[gpui::test]
    fn editing_a_chat_keeps_its_saved_account(cx: &mut gpui::TestAppContext) {
        let connection = zuse_providers::claude::CONNECTION_OPTION;
        let chat = SavedChat::open(
            cx,
            serde_json::json!({ connection: "direct" }),
            serde_json::json!({"accounts":[
                {"id":"personal","harness":"claude-code","email":"personal@example.test",
                    "active":true,"switchable":true},
                {"id":"work","harness":"claude-code","email":"work@example.test",
                    "active":false,"switchable":true}],"warnings":[]}),
        );
        let on_work = serde_json::json!({ (accounts::OPTION): "work" });
        // One Claude Code group; its accounts and CLIProxyAPI are chips.
        chat.click(
            cx,
            &[
                "model-tab Claude Code · work",
                "model-row-Claude Code-claude-opus-5-5",
            ],
        );
        let picked = chat.written(cx, &|c| c.model_options.contains_key(accounts::OPTION));
        assert_eq!(
            serde_json::Value::Object(picked.model_options),
            on_work,
            "picking a saved account runs the chat on it"
        );
        chat.handle
            .update(cx, |p, _, cx| p.pick_reasoning(ReasoningLevel::High, cx))
            .unwrap();
        let edited = chat.written(cx, &|c| c.reasoning == Some(ReasoningLevel::High));
        assert_eq!(
            serde_json::Value::Object(edited.model_options),
            on_work,
            "an effort edit keeps the saved account"
        );
        chat.click(
            cx,
            &[
                "model-tab Claude Code · CLIProxy",
                "model-row-Claude Code · CLIProxyAPI-claude-haiku-4-5",
            ],
        );
        let switched = chat.written(cx, &|c| c.model.as_deref() == Some("claude-haiku-4-5"));
        assert_eq!(
            serde_json::Value::Object(switched.model_options),
            serde_json::json!({ connection: "proxy" }),
            "a switch to CLIProxyAPI drops the account"
        );
    }
}

/// Catalog for the isolated native screenshot fixture; never used by the app.
#[cfg(feature = "project-palette-fixture")]
impl Pickers {
    pub(crate) fn fixture_model_catalog(&mut self, cx: &mut Context<Self>) {
        if matches!(self.models.get(&HarnessId::Codex), Some(Loadable::Ready(_))) {
            return;
        }
        self.config.harness = Some(HarnessId::Codex);
        self.config.model = Some("gpt-5.4".into());
        self.harnesses = Loadable::Ready(serde_json::from_value(serde_json::json!([
            {"id":"codex","name":"Codex","supportsSteering":true,"steeringMode":"step-boundary","reasoningLevels":[]}
        ])).unwrap());
        self.models.insert(HarnessId::Codex, Loadable::Ready(serde_json::from_value(serde_json::json!([
            {"id":"gpt-5.4","label":"GPT-5.4","description":"For complex coding and reasoning", "reasoningLevels":["low","medium","high","xhigh"], "options":[
                {"id":"context-window","label":"Context window","defaultChoice":"standard","choices":[{"id":"standard","label":"Standard"},{"id":"1m","label":"1M tokens"}]},
                {"id":"service-tier","label":"Service tier","defaultChoice":"auto","choices":[{"id":"auto","label":"Standard"},{"id":"fast","label":"Fast"}]}
            ]},
            {"id":"gpt-5.3-codex","label":"GPT-5.3 Codex","description":"Optimized for agentic coding"},
            {"id":"gpt-5.2","label":"GPT-5.2","description":"General purpose reasoning"},
            {"id":"gpt-5.1-codex-mini","label":"GPT-5.1 Codex Mini","description":"Fast, efficient coding"}
        ])).unwrap()));
        self.catalog_rev += 1;
        cx.notify();
    }
}

#[cfg(feature = "browser-fixture")]
impl Pickers {
    /// Review fixture: open one picker as its trigger would.
    pub fn fixture_open(&mut self, kind: PickerKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_kind() != Some(kind) {
            self.toggle(kind, window, cx);
        }
    }

    /// Review fixture: the provider catalog failed to load, so the model
    /// picker shows its error row and Retry.
    pub fn fixture_catalog_error(&mut self, cx: &mut Context<Self>) {
        self.harnesses = Loadable::Error(
            "Couldn't reach this computer to load its agents. Check that Zuse is running there, then try again.".into(),
        );
        cx.notify();
    }

    /// Review fixture: a ready provider catalog, so the model picker renders
    /// real rows without an engine behind it.
    pub fn fixture_seed_catalog(&mut self, cx: &mut Context<Self>) {
        let descriptor = |id, name: &str| HarnessDescriptor {
            id,
            name: name.into(),
            installed: true,
            can_install: false,
            enabled: Some(true),
            reasoning_levels: Vec::new(),
            steering_mode: zuse_protocol::SteeringMode::StepBoundary,
            supports_steering: false,
            signed_in: None,
            claude_default: false,
        };
        self.harnesses = Loadable::Ready(vec![
            descriptor(HarnessId::ClaudeCode, "Claude Code"),
            descriptor(HarnessId::Codex, "Codex"),
        ]);
        let model = |id: &str, label: &str| Model {
            id: id.into(),
            label: label.into(),
            description: None,
            reasoning_levels: vec![
                ReasoningLevel::Low,
                ReasoningLevel::Medium,
                ReasoningLevel::High,
            ],
            options: Vec::new(),
            unlimited: false,
        };
        // The selected model runs fast by default (the Advanced footer
        // toggle, on).
        let fast = |mut model: Model| {
            model.options = serde_json::from_value(serde_json::json!([
                {"id":"serviceTier","label":"Service tier","defaultChoice":"fast","choices":[
                    {"id":"standard","label":"Standard"},{"id":"fast","label":"Fast"}]}
            ]))
            .unwrap();
            model
        };
        self.apply_model_catalog(
            HarnessId::ClaudeCode,
            Loadable::Ready(vec![
                model("claude-opus-4-1", "Claude Opus 4.1"),
                fast(model("claude-sonnet-4-6", "claude-sonnet-4-6")),
                model("claude-sonnet-4-5", "Claude Sonnet 4.5"),
                model("claude-haiku-4-5", "Claude Haiku 4.5"),
            ]),
            cx,
        );
        self.apply_model_catalog(
            HarnessId::Codex,
            Loadable::Ready(vec![model("gpt-5-codex", "GPT-5 Codex")]),
            cx,
        );
    }
}

fn model_catalog_notice(error: &str) -> String {
    let error = error.to_ascii_lowercase();
    if error.contains("auth_required")
        || error.contains("api key")
        || error.contains("unauthorized")
    {
        "This agent needs sign-in. Open Settings → Providers, then retry.".into()
    } else {
        "Could not load this agent’s models. Retry or check Settings → Providers.".into()
    }
}
