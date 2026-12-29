//! Which agent, model, effort and options a run uses.
//!
//! The composer, a bound cloud conversation, thread naming and Settings →
//! default model answer this from different sources. [`select`] walks them
//! once, in one order, against one catalog view, so the chip, the menu and a
//! send never disagree. Nothing here touches a window.
//!
//! Composer precedence, first that applies:
//! 1. a bound cloud conversation's stored choice;
//! 2. a listed chat's saved config;
//! 3. the picks made on this canvas (draft);
//! 4. Settings → default model, then the remembered last-used picks
//!    (`composer-defaults.json`), wherever no saved config exists;
//! 5. the catalog: the first offered agent and its default model.
//!
//! A local catalog trusts a remembered pick until a fresh list says it is
//! not offered; a cloud catalog accepts only what it lists.

use std::collections::{HashMap, HashSet};

use zuse_engine::registry::{HarnessDescriptor, TitleSettings};
use zuse_protocol::cloud_catalog::resolve_model;
use zuse_protocol::cloud_catalog::{CloudAgentCatalog, CloudAgentModels};
use zuse_protocol::cloud_launch::{LaunchChoice, Offers, Preference, Refusal};
use zuse_protocol::model_names as names;
use zuse_protocol::model_offer::{self, Placement};
use zuse_protocol::presentation::{DefaultModelSelection, PermissionMode};
use zuse_protocol::{ChatConfig, HarnessId, Model, ReasoningLevel, SandboxLevel};

use super::{
    DraftConfig, accounts, clamp_reasoning, cloud_options, entry, offered_harnesses,
    offered_options, to_wire,
};
use crate::popover::Loadable;
use crate::settings::composer::ComposerDefaults;

type Options = serde_json::Map<String, serde_json::Value>;

/// The fully-resolved run configuration the composer sends: concrete harness,
/// model and reasoning (never a "default" passthrough once the catalog is
/// loaded), plus the explicit non-default option picks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResolvedRunConfig {
    pub harness: Option<HarnessId>,
    pub model: Option<String>,
    pub reasoning: Option<ReasoningLevel>,
    pub model_options: Options,
    pub sandbox: SandboxLevel,
    pub plan: bool,
}

impl ResolvedRunConfig {
    /// The settings a message sent now carries.
    pub(crate) fn settings(self, prompt_suggestions: bool) -> crate::submit::Settings {
        let mut model_options = self.model_options;
        if prompt_suggestions {
            model_options.insert(
                zuse_protocol::PROMPT_SUGGESTIONS_OPTION.into(),
                serde_json::Value::Bool(true),
            );
        }
        crate::submit::Settings {
            harness: self.harness,
            model: self.model,
            reasoning: self.reasoning,
            model_options,
            sandbox: self.sandbox,
            plan: self.plan,
            payer: None,
        }
    }

    /// The `ChatConfig` recorded on `Mutate createChat` (needs a known harness).
    pub fn chat_config(&self) -> Option<ChatConfig> {
        Some(ChatConfig {
            harness: self.harness?,
            model: self.model.clone(),
            reasoning: self.reasoning,
            model_options: self.model_options.clone(),
            sandbox: self.sandbox,
            plan: self.plan,
        })
    }

    /// A cloud conversation's stored choice, as its next message carries it:
    /// only the options the cloud catalog offers for its model. A choice saved
    /// before a catalog change, or seeded from this computer, may hold more.
    pub(crate) fn from_cloud_choice(
        choice: &ChatConfig,
        catalog: Option<&CloudAgentCatalog>,
    ) -> Self {
        let model = catalog
            .and_then(|catalog| catalog.providers.iter().find(|p| p.id == choice.harness))
            .zip(choice.model.as_deref())
            .and_then(|(provider, model)| provider.resolve_model(model));
        Self {
            harness: Some(choice.harness),
            model: choice.model.clone(),
            reasoning: choice.reasoning,
            model_options: cloud_options(model, choice.model_options.clone()),
            sandbox: choice.sandbox,
            plan: false,
        }
    }
}

/// Everything a selection can come from, read fresh for each question.
pub(super) struct Sources<'a> {
    pub mode: Mode<'a>,
    /// Picks made on this canvas before its first send.
    pub draft: &'a DraftConfig,
    /// The saved account picked from a provider's tab on this canvas.
    pub account: Option<&'a (HarnessId, String)>,
    /// Settings → default model.
    pub saved_default: Option<&'a DefaultModelSelection>,
    /// The remembered last-used picks shared by every new chat.
    pub sticky: &'a ComposerDefaults,
    /// Settings → default access for new chats.
    pub permission: PermissionMode,
    /// Whether this run accepts reasoning and model options (a new cloud
    /// chat on a project that does not configure models accepts neither).
    pub configurable: bool,
    /// Whether what is chosen carries a reasoning level (a new Intern's
    /// model doesn't).
    pub levels: bool,
}

/// What the picker is choosing for. Each mode reads its own sources.
pub(super) enum Mode<'a> {
    /// A run from the composer.
    Composer(Chat<'a>),
    /// A bound cloud conversation. Its stored choice, once known, is the
    /// whole answer; until then it resolves like a chat with no saved config.
    CloudTask(Option<&'a ChatConfig>),
    /// Thread naming: the saved title agent and model.
    Titles(&'a TitleSettings),
    /// Settings → default model.
    DefaultModel,
}

#[derive(Clone, Copy)]
pub(super) enum Chat<'a> {
    /// The new-chat canvas.
    New,
    /// A selected chat whose row isn't listed here yet.
    Unlisted,
    /// A selected chat's row and its saved config (`None` for chats saved
    /// before configs were recorded).
    Listed(Option<&'a ChatConfig>),
}

/// The harness and model lists a selection is checked against.
pub(super) struct Catalog<'a> {
    pub harnesses: &'a Loadable<Vec<HarnessDescriptor>>,
    pub models: &'a HashMap<HarnessId, Loadable<Vec<Model>>>,
    /// Models turned off in Settings, looked up only for a pick already on
    /// one: they are never offered and never a default.
    pub hidden: Option<&'a HashMap<HarnessId, Vec<Model>>>,
    pub source: Source<'a>,
    /// A cloud catalogue's offers. When present, a pick the catalogue
    /// doesn't list is settled by the shared Launch resolver
    /// ([`Offers::choose_preferring`]), never by a second defaulting rule.
    pub offers: Option<&'a Offers>,
}

pub(super) enum Source<'a> {
    /// The engine's lists for the target device. After a device switch they
    /// still hold the previous device's rows until the reload lands.
    Local {
        harnesses_stale: bool,
        stale_models: &'a HashSet<HarnessId>,
    },
    /// A cloud computer's catalogue (`None` until it arrives).
    Cloud(Option<&'a CloudAgentCatalog>),
}

impl<'a> Catalog<'a> {
    fn is_cloud(&self) -> bool {
        matches!(self.source, Source::Cloud(_))
    }

    /// Where the chat this catalog serves runs.
    pub fn placement(&self) -> Placement {
        if self.is_cloud() {
            Placement::Cloud
        } else {
            Placement::Local
        }
    }

    /// Whether a chat on this catalog may pick `model` for `harness`
    /// ([`model_offer::offered`]): locally a credit model only when its
    /// listed row is Unlimited, so a credit pick made on a Cloud canvas never
    /// carries over to a chat on this computer.
    fn offers(&self, harness: Option<HarnessId>, model: &str) -> bool {
        let unlimited = harness
            .and_then(|harness| self.models_of(harness))
            .is_some_and(|models| models.iter().any(|m| m.id == model && m.unlimited));
        model_offer::offered(self.placement(), model, unlimited, false)
    }

    /// The harness list is loading, or still the previous device's.
    pub fn harnesses_loading(&self) -> bool {
        matches!(
            self.source,
            Source::Local {
                harnesses_stale: true,
                ..
            }
        ) || matches!(self.harnesses, Loadable::Idle | Loadable::Loading)
    }

    /// The harness list, once it speaks for the current target.
    pub fn fresh_harnesses(&self) -> Option<&'a [HarnessDescriptor]> {
        match self.source {
            Source::Local {
                harnesses_stale: true,
                ..
            } => None,
            _ => self.harnesses.ready().map(Vec::as_slice),
        }
    }

    /// `harness`'s models, once they speak for the current target.
    pub fn fresh_models(&self, harness: HarnessId) -> &'a Loadable<Vec<Model>> {
        static NOT_YET: Loadable<Vec<Model>> = Loadable::Idle;
        self.models
            .get(&harness)
            .filter(|_| !self.stale(harness))
            .unwrap_or(&NOT_YET)
    }

    fn models_of(&self, harness: HarnessId) -> Option<&'a [Model]> {
        self.models
            .get(&harness)
            .and_then(Loadable::ready)
            .map(Vec::as_slice)
    }

    /// Whether `harness`'s model rows are still the previous device's.
    fn stale(&self, harness: HarnessId) -> bool {
        match self.source {
            Source::Local { stale_models, .. } => stale_models.contains(&harness),
            Source::Cloud(_) => false,
        }
    }

    fn cloud(&self) -> Option<&'a CloudAgentCatalog> {
        match self.source {
            Source::Cloud(catalog) => catalog,
            Source::Local { .. } => None,
        }
    }

    fn cloud_provider(&self, harness: HarnessId) -> Option<&'a CloudAgentModels> {
        self.cloud()?.providers.iter().find(|p| p.id == harness)
    }

    /// The offered agent the catalog marks as running Claude Code's models
    /// by default on this computer.
    fn claude_default_entry(&self) -> Option<HarnessId> {
        offered_harnesses(self.fresh_harnesses()?)
            .into_iter()
            .find(|descriptor| descriptor.claude_default)
            .map(|descriptor| descriptor.id)
    }
}

/// What the picker offers from `list`: runnable agents, narrowed to
/// title-capable ones for thread naming.
pub(super) fn offered(list: &[HarnessDescriptor], titles: bool) -> Vec<HarnessDescriptor> {
    let mut offered = if titles {
        super::runnable_harnesses_impl(list, super::mock_harness_enabled(), false)
    } else {
        offered_harnesses(list)
    };
    if titles {
        offered.retain(|d| zuse_providers::supports_titles(d.id) && d.id != HarnessId::Mock);
    }
    offered
}

/// Whether the user ever chose how Claude Code connects (direct, an account
/// or the proxy), in Settings or on a new chat.
pub(super) fn claude_code_recorded(
    saved_default: Option<&DefaultModelSelection>,
    sticky: &ComposerDefaults,
) -> bool {
    let claude = Some(HarnessId::ClaudeCode);
    saved_default.is_some_and(|default| {
        Some(entry(default.provider, &default.model_options)) == claude
            && !zuse_providers::claude::connection_options(&default.model_options).is_empty()
    }) || sticky.harness == claude && sticky.connection.is_some()
}

/// What names the selected model, shared by the composer chip and the
/// compact panel so the two never disagree about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ModelName {
    /// The resolved name (see [`Selection::label`]); never the raw id.
    Named(String),
    /// Nothing names it yet, but the harness or model catalog that would
    /// is still on its way.
    Loading,
    /// Nothing offers a model: no agents at all, or a provider whose
    /// catalog came back empty or failed with no pick remembered.
    None { no_agents: bool },
}

/// The chip text of a settings picker: the saved choice, not the tab being
/// browsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SavedLabel {
    Named(String),
    /// No model saved: the agent's own default runs.
    AgentDefault,
    /// Thread naming without an agent: titles use the session's agent.
    SessionAgent,
}

/// How the harness was chosen, before the Claude-on-this-computer rewrite.
#[derive(Clone, Copy)]
enum Origin {
    Explicit,
    Remembered(HarnessId),
    Fallback(HarnessId),
}

/// One answer for the current sources and catalog.
pub(super) struct Selection<'a> {
    sources: Sources<'a>,
    catalog: Catalog<'a>,
    origin: Option<Origin>,
    /// The agent the run uses.
    pub harness: Option<HarnessId>,
    /// The model id picked, configured or remembered; `None` lets the
    /// catalog default stand.
    pub model_id: Option<&'a str>,
    /// The catalog row for the selection. An explicit id the catalog
    /// doesn't list has no row: it keeps its identity rather than becoming
    /// the catalog default.
    pub model: Option<&'a Model>,
    /// Why the shared Launch resolver found nothing for a new cloud chat.
    pub cloud_refusal: Option<Refusal>,
}

pub(super) fn select<'a>(sources: Sources<'a>, catalog: Catalog<'a>) -> Selection<'a> {
    let cloud_choice = cloud_choice(&sources, &catalog);
    let fallback = cloud_choice
        .as_ref()
        .and_then(|choice| choice.as_ref().ok());
    let resolved = resolve_harness(&sources, &catalog, fallback);
    let harness = resolved.map(|(harness, _)| harness);
    let mut model_id = resolve_model_id(&sources, &catalog, harness, fallback);
    let model = harness
        .and_then(|harness| Some((harness, catalog.models_of(harness)?)))
        .and_then(|(harness, models)| match (&sources.mode, model_id) {
            // An unset title model means "cheapest", not the catalog default.
            (Mode::Titles(_), None) => None,
            (_, Some(id)) => resolve_model(harness, models, id)
                .or_else(|| resolve_model(harness, catalog.hidden?.get(&harness)?, id)),
            // Credits are spent only on a model the user picked.
            (_, None) => default_model(models),
        });
    // An alias ("opus") is the row it names. The previous device's rows
    // can't say which that is.
    if model_id.is_some()
        && let Some(model) = model
        && !harness.is_some_and(|harness| catalog.stale(harness))
    {
        model_id = Some(&model.id);
    }
    Selection {
        sources,
        catalog,
        origin: resolved.map(|(_, origin)| origin),
        harness,
        model_id,
        model,
        cloud_refusal: cloud_choice.and_then(Result::err),
    }
}

/// Whether the canvas's own pick is one the cloud catalogue lists: an
/// agent it offers, with no model or a model it resolves.
fn cloud_draft_fits(s: &Sources, catalog: &CloudAgentCatalog) -> bool {
    let Some(harness) = s.draft.harness else {
        return false;
    };
    catalog.providers.iter().any(|provider| {
        provider.id == harness
            && s.draft
                .model
                .as_deref()
                .is_none_or(|model| provider.resolve_model(model).is_some())
    })
}

/// The Launch choice for a new cloud chat whose pick the catalogue doesn't
/// list: the canvas's pick (a local model asks for the same model on
/// Cloud), then Settings → default model, then the remembered agent, each
/// as a soft preference. `None` when the canvas's pick stands, for a
/// stored cloud choice, or without offers.
fn cloud_choice(s: &Sources, c: &Catalog) -> Option<Result<LaunchChoice, Refusal>> {
    let offers = c.offers?;
    let catalog = c.cloud()?;
    if matches!(
        s.mode,
        Mode::CloudTask(Some(_)) | Mode::Titles(_) | Mode::DefaultModel
    ) || matches!(s.chat(), Chat::Listed(_))
        || cloud_draft_fits(s, catalog)
    {
        return None;
    }
    let pick = |harness: HarnessId, model: Option<&str>| -> Vec<Preference> {
        match model {
            Some(model) => zuse_protocol::cloud_launch::cloud_candidates(harness, model)
                .into_iter()
                .map(|(harness, model)| {
                    Preference::from_pick(harness, Some(&model), None, Options::new(), None)
                })
                .collect(),
            None => vec![Preference::from_pick(
                harness,
                None,
                None,
                Options::new(),
                None,
            )],
        }
    };
    // Credits are spent only on a model picked on this canvas.
    fn remembered(model: Option<&str>) -> Option<&str> {
        model.filter(|id| !super::is_billed_by_zuse(id))
    }
    let mut wanted = Vec::new();
    if let Some(harness) = s.draft.harness {
        wanted.extend(pick(harness, s.draft.model.as_deref()));
    }
    if let Some(saved) = s.saved_default {
        if let Some(model) = remembered(Some(&saved.model)) {
            wanted.extend(pick(saved.provider, Some(model)));
        }
    }
    if let Some(harness) = s.sticky.harness {
        let model = remembered(s.sticky.model_for(harness).map(|m| m.id.as_str()));
        wanted.extend(pick(harness, model));
    }
    Some(offers.choose_preferring(&wanted))
}

fn default_model(models: &[Model]) -> Option<&Model> {
    models
        .iter()
        .find(|model| !super::is_billed_by_zuse(&model.id))
}

impl<'a> Sources<'a> {
    /// The conversation a composer-like mode resolves for.
    fn chat(&self) -> Chat<'a> {
        match self.mode {
            Mode::Composer(chat) => chat,
            Mode::CloudTask(_) => Chat::Unlisted,
            Mode::Titles(_) | Mode::DefaultModel => Chat::New,
        }
    }

    fn revalidate_local_model(&self, catalog: &Catalog) -> bool {
        self.draft.revalidate_local_model
            && matches!(self.mode, Mode::Composer(Chat::New))
            && !catalog.is_cloud()
    }

    fn draft_model(&self, harness: HarnessId) -> Option<&'a str> {
        self.draft
            .model
            .as_deref()
            .filter(|_| self.draft.harness == Some(harness))
    }

    fn settings(&self) -> bool {
        matches!(self.mode, Mode::Titles(_) | Mode::DefaultModel)
    }

    /// Settings → default model's agent, as this catalog names it.
    fn saved_harness(&self, catalog: &Catalog) -> Option<HarnessId> {
        let saved = self.saved_default?;
        Some(if catalog.is_cloud() {
            saved.provider
        } else {
            entry(saved.provider, &saved.model_options)
        })
    }
}

fn resolve_harness(
    s: &Sources,
    c: &Catalog,
    cloud_choice: Option<&LaunchChoice>,
) -> Option<(HarnessId, Origin)> {
    let titles = matches!(s.mode, Mode::Titles(_));
    let first_offered = || {
        c.fresh_harnesses()
            .and_then(|list| offered(list, titles).first().map(|d| d.id))
    };
    let explicit = |harness: Option<HarnessId>| harness.map(|h| (h, Origin::Explicit));
    let fallback = || first_offered().map(|h| (h, Origin::Fallback(h)));
    match s.mode {
        Mode::CloudTask(Some(choice)) => return Some((choice.harness, Origin::Explicit)),
        // Browsing starts on the saved agent, else the first one offered.
        Mode::Titles(title) => {
            return explicit(s.draft.harness.or(title.harness)).or_else(fallback);
        }
        Mode::DefaultModel => {
            return explicit(s.draft.harness.or_else(|| s.saved_harness(c))).or_else(fallback);
        }
        Mode::Composer(_) | Mode::CloudTask(None) => {}
    }
    // A saved chat's own agent outranks an older pick (#530).
    if let Chat::Listed(Some(config)) = s.chat() {
        return Some((
            entry(config.harness, &config.model_options),
            Origin::Explicit,
        ));
    }
    if let Source::Cloud(catalog) = c.source {
        let providers = &catalog?.providers;
        if let Some(choice) = cloud_choice
            && providers.iter().any(|p| p.id == choice.harness())
        {
            return Some((choice.harness(), Origin::Explicit));
        }
        return [s.draft.harness, s.saved_harness(c), s.sticky.harness]
            .into_iter()
            .flatten()
            .find(|harness| providers.iter().any(|p| p.id == *harness))
            .or_else(|| providers.first().map(|p| p.id))
            .map(|h| (h, Origin::Explicit));
    }
    let draft = if s.revalidate_local_model(c) {
        c.fresh_harnesses().and_then(|list| {
            s.draft
                .harness
                .filter(|harness| offered_harnesses(list).iter().any(|d| d.id == *harness))
        })
    } else {
        s.draft.harness
    };
    if let Some(harness) = draft {
        return Some((harness, Origin::Explicit));
    }
    let (harness, origin) = remembered_harness(s, c)
        .map(|h| (h, Origin::Remembered(h)))
        .or_else(fallback)?;
    // An unrecorded Claude Code choice shows as the entry this computer
    // runs Claude Code through.
    let harness = match c.claude_default_entry() {
        Some(marked)
            if harness == HarnessId::ClaudeCode
                && !claude_code_recorded(s.saved_default, s.sticky) =>
        {
            marked
        }
        _ => harness,
    };
    Some((harness, origin))
}

/// Settings → default model, then the last-used agent, while the local
/// catalog still offers it. A list still loading (or the previous device's)
/// can't say otherwise, so the memory is trusted until it can.
fn remembered_harness(s: &Sources, c: &Catalog) -> Option<HarnessId> {
    let fresh = c.fresh_harnesses();
    let offered = |harness: &HarnessId| {
        fresh.is_none_or(|list| offered_harnesses(list).iter().any(|d| d.id == *harness))
    };
    let saved = match s.chat() {
        Chat::Listed(_) => None,
        Chat::New | Chat::Unlisted => s.saved_harness(c),
    };
    saved
        .filter(offered)
        .or_else(|| s.sticky.harness.filter(offered))
}

fn resolve_model_id<'a>(
    s: &Sources<'a>,
    c: &Catalog<'a>,
    harness: Option<HarnessId>,
    cloud_choice: Option<&LaunchChoice>,
) -> Option<&'a str> {
    match s.mode {
        Mode::CloudTask(Some(choice)) => return choice.model.as_deref(),
        // Only the saved agent's tab shows a selected row.
        Mode::Titles(title) => {
            return title
                .model
                .as_deref()
                .filter(|_| title.harness.is_some() && title.harness == harness);
        }
        Mode::DefaultModel => {
            return s
                .saved_default
                .filter(|_| harness.is_some() && s.saved_harness(c) == harness)
                .map(|saved| saved.model.as_str());
        }
        Mode::Composer(_) | Mode::CloudTask(None) => {}
    }
    match s.chat() {
        Chat::Listed(Some(config)) => return config.model.as_deref(),
        Chat::Listed(None) => return s.draft.model.as_deref(),
        Chat::New | Chat::Unlisted => {}
    }
    let saved = |harness: HarnessId| {
        s.saved_default
            .filter(|_| s.saved_harness(c) == Some(harness))
            .map(|saved| saved.model.as_str())
    };
    let remembered = |harness: HarnessId| s.sticky.model_for(harness).map(|m| m.id.as_str());
    if c.is_cloud() {
        // The cloud catalogue resolves aliases and offers its own default.
        let provider = c.cloud_provider(harness?)?;
        if let Some(choice) = cloud_choice.filter(|choice| choice.harness() == provider.id)
            && let Some(model) = provider.resolve_model(&choice.model)
        {
            return Some(model.id.as_str());
        }
        return s
            .draft_model(provider.id)
            .and_then(|id| provider.resolve_model(id))
            .or_else(|| {
                [
                    saved(provider.id),
                    remembered(provider.id),
                    Some(provider.default_model.as_str()),
                ]
                .into_iter()
                .flatten()
                .filter(|id| !super::is_billed_by_zuse(id))
                .find_map(|id| provider.resolve_model(id))
            })
            .map(|model| model.id.as_str());
    }
    if s.revalidate_local_model(c) {
        let harness = harness?;
        let models = c.models_of(harness).filter(|_| !c.stale(harness))?;
        return [
            s.draft_model(harness)
                .filter(|id| c.offers(Some(harness), id)),
            saved(harness).filter(|id| !super::is_billed_by_zuse(id)),
            remembered(harness).filter(|id| !super::is_billed_by_zuse(id)),
        ]
        .into_iter()
        .flatten()
        .find(|id| models.iter().any(|model| model.id == *id))
        .or_else(|| default_model(models).map(|model| model.id.as_str()));
    }
    // An explicit or remembered id is kept as-is, listed or not, unless it
    // is a credit model this computer may not run.
    s.draft
        .model
        .as_deref()
        .filter(|id| c.offers(harness, id))
        .or_else(|| {
            harness.and_then(|h| {
                saved(h)
                    .filter(|id| !super::is_billed_by_zuse(id))
                    .or_else(|| remembered(h).filter(|id| !super::is_billed_by_zuse(id)))
            })
        })
}

impl<'a> Selection<'a> {
    pub fn catalog(&self) -> &Catalog<'a> {
        &self.catalog
    }

    /// The selected harness's model rows are the previous device's: they
    /// may show, but must not pick a default model or clamp an effort.
    fn stale(&self) -> bool {
        self.harness.is_some_and(|h| self.catalog.stale(h))
    }

    fn draft_model_matches(&self) -> bool {
        let draft = self.harness.and_then(|harness| {
            let id = self.sources.draft_model(harness)?;
            if self.catalog.is_cloud() {
                self.catalog
                    .cloud_provider(harness)?
                    .resolve_model(id)
                    .map(|model| model.id.as_str())
            } else {
                self.catalog
                    .models_of(harness)
                    .filter(|_| !self.catalog.stale(harness))
                    .and_then(|models| resolve_model(harness, models, id))
                    .map_or(Some(id), |model| Some(model.id.as_str()))
            }
        });
        draft.is_some() && draft == self.model_id
    }

    /// The reasoning level picked, configured or remembered, before any
    /// clamping to the selected model's ladder.
    pub fn explicit_reasoning(&self) -> Option<ReasoningLevel> {
        let s = &self.sources;
        match s.mode {
            Mode::CloudTask(Some(choice)) => return choice.reasoning,
            Mode::Titles(_) | Mode::DefaultModel => return None,
            Mode::Composer(_) | Mode::CloudTask(None) => {}
        }
        match s.chat() {
            Chat::Listed(Some(config)) => config.reasoning,
            Chat::Listed(None) => s.draft.reasoning,
            // The level last used with this model, else the last overall.
            Chat::New | Chat::Unlisted => {
                let draft_matches = self.draft_model_matches()
                    || (!self.catalog.is_cloud() && !s.revalidate_local_model(&self.catalog));
                s.draft.reasoning.filter(|_| draft_matches).or_else(|| {
                    self.harness
                        .and_then(|h| s.sticky.reasoning_for(h, self.model_id))
                        .or(s.sticky.reasoning)
                })
            }
        }
    }

    /// The selected model's effort ladder, else its agent's.
    pub fn ladder(&self) -> Vec<ReasoningLevel> {
        let Some(model) = self.model.filter(|_| self.sources.levels) else {
            return Vec::new();
        };
        if model.id.starts_with("managed/") || !model.reasoning_levels.is_empty() {
            return model.reasoning_levels.clone();
        }
        self.descriptor()
            .map(|d| d.reasoning_levels.clone())
            .unwrap_or_default()
    }

    /// The effort the run uses: concrete once the model is known, clamped
    /// to what it offers.
    pub fn reasoning(&self) -> Option<ReasoningLevel> {
        if self.sources.settings() || !self.sources.configurable {
            return None;
        }
        let explicit = self.explicit_reasoning();
        // Nothing to clamp against yet (or only the old device's ladder):
        // the explicit value as-is resolves to a concrete level on load.
        if self.stale() || self.model.is_none() {
            return explicit;
        }
        clamp_reasoning(explicit, &self.ladder())
    }

    /// The explicit (non-default) option picks: a saved config's own, else
    /// the remembered picks for the model this resolves to, plus an account
    /// picked on this canvas. On Cloud, only what the cloud catalog offers:
    /// this computer's accounts and connections stay behind.
    pub fn options(&self) -> Options {
        let s = &self.sources;
        match s.mode {
            Mode::CloudTask(Some(choice)) => {
                return ResolvedRunConfig::from_cloud_choice(choice, self.catalog.cloud())
                    .model_options;
            }
            Mode::Titles(_) | Mode::DefaultModel => return Options::new(),
            Mode::Composer(_) | Mode::CloudTask(None) => {}
        }
        if !s.configurable {
            return Options::new();
        }
        let mut options = match (s.chat(), self.harness) {
            (Chat::Listed(config), _) => {
                config.map(|c| c.model_options.clone()).unwrap_or_default()
            }
            (_, None) => Options::new(),
            (_, Some(harness)) => match self.model {
                Some(model) => offered_options(
                    model,
                    s.sticky
                        .model_options_for(harness, &model.id)
                        .cloned()
                        .unwrap_or_default(),
                ),
                // Catalog not loaded (or failed): the picks were validated
                // for this exact model when made, so they are safe as-is.
                None => self
                    .model_id
                    .and_then(|id| s.sticky.model_options_for(harness, id))
                    .cloned()
                    .unwrap_or_default(),
            },
        };
        if self.catalog.is_cloud() {
            // A cloud send never carries a pick the catalog refuses.
            return cloud_options(self.model, options);
        }
        if let Some((harness, id)) = s.account
            && Some(*harness) == self.harness
        {
            options.insert(accounts::OPTION.into(), id.clone().into());
        } else if matches!(s.chat(), Chat::New)
            && let Some(harness) = self.harness
            && let Some(id) = s.sticky.account_for(harness)
        {
            options.insert(accounts::OPTION.into(), id.to_owned().into());
        }
        options
    }

    /// What a send carries.
    pub fn resolved(&self) -> ResolvedRunConfig {
        let s = &self.sources;
        if let Mode::CloudTask(Some(choice)) = s.mode {
            return ResolvedRunConfig::from_cloud_choice(choice, self.catalog.cloud());
        }
        let (sandbox, plan) = match s.chat() {
            Chat::New => (
                s.draft.sandbox.unwrap_or_else(|| s.permission.sandbox()),
                s.draft.plan,
            ),
            Chat::Unlisted => (s.permission.sandbox(), false),
            // A chat saved without a config keeps the conservative default.
            Chat::Listed(config) => (
                config.map(|c| c.sandbox).unwrap_or_default(),
                config.is_some_and(|c| c.plan),
            ),
        };
        // A catalog still from the previous device must not pick for this
        // one (its default model, its effort ladder): send only what was
        // chosen or remembered, as when no catalog has loaded.
        let (model, reasoning) = if self.stale() {
            (self.model_id.map(str::to_owned), self.explicit_reasoning())
        } else {
            (
                self.model
                    .map(|m| m.id.clone())
                    // Catalog not loaded (offline): still send the id we know.
                    .or_else(|| self.model_id.map(str::to_owned)),
                self.reasoning(),
            )
        };
        let mut resolved = ResolvedRunConfig {
            harness: self.harness,
            model,
            reasoning,
            model_options: self.options(),
            sandbox,
            plan,
        };
        if let Some(harness) = resolved.harness.as_mut()
            && !self.catalog.is_cloud()
        {
            if self.leaves_claude_code_to_the_computer() {
                *harness = HarnessId::ClaudeCode;
                resolved.model_options.insert(
                    zuse_providers::claude::CONNECTION_OPTION.into(),
                    zuse_providers::claude::COMPUTER_CONNECTION.into(),
                );
            }
            to_wire(harness, &mut resolved.model_options);
        }
        resolved
    }

    /// A new chat nobody pointed at a Claude Code connection: the computer
    /// running it decides (its CLIProxyAPI setup, else its own sign-in).
    fn leaves_claude_code_to_the_computer(&self) -> bool {
        let s = &self.sources;
        if !matches!(s.mode, Mode::Composer(Chat::New)) {
            return false;
        }
        match self.origin {
            Some(Origin::Remembered(harness)) => {
                harness == HarnessId::ClaudeCode && !claude_code_recorded(s.saved_default, s.sticky)
            }
            Some(Origin::Fallback(harness)) => {
                harness == HarnessId::ClaudeCode
                    || Some(harness) == self.catalog.claude_default_entry()
            }
            Some(Origin::Explicit) | None => false,
        }
    }

    /// A remembered agent can show during discovery after returning from
    /// Cloud. Sending waits for the local catalog to confirm what can run.
    pub fn local_agent_unverified(&self) -> bool {
        self.sources.revalidate_local_model(&self.catalog)
            && self.catalog.fresh_harnesses().is_none()
    }

    /// The loaded catalog offers nothing runnable: every enabled agent is
    /// missing its CLI, or nothing is enabled. False while it is loading or
    /// failed (offline sends must not be blocked on it).
    pub fn no_agents(&self) -> bool {
        self.catalog.fresh_harnesses().is_some_and(|list| {
            offered(list, matches!(self.sources.mode, Mode::Titles(_))).is_empty()
        })
    }

    /// The selection's label, from the one model-name resolver
    /// ([`zuse_protocol::model_names`]): the catalog row's when readable,
    /// else the pick's remembered label, else any name a catalog gave the
    /// id, else the id humanised. A catalog that is refreshing, emptied or
    /// missing the model never turns the name back into the raw id.
    pub fn label(&self) -> Option<String> {
        if let Some(model) = self.model {
            return Some(names::name(&model.id, Some(&model.label)));
        }
        let s = &self.sources;
        let remembered = self.harness.and_then(|h| s.sticky.model_for(h));
        let Some(id) = self.model_id else {
            // A cloud catalogue names only what it lists: never a model
            // remembered from this computer.
            return remembered
                .filter(|_| !s.revalidate_local_model(&self.catalog) && !self.catalog.is_cloud())
                .map(|m| names::name(&m.id, Some(&m.label)));
        };
        let label = remembered
            .filter(|m| m.id == id)
            .map(|m| m.label.as_str())
            .or_else(|| {
                s.saved_default
                    .filter(|saved| {
                        Some(entry(saved.provider, &saved.model_options)) == self.harness
                            && saved.model == id
                    })
                    .map(|saved| saved.label.as_str())
            });
        Some(names::name(id, label))
    }

    /// What the composer chip names the model.
    pub fn name(&self) -> ModelName {
        if self.no_agents() && self.harness.is_none() {
            return ModelName::None { no_agents: true };
        }
        if let Some(label) = self.label() {
            return ModelName::Named(label);
        }
        let models_loading = self.harness.is_some_and(|harness| {
            !matches!(
                self.catalog.models.get(&harness),
                Some(Loadable::Ready(_) | Loadable::Error(_))
            )
        });
        if self.catalog.harnesses_loading() || models_loading {
            ModelName::Loading
        } else {
            ModelName::None { no_agents: false }
        }
    }

    /// A settings picker's chip text; `None` for the composer.
    pub fn saved_label(&self) -> Option<SavedLabel> {
        let s = &self.sources;
        match s.mode {
            Mode::DefaultModel => Some(
                s.saved_default
                    .map(|saved| SavedLabel::Named(saved.label.clone()))
                    .unwrap_or(SavedLabel::AgentDefault),
            ),
            Mode::Titles(title) => Some(match (title.harness, title.model.as_deref()) {
                (None, _) => SavedLabel::SessionAgent,
                (Some(_), None) => SavedLabel::AgentDefault,
                (Some(harness), Some(id)) => SavedLabel::Named(names::name(
                    id,
                    self.catalog
                        .models_of(harness)
                        .and_then(|models| resolve_model(harness, models, id))
                        .map(|m| m.label.as_str())
                        .or_else(|| {
                            s.saved_default
                                .filter(|saved| {
                                    Some(saved.provider) == self.harness && saved.model == id
                                })
                                .map(|saved| saved.label.as_str())
                        }),
                )),
            }),
            Mode::Composer(_) | Mode::CloudTask(_) => None,
        }
    }

    /// The agent whose mark the chip wears: thread naming shows the saved
    /// agent, not the tab being browsed.
    pub fn chip_harness(&self) -> Option<HarnessId> {
        match self.sources.mode {
            Mode::Titles(title) => title.harness,
            _ => self.harness,
        }
    }

    fn descriptor(&self) -> Option<&'a HarnessDescriptor> {
        let harness = self.harness?;
        self.catalog
            .harnesses
            .ready()?
            .iter()
            .find(|d| d.id == harness)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::tests::{bare_model, descriptor};
    use serde_json::json;
    use zuse_protocol::{ModelOption, ModelOptionChoice};

    #[test]
    fn managed_models_without_reasoning_do_not_inherit_the_harness_ladder() {
        // Locally only an Unlimited credit model is ever listed.
        let mut fixture = bare_model("managed/fixture", "Fixture");
        fixture.unlimited = true;
        let mut world = World::local(&[HarnessId::Zuse]).models(HarnessId::Zuse, vec![fixture]);
        if let Loadable::Ready(ref mut descriptors) = world.harnesses {
            descriptors[0].reasoning_levels = vec![ReasoningLevel::High];
        }
        world.draft.harness = Some(HarnessId::Zuse);
        world.draft.model = Some("managed/fixture".into());
        world.draft.reasoning = Some(ReasoningLevel::High);
        assert!(world.new_chat().ladder().is_empty());
        assert_eq!(world.new_chat().reasoning(), None);
    }
    #[test]
    fn title_choices_keep_the_title_capable_agent_with_a_native_replacement() {
        let list = vec![
            descriptor(HarnessId::Codex, "Codex"),
            descriptor(HarnessId::Zuse, "Zuse"),
        ];
        assert!(
            offered(&list, true)
                .iter()
                .any(|d| d.id == HarnessId::Codex)
        );
    }

    const CONNECTION: &str = zuse_providers::claude::CONNECTION_OPTION;

    /// Everything a selection reads, owned so each case states its inputs.
    struct World {
        draft: DraftConfig,
        account: Option<(HarnessId, String)>,
        saved_default: Option<DefaultModelSelection>,
        sticky: ComposerDefaults,
        permission: PermissionMode,
        configurable: bool,
        harnesses: Loadable<Vec<HarnessDescriptor>>,
        harnesses_stale: bool,
        models: HashMap<HarnessId, Loadable<Vec<Model>>>,
        stale_models: HashSet<HarnessId>,
        /// `Some` for a cloud chat: its catalogue, `None` while it loads.
        cloud: Option<Option<CloudAgentCatalog>>,
        /// The server's offers behind a cloud catalogue.
        offers: Option<Offers>,
        hidden: HashMap<HarnessId, Vec<Model>>,
    }

    impl World {
        /// A local catalog listing `harnesses` with no models loaded yet.
        fn local(harnesses: &[HarnessId]) -> Self {
            Self {
                draft: DraftConfig::default(),
                account: None,
                saved_default: None,
                sticky: ComposerDefaults::default(),
                permission: PermissionMode::default(),
                configurable: true,
                harnesses: Loadable::Ready(
                    harnesses
                        .iter()
                        .map(|&h| descriptor(h, &format!("{h:?}")))
                        .collect(),
                ),
                harnesses_stale: false,
                models: HashMap::new(),
                stale_models: HashSet::new(),
                cloud: None,
                offers: None,
                hidden: HashMap::new(),
            }
        }

        /// A cloud computer's catalogue, as the picker derives its lists.
        fn cloud(catalog: Option<CloudAgentCatalog>) -> Self {
            let mut world = Self::local(&[]);
            world.harnesses = Loadable::Idle;
            if let Some(catalog) = &catalog {
                world.harnesses = Loadable::Ready(
                    catalog
                        .providers
                        .iter()
                        .map(|p| descriptor(p.id, &p.name))
                        .collect(),
                );
                world.models = catalog
                    .providers
                    .iter()
                    .map(|p| (p.id, Loadable::Ready(p.models.clone())))
                    .collect();
            }
            world.cloud = Some(catalog);
            world
        }

        fn models(mut self, harness: HarnessId, models: Vec<Model>) -> Self {
            self.models.insert(harness, Loadable::Ready(models));
            self
        }

        fn select<'a>(&'a self, mode: Mode<'a>) -> Selection<'a> {
            let source = match &self.cloud {
                Some(catalog) => Source::Cloud(catalog.as_ref()),
                None => Source::Local {
                    harnesses_stale: self.harnesses_stale,
                    stale_models: &self.stale_models,
                },
            };
            select(
                Sources {
                    mode,
                    draft: &self.draft,
                    account: self.account.as_ref(),
                    saved_default: self.saved_default.as_ref(),
                    sticky: &self.sticky,
                    permission: self.permission,
                    configurable: self.configurable,
                    levels: true,
                },
                Catalog {
                    harnesses: &self.harnesses,
                    models: &self.models,
                    hidden: Some(&self.hidden),
                    source,
                    offers: self.offers.as_ref(),
                },
            )
        }

        fn new_chat(&self) -> Selection<'_> {
            self.select(Mode::Composer(Chat::New))
        }
    }

    fn laddered(id: &str, label: &str) -> Model {
        let mut model = bare_model(id, label);
        model.reasoning_levels = vec![
            ReasoningLevel::Low,
            ReasoningLevel::Medium,
            ReasoningLevel::High,
        ];
        model
    }

    fn with_option(mut model: Model, id: &str, choices: &[&str]) -> Model {
        model.options.push(ModelOption {
            id: id.into(),
            label: id.into(),
            choices: choices
                .iter()
                .map(|c| ModelOptionChoice {
                    id: (*c).into(),
                    label: (*c).into(),
                })
                .collect(),
            default_choice: choices[0].into(),
        });
        model
    }

    fn options(value: serde_json::Value) -> Options {
        serde_json::from_value(value).unwrap()
    }

    fn chat_config(harness: HarnessId, model: &str, value: serde_json::Value) -> ChatConfig {
        ChatConfig {
            harness,
            model: Some(model.into()),
            reasoning: Some(ReasoningLevel::Medium),
            model_options: options(value),
            sandbox: SandboxLevel::Auto,
            plan: true,
        }
    }

    fn saved_default(harness: HarnessId, model: &str, label: &str) -> DefaultModelSelection {
        DefaultModelSelection {
            provider: harness,
            model: model.into(),
            label: label.into(),
            model_options: Default::default(),
        }
    }

    fn cloud_catalog(providers: &[(HarnessId, &str, &[&str])]) -> CloudAgentCatalog {
        CloudAgentCatalog {
            providers: providers
                .iter()
                .map(|(id, default, models)| CloudAgentModels {
                    id: *id,
                    name: format!("{id:?}"),
                    default_model: (*default).into(),
                    models: models.iter().map(|m| laddered(m, m)).collect(),
                })
                .collect(),
        }
    }

    #[test]
    fn cloud_credits_require_an_explicit_model_choice() {
        let mut world = World::cloud(Some(cloud_catalog(&[(
            HarnessId::Zuse,
            "",
            &["managed/fixture"],
        )])));
        world.saved_default = Some(saved_default(HarnessId::Zuse, "managed/fixture", "Fixture"));
        world
            .sticky
            .remember_model(HarnessId::Zuse, "managed/fixture".into(), "Fixture".into());
        assert_eq!(world.new_chat().resolved().model, None);
        world.draft.harness = Some(HarnessId::Zuse);
        world.draft.model = Some("managed/fixture".into());
        assert_eq!(
            world.new_chat().resolved().model.as_deref(),
            Some("managed/fixture")
        );
    }

    /// The copy-pasted cloud-binding check once missed a getter, so the chip
    /// read the draft while a send carried the stored choice. Whatever the
    /// catalog holds (a stale local list, a cloud catalogue still loading or
    /// one whose default differs), the stored choice is the whole answer.
    #[test]
    fn a_cloud_choice_wins_over_any_catalog_draft_or_memory() {
        let choice = chat_config(
            HarnessId::Codex,
            "saved-model",
            json!({"serviceTier": "fast"}),
        );
        let mut stale_local = World::local(&[HarnessId::ClaudeCode])
            .models(HarnessId::ClaudeCode, vec![laddered("opus", "Opus")]);
        stale_local.harnesses_stale = true;
        stale_local.stale_models.insert(HarnessId::ClaudeCode);
        let loading = World::cloud(None);
        let mut catalog = cloud_catalog(&[(
            HarnessId::Codex,
            "different-default",
            &["different-default", "saved-model"],
        )]);
        for model in &mut catalog.providers[0].models {
            *model = with_option(model.clone(), "serviceTier", &["fast"]);
        }
        let other_default = World::cloud(Some(catalog));
        for mut world in [stale_local, loading, other_default] {
            world.draft.harness = Some(HarnessId::ClaudeCode);
            world.draft.model = Some("opus".into());
            world.draft.reasoning = Some(ReasoningLevel::Low);
            world.sticky.remember_harness(HarnessId::ClaudeCode);
            let selection = world.select(Mode::CloudTask(Some(&choice)));
            assert_eq!(selection.harness, Some(HarnessId::Codex));
            assert_eq!(selection.model_id, Some("saved-model"));
            assert_eq!(selection.explicit_reasoning(), Some(ReasoningLevel::Medium));
            assert_eq!(selection.options(), choice.model_options);
            assert_eq!(
                selection.resolved(),
                ResolvedRunConfig {
                    harness: Some(HarnessId::Codex),
                    model: Some("saved-model".into()),
                    reasoning: Some(ReasoningLevel::Medium),
                    model_options: choice.model_options.clone(),
                    sandbox: SandboxLevel::Auto,
                    plan: false,
                }
            );
        }
    }

    /// A cloud chat with no stored choice yet accepts only what its
    /// computer lists: a remembered local agent or retired model falls to
    /// the catalogue's own default, and a family alias resolves to a row.
    /// The owner's Cloud offers: Codex connected (its models native, so
    /// listed under Zuse's harness), Claude not, and credits. The catalogue
    /// is what the picker lists from them.
    fn codex_and_credits() -> World {
        use zuse_protocol::cloud_connections::ConnectionOwner;
        use zuse_protocol::cloud_launch::{Offer, OfferPayer};
        let models = |ids: &[&str]| ids.iter().map(|id| laddered(id, id)).collect::<Vec<_>>();
        let offers = Offers {
            offers: vec![
                Offer {
                    id: "claude:connect".into(),
                    agent: HarnessId::ClaudeCode,
                    name: "Claude".into(),
                    payer: OfferPayer::ConnectRequired,
                    models: vec![],
                    default_model: None,
                },
                Offer {
                    id: "codex:c1".into(),
                    agent: HarnessId::Codex,
                    name: "Codex".into(),
                    payer: OfferPayer::Connection {
                        connection_id: "c1".into(),
                        owner: ConnectionOwner::Member,
                        label: None,
                    },
                    models: models(&["chatgpt/gpt-6.1-sol", "chatgpt/gpt-6.3-astra"]),
                    default_model: Some("chatgpt/gpt-6.1-sol".into()),
                },
                Offer {
                    id: "zuse:credits".into(),
                    agent: HarnessId::Zuse,
                    name: "Zuse".into(),
                    payer: OfferPayer::Credits,
                    models: models(&["managed/deepseek-v4-flash"]),
                    default_model: None,
                },
            ],
        };
        let mut world = World::cloud(Some(cloud_catalog(&[(
            HarnessId::Zuse,
            "chatgpt/gpt-6.1-sol",
            &[
                "chatgpt/gpt-6.1-sol",
                "chatgpt/gpt-6.3-astra",
                "managed/deepseek-v4-flash",
            ],
        )])));
        world.offers = Some(offers);
        world
    }

    /// Switching a new chat to Cloud with a model this computer signs in to
    /// itself: the same model on Cloud, chosen by the Launch resolver, and
    /// never the local label on the chip.
    #[test]
    fn a_local_pick_on_cloud_runs_the_same_model_through_the_resolver() {
        let mut world = codex_and_credits();
        world.draft.harness = Some(HarnessId::Zuse);
        world.draft.model = Some("local/codex/gpt-6.3-astra".into());
        world.sticky.remember_model(
            HarnessId::Zuse,
            "local/codex/gpt-6.3-astra".into(),
            "GPT-6.3-Astra · codex (local)".into(),
        );
        let selection = world.new_chat();
        assert_eq!(selection.harness, Some(HarnessId::Zuse));
        assert_eq!(selection.model_id, Some("chatgpt/gpt-6.3-astra"));
        assert!(selection.model.is_some());
        assert_eq!(selection.cloud_refusal, None);
        // The row only repeats its id: the chip reads a name, never the id.
        assert_eq!(selection.label().as_deref(), Some("GPT-6.3 Astra"));

        // A local model Cloud doesn't list: the connected agent's default,
        // never credits.
        world.sticky = ComposerDefaults::default();
        world.draft.model = Some("local/codex/gpt-retired".into());
        let selection = world.new_chat();
        assert_eq!(selection.model_id, Some("chatgpt/gpt-6.1-sol"));

        // A Claude pick with Claude unconnected: Settings' default next.
        world.draft.harness = Some(HarnessId::ClaudeCode);
        world.draft.model = Some("claude-opus-5-5".into());
        world.saved_default = Some(saved_default(
            HarnessId::Zuse,
            "chatgpt/gpt-6.3-astra",
            "GPT-6.3-Astra",
        ));
        assert_eq!(world.new_chat().model_id, Some("chatgpt/gpt-6.3-astra"));
    }

    /// Only credits and no pick of one: no model, a remembered local label
    /// never shows, and the refusal says what to do.
    #[test]
    fn a_cloud_chat_with_nothing_connected_says_what_to_do() {
        let mut world = codex_and_credits();
        let offers = world.offers.as_mut().unwrap();
        offers
            .offers
            .retain(|offer| offer.agent != HarnessId::Codex);
        world.cloud = Some(Some(cloud_catalog(&[(
            HarnessId::Zuse,
            "",
            &["managed/deepseek-v4-flash"],
        )])));
        world.models = HashMap::from([(
            HarnessId::Zuse,
            Loadable::Ready(vec![laddered(
                "managed/deepseek-v4-flash",
                "managed/deepseek-v4-flash",
            )]),
        )]);
        world.draft.harness = Some(HarnessId::Zuse);
        world.draft.model = Some("local/codex/gpt-6.3-astra".into());
        world.sticky.remember_model(
            HarnessId::Zuse,
            "local/codex/gpt-6.3-astra".into(),
            "GPT-6.3-Astra · codex (local)".into(),
        );
        let selection = world.new_chat();
        assert!(selection.model.is_none());
        assert_eq!(selection.label(), None);
        assert_eq!(selection.cloud_refusal, Some(Refusal::CreditsNeedPick));
    }

    /// A started chat's saved choice is the whole answer, a credit model
    /// and a Codex model alike.
    #[test]
    fn a_started_cloud_chat_keeps_its_credit_or_codex_model() {
        let world = codex_and_credits();
        for (harness, model) in [
            (HarnessId::Zuse, "managed/deepseek-v4-flash"),
            (HarnessId::Zuse, "chatgpt/gpt-6.3-astra"),
        ] {
            let choice = chat_config(harness, model, json!({}));
            let selection = world.select(Mode::CloudTask(Some(&choice)));
            assert_eq!(selection.model_id, Some(model));
            assert_eq!(selection.model.map(|m| m.id.as_str()), Some(model));
            assert_eq!(selection.cloud_refusal, None);
            assert_eq!(selection.resolved().model.as_deref(), Some(model));
        }
    }

    #[test]
    fn a_cloud_catalogue_accepts_only_what_it_lists() {
        let mut world = World::cloud(Some(cloud_catalog(&[
            (HarnessId::Codex, "gpt-sol", &["gpt-sol", "gpt-luna"]),
            (
                HarnessId::ClaudeCode,
                "claude-sonnet-5",
                &["claude-sonnet-5", "claude-opus-5"],
            ),
        ])));
        world
            .sticky
            .remember_model(HarnessId::Codex, "retired".into(), "Retired".into());
        world
            .sticky
            .remember_model(HarnessId::Opencode, "big".into(), "Big".into());
        let selection = world.select(Mode::CloudTask(None));
        assert_eq!(
            selection.harness,
            Some(HarnessId::Codex),
            "first listed agent"
        );
        assert_eq!(selection.model_id, Some("gpt-sol"));
        assert_eq!(selection.label().as_deref(), Some("GPT Sol"));

        world.draft.harness = Some(HarnessId::Opencode);
        world.draft.model = Some("gpt-luna".into());
        assert_eq!(world.new_chat().model_id, Some("gpt-sol"));

        world.draft.harness = Some(HarnessId::ClaudeCode);
        world.draft.model = Some("opus".into());
        let selection = world.new_chat();
        assert_eq!(selection.model_id, Some("claude-opus-5"));
        let resolved = selection.resolved();
        assert_eq!(resolved.model.as_deref(), Some("claude-opus-5"));
        assert!(
            !resolved.model_options.contains_key(CONNECTION),
            "a cloud run never takes this computer's Claude connection"
        );
    }

    #[test]
    fn a_cloud_selection_keeps_draft_effort_only_for_the_matching_model() {
        let mut world = World::cloud(Some(cloud_catalog(&[(
            HarnessId::ClaudeCode,
            "claude-opus-5",
            &["claude-opus-5", "claude-sonnet-5"],
        )])));
        world.draft.harness = Some(HarnessId::ClaudeCode);
        world.draft.model = Some("local-only".into());
        world.draft.reasoning = Some(ReasoningLevel::High);
        world.sticky.remember_model(
            HarnessId::ClaudeCode,
            "claude-sonnet-5".into(),
            "Sonnet".into(),
        );
        world.sticky.remember_reasoning(
            HarnessId::ClaudeCode,
            Some("claude-sonnet-5"),
            ReasoningLevel::Low,
        );
        let resolved = world.new_chat().resolved();
        assert_eq!(resolved.model.as_deref(), Some("claude-sonnet-5"));
        assert_eq!(resolved.reasoning, Some(ReasoningLevel::Low));

        world.draft.model = Some("sonnet".into());
        let resolved = world.new_chat().resolved();
        assert_eq!(resolved.model.as_deref(), Some("claude-sonnet-5"));
        assert_eq!(resolved.reasoning, Some(ReasoningLevel::High));
    }

    /// #590: the server refuses a message naming an option outside the cloud
    /// catalog, so this computer's account, its Claude connection and retired
    /// picks stay behind, in a new cloud chat and in a bound one.
    #[test]
    fn a_cloud_run_sends_only_options_the_cloud_catalog_offers() {
        let saved = json!({
            "fastMode": "on", "effortMode": "retired",
            accounts::OPTION: "personal", CONNECTION: "direct",
        });
        let mut catalog = cloud_catalog(&[(HarnessId::ClaudeCode, "opus", &["opus"])]);
        let model = &mut catalog.providers[0].models[0];
        *model = with_option(model.clone(), "fastMode", &["on"]);
        let choice = chat_config(HarnessId::ClaudeCode, "opus", saved.clone());
        let offered = options(json!({"fastMode": "on"}));

        let mut world = World::cloud(Some(catalog));
        *world
            .sticky
            .model_options_mut(HarnessId::ClaudeCode, "opus") = options(saved);
        world.account = Some((HarnessId::ClaudeCode, "personal".into()));
        for selection in [
            world.new_chat(),
            world.select(Mode::CloudTask(Some(&choice))),
        ] {
            assert_eq!(selection.options(), offered);
            assert_eq!(selection.resolved().model_options, offered);
        }

        // Before the catalogue arrives, only the local-only picks are known
        // to be refused.
        let loading = World::cloud(None);
        assert_eq!(
            loading.select(Mode::CloudTask(Some(&choice))).options(),
            options(json!({"fastMode": "on", "effortMode": "retired"}))
        );
    }

    /// Back on a provider, the composer shows its last model at that model's
    /// last effort; a model with no effort of its own takes the last used
    /// anywhere.
    #[test]
    fn switching_provider_restores_its_last_model_and_effort() {
        let mut world = World::local(&[HarnessId::Codex, HarnessId::ClaudeCode])
            .models(
                HarnessId::Codex,
                vec![laddered("gpt-a", "A"), laddered("gpt-b", "B")],
            )
            .models(HarnessId::ClaudeCode, vec![laddered("opus", "Opus")]);
        world
            .sticky
            .remember_model(HarnessId::Codex, "gpt-b".into(), "B".into());
        world
            .sticky
            .remember_reasoning(HarnessId::Codex, Some("gpt-b"), ReasoningLevel::Low);
        world
            .sticky
            .remember_reasoning(HarnessId::ClaudeCode, Some("opus"), ReasoningLevel::High);

        world.draft.harness = Some(HarnessId::Codex);
        let selection = world.new_chat();
        assert_eq!(selection.resolved().model.as_deref(), Some("gpt-b"));
        assert_eq!(selection.reasoning(), Some(ReasoningLevel::Low));

        world.draft.model = Some("gpt-a".into());
        assert_eq!(world.new_chat().reasoning(), Some(ReasoningLevel::High));

        world.draft = DraftConfig {
            harness: Some(HarnessId::ClaudeCode),
            ..Default::default()
        };
        let selection = world.new_chat();
        assert_eq!(selection.resolved().model.as_deref(), Some("opus"));
        assert_eq!(selection.reasoning(), Some(ReasoningLevel::High));
    }

    /// An explicit id the catalog doesn't list keeps its identity (and its
    /// remembered label) instead of silently becoming the catalog default.
    /// Claude Code and the Zuse agent list models by maker; other agents
    /// keep their own group.
    #[test]
    fn models_are_grouped_by_maker_except_other_agents() {
        use super::super::{ModelGroup, ModelMaker};
        let model = |id: &str, label: &str| laddered(id, label);
        assert_eq!(
            ModelGroup::of(HarnessId::ClaudeCode, &model("default", "Default")),
            ModelGroup::Maker(ModelMaker::Claude)
        );
        assert_eq!(
            ModelGroup::of(HarnessId::Zuse, &model("local/codex/gpt-6.1", "GPT-6.1")),
            ModelGroup::Maker(ModelMaker::OpenAi)
        );
        assert_eq!(
            ModelGroup::of(HarnessId::Zuse, &model("managed/kimi-k3", "Kimi K3")),
            ModelGroup::Maker(ModelMaker::Kimi)
        );
        assert_eq!(
            ModelGroup::of(
                HarnessId::Antigravity,
                &model("gemini-3-pro", "Gemini 3 Pro")
            ),
            ModelGroup::Agent(HarnessId::Antigravity)
        );
    }

    /// Codex and Grok models run through the Zuse agent on the same sign-in:
    /// new chats are not offered those agents, but chats using them continue.
    #[test]
    fn codex_and_grok_are_kept_for_existing_chats_only() {
        let world = World::local(&[HarnessId::Codex, HarnessId::Grok, HarnessId::Zuse])
            .models(HarnessId::Codex, vec![laddered("gpt-a", "A")])
            .models(HarnessId::Zuse, vec![laddered("local/codex/gpt-a", "A")]);
        assert_eq!(world.new_chat().harness, Some(HarnessId::Zuse));
        let existing = chat_config(HarnessId::Codex, "gpt-a", json!({}));
        let selection = world.select(Mode::Composer(Chat::Listed(Some(&existing))));
        assert_eq!(selection.harness, Some(HarnessId::Codex));
    }

    #[test]
    fn a_cloud_model_pick_must_exist_in_the_fresh_local_catalog() {
        let mut world = World::local(&[HarnessId::Zuse]).models(
            HarnessId::Zuse,
            vec![
                laddered("local-model", "Local model"),
                laddered("shared-model", "Shared model"),
            ],
        );
        world.draft = DraftConfig {
            harness: Some(HarnessId::Zuse),
            model: Some("cloud-model".into()),
            reasoning: Some(ReasoningLevel::Low),
            revalidate_local_model: true,
            ..Default::default()
        };
        world
            .sticky
            .remember_model(HarnessId::Zuse, "cloud-model".into(), "Cloud model".into());
        let resolved = world.new_chat().resolved();
        assert_eq!(resolved.model.as_deref(), Some("local-model"));
        assert_eq!(resolved.reasoning, Some(ReasoningLevel::High));

        world.draft.model = Some("shared-model".into());
        world.stale_models.insert(HarnessId::Zuse);
        assert_eq!(world.new_chat().resolved().model, None);
        world.stale_models.clear();
        let resolved = world.new_chat().resolved();
        assert_eq!(resolved.model.as_deref(), Some("shared-model"));
        assert_eq!(resolved.reasoning, Some(ReasoningLevel::Low));
    }

    #[test]
    fn returning_to_local_credits_requires_an_explicit_model_choice() {
        // Locally only an Unlimited credit model is ever listed.
        let mut unlimited = laddered("managed/fixture", "Fixture");
        unlimited.unlimited = true;
        let mut world = World::local(&[HarnessId::Zuse]).models(
            HarnessId::Zuse,
            vec![unlimited, laddered("local-model", "Local model")],
        );
        world.draft.harness = Some(HarnessId::Zuse);
        world.draft.revalidate_local_model = true;
        world.saved_default = Some(saved_default(HarnessId::Zuse, "managed/fixture", "Fixture"));
        world
            .sticky
            .remember_model(HarnessId::Zuse, "managed/fixture".into(), "Fixture".into());
        assert_eq!(
            world.new_chat().resolved().model.as_deref(),
            Some("local-model")
        );
        world.draft.model = Some("managed/fixture".into());
        assert_eq!(
            world.new_chat().resolved().model.as_deref(),
            Some("managed/fixture")
        );
    }

    /// The owner's report (2026-12-20): a credit model picked on a Cloud
    /// canvas showed as "Kimi K3 · Credits" in a new chat on this computer
    /// once the canvas went local without `leave_cloud` (so without
    /// revalidation), because the draft id was kept "listed or not".
    #[test]
    fn a_credit_pick_never_carries_over_to_a_chat_on_this_computer() {
        let mut world = World::local(&[HarnessId::Zuse]).models(
            HarnessId::Zuse,
            vec![laddered("local-model", "Local model")],
        );
        world.draft.harness = Some(HarnessId::Zuse);
        world.draft.model = Some("managed/kimi-k3".into());
        assert_ne!(
            world.new_chat().resolved().model.as_deref(),
            Some("managed/kimi-k3")
        );
        // Revalidating (the canvas left Cloud through `leave_cloud`) agrees.
        world.draft.revalidate_local_model = true;
        assert_eq!(
            world.new_chat().resolved().model.as_deref(),
            Some("local-model")
        );
        // An Unlimited model the add-on covers is a pick like any other.
        let mut unlimited = laddered("managed/qwen4-35b-a3b", "Qwen4 35B");
        unlimited.unlimited = true;
        world = world.models(
            HarnessId::Zuse,
            vec![unlimited, laddered("local-model", "Local model")],
        );
        world.draft.model = Some("managed/qwen4-35b-a3b".into());
        for revalidate in [false, true] {
            world.draft.revalidate_local_model = revalidate;
            assert_eq!(
                world.new_chat().resolved().model.as_deref(),
                Some("managed/qwen4-35b-a3b")
            );
        }
    }

    /// Only an unset choice follows the default.
    #[test]
    fn an_explicit_model_missing_from_the_catalog_keeps_its_identity() {
        let mut world = World::local(&[HarnessId::Gemini]).models(
            HarnessId::Gemini,
            vec![laddered("fresh-default", "Fresh default")],
        );
        world
            .sticky
            .remember_labels([("saved-model", "Remembered model")].into_iter());
        let config = ChatConfig {
            reasoning: Some(ReasoningLevel::XHigh),
            ..chat_config(
                HarnessId::Gemini,
                "saved-model",
                json!({"serviceTier": "fast"}),
            )
        };
        let selection = world.select(Mode::Composer(Chat::Listed(Some(&config))));
        assert!(selection.model.is_none());
        assert_eq!(selection.label().as_deref(), Some("Remembered model"));
        let resolved = selection.resolved();
        assert_eq!(resolved.model.as_deref(), Some("saved-model"));
        assert_eq!(
            resolved.reasoning,
            Some(ReasoningLevel::XHigh),
            "nothing to clamp to"
        );
        assert_eq!(resolved.model_options["serviceTier"], "fast");

        let selection = world.new_chat();
        assert_eq!(
            selection.model.map(|m| m.id.as_str()),
            Some("fresh-default")
        );
        assert_eq!(
            selection.reasoning(),
            Some(ReasoningLevel::High),
            "an implicit choice runs at the model's default effort"
        );
    }

    /// Remembered option picks belong to the model they were made on: a
    /// loaded catalog drops ones the model doesn't offer (a 1M context must
    /// not ride along with Haiku); without a catalog they go as remembered.
    #[test]
    fn remembered_options_follow_the_model_they_were_made_on() {
        let opus = with_option(bare_model("opus", "Opus"), "contextWindow", &["200k", "1m"]);
        let mut world = World::local(&[HarnessId::Codex]);
        world.draft.harness = Some(HarnessId::Codex);
        world.draft.model = Some("opus".into());
        *world.sticky.model_options_mut(HarnessId::Codex, "opus") =
            options(json!({"contextWindow": "1m", "retired": "on"}));
        *world.sticky.model_options_mut(HarnessId::Codex, "haiku") = options(json!({}));

        for catalog in [
            Loadable::Idle,
            Loadable::Loading,
            Loadable::Error("down".into()),
        ] {
            world.models.insert(HarnessId::Codex, catalog);
            assert_eq!(
                world.new_chat().options(),
                options(json!({"contextWindow": "1m", "retired": "on"}))
            );
        }
        let world = World {
            models: HashMap::from([(
                HarnessId::Codex,
                Loadable::Ready(vec![opus, bare_model("haiku", "Haiku")]),
            )]),
            ..world
        };
        assert_eq!(
            world.new_chat().options(),
            options(json!({"contextWindow": "1m"}))
        );
        let mut world = world;
        world.draft.model = Some("haiku".into());
        assert!(world.new_chat().options().is_empty());
    }

    /// After a device switch the old device's rows may still show, but must
    /// not choose for the new one: no default model taken from them, no
    /// effort clamped to their ladder, and a remembered agent the old list
    /// lacks is still trusted until the new list says otherwise.
    #[test]
    fn the_previous_devices_catalog_never_picks_for_the_new_one() {
        let mut world = World::local(&[HarnessId::ClaudeCode])
            .models(HarnessId::Codex, vec![bare_model("old-default", "Old")]);
        world.harnesses_stale = true;
        world.stale_models.insert(HarnessId::Codex);
        world.sticky.remember_harness(HarnessId::Codex);
        world.sticky.reasoning = Some(ReasoningLevel::XHigh);

        let selection = world.new_chat();
        assert_eq!(selection.harness, Some(HarnessId::Codex));
        let resolved = selection.resolved();
        assert_eq!(
            resolved.model, None,
            "the old device's default is not this one's"
        );
        assert_eq!(resolved.reasoning, Some(ReasoningLevel::XHigh));
        assert_eq!(
            selection.name(),
            ModelName::Named("Old".into()),
            "rows still show"
        );

        world.harnesses_stale = false;
        world.stale_models.clear();
        assert_eq!(
            world.new_chat().harness,
            Some(HarnessId::ClaudeCode),
            "a fresh list that doesn't offer the memory moves on"
        );
    }

    /// Settings → default model shows its own saved choice (a proxied Claude
    /// Code default reads as the CLIProxyAPI entry), never the composer's
    /// last-used picks; a browsed tab without it starts on that tab's
    /// default row.
    #[test]
    fn default_model_mode_reads_only_the_saved_default() {
        let mut world = World::local(&[
            HarnessId::ClaudeCode,
            HarnessId::ClaudeProxy,
            HarnessId::Codex,
        ])
        .models(
            HarnessId::Codex,
            vec![laddered("gpt-a", "A"), laddered("gpt-b", "B")],
        )
        .models(HarnessId::ClaudeProxy, vec![laddered("opus", "Opus")]);
        world
            .sticky
            .remember_model(HarnessId::Codex, "gpt-b".into(), "B".into());
        world.sticky.reasoning = Some(ReasoningLevel::Low);

        let selection = world.select(Mode::DefaultModel);
        assert_eq!(selection.harness, Some(HarnessId::ClaudeCode));
        assert_eq!(selection.saved_label(), Some(SavedLabel::AgentDefault));

        let mut proxied = saved_default(HarnessId::ClaudeCode, "opus", "Opus · proxy");
        proxied.model_options = options(json!({ CONNECTION: "proxy" }));
        world.saved_default = Some(proxied);
        let selection = world.select(Mode::DefaultModel);
        assert_eq!(selection.harness, Some(HarnessId::ClaudeProxy));
        assert_eq!(selection.model.map(|m| m.id.as_str()), Some("opus"));
        assert_eq!(
            selection.saved_label(),
            Some(SavedLabel::Named("Opus · proxy".into()))
        );
        assert_eq!(selection.reasoning(), None);

        world.draft.harness = Some(HarnessId::Codex);
        let browsing = world.select(Mode::DefaultModel);
        assert_eq!(browsing.model_id, None);
        assert_eq!(browsing.model.map(|m| m.id.as_str()), Some("gpt-a"));
    }

    /// Settings → default model seeds new chats only; an existing chat
    /// keeps what it was saved with, and one saved before configs existed
    /// keeps the conservative access level rather than the new-chat one.
    #[test]
    fn the_saved_default_and_new_chat_access_apply_to_new_chats_only() {
        let mut world = World::local(&[HarnessId::ClaudeCode, HarnessId::Gemini]).models(
            HarnessId::Gemini,
            vec![laddered("gpt-a", "A"), laddered("gpt-b", "B")],
        );
        world.saved_default = Some(saved_default(HarnessId::Gemini, "gpt-b", "B"));
        world.sticky.remember_harness(HarnessId::ClaudeCode);
        world.permission = PermissionMode::FullAccess;

        let fresh = world.new_chat().resolved();
        assert_eq!(
            (fresh.harness, fresh.model.as_deref(), fresh.sandbox),
            (
                Some(HarnessId::Gemini),
                Some("gpt-b"),
                SandboxLevel::DangerFullAccess
            )
        );
        let legacy = world.select(Mode::Composer(Chat::Listed(None))).resolved();
        assert_eq!(legacy.harness, Some(HarnessId::ClaudeCode));
        assert_eq!(legacy.sandbox, SandboxLevel::WorkspaceWrite);
        let config = chat_config(HarnessId::Gemini, "gpt-a", json!({}));
        let saved = world
            .select(Mode::Composer(Chat::Listed(Some(&config))))
            .resolved();
        assert_eq!(saved.model.as_deref(), Some("gpt-a"));
        assert_eq!((saved.sandbox, saved.plan), (SandboxLevel::Auto, true));
    }

    /// Older chats saved a bare family alias: it is the row it names, with
    /// that model's efforts, not an extra model the catalog doesn't list.
    #[test]
    fn a_chat_on_a_model_turned_off_in_settings_keeps_its_effort() {
        let mut world = World::local(&[HarnessId::ClaudeCode]).models(
            HarnessId::ClaudeCode,
            vec![laddered("claude-fable-5-2", "Fable 5.2")],
        );
        world.hidden.insert(
            HarnessId::ClaudeCode,
            vec![laddered("claude-opus-4-8", "Opus 4.8")],
        );
        let config = chat_config(
            HarnessId::ClaudeCode,
            "claude-opus-4-8",
            serde_json::json!({}),
        );
        let chat = world.select(Mode::Composer(Chat::Listed(Some(&config))));
        assert_eq!(chat.model_id, Some("claude-opus-4-8"));
        assert_eq!(chat.label().as_deref(), Some("Opus 4.8"));
        assert!(!chat.ladder().is_empty());
        // A new chat never starts on it.
        assert_eq!(
            world.new_chat().model.map(|m| m.id.as_str()),
            Some("claude-fable-5-2")
        );
    }

    #[test]
    fn a_family_alias_is_the_row_it_names() {
        let mut world = World::local(&[HarnessId::ClaudeCode]).models(
            HarnessId::ClaudeCode,
            vec![
                laddered("claude-fable-5-1", "Fable 5.1"),
                laddered("claude-opus-5-5", "Opus 5.5"),
                laddered("claude-opus-4-8", "Opus 4.8"),
            ],
        );
        let mut config = chat_config(HarnessId::ClaudeCode, "opus", json!({}));
        config.reasoning = Some(ReasoningLevel::High);
        let selection = world.select(Mode::Composer(Chat::Listed(Some(&config))));
        assert_eq!(selection.model_id, Some("claude-opus-5-5"));
        assert_eq!(selection.ladder().len(), 3);
        assert_eq!(selection.reasoning(), Some(ReasoningLevel::High));
        // A picked alias keeps the effort picked with it.
        world.draft.harness = Some(HarnessId::ClaudeCode);
        world.draft.model = Some("opus".into());
        world.draft.reasoning = Some(ReasoningLevel::Low);
        assert_eq!(world.new_chat().reasoning(), Some(ReasoningLevel::Low));
        // A model the catalog dropped keeps its own identity.
        config.model = Some("claude-opus-3".into());
        let selection = world.select(Mode::Composer(Chat::Listed(Some(&config))));
        assert_eq!(selection.model_id, Some("claude-opus-3"));
        assert!(selection.model.is_none());
    }

    /// #530: a saved chat's own agent, model and effort outrank picks left
    /// over on the canvas (another viewer may have switched it since).
    #[test]
    fn a_saved_chats_provider_outranks_an_older_pick() {
        let mut world = World::local(&[HarnessId::ClaudeCode, HarnessId::ClaudeProxy]).models(
            HarnessId::ClaudeCode,
            vec![laddered("claude-opus-5-5", "Opus")],
        );
        world.draft.harness = Some(HarnessId::ClaudeProxy);
        world.draft.model = Some("claude-haiku-4-5".into());
        world.draft.reasoning = Some(ReasoningLevel::Low);
        let config = chat_config(
            HarnessId::ClaudeCode,
            "claude-opus-5-5",
            json!({ CONNECTION: "direct" }),
        );
        let selection = world.select(Mode::Composer(Chat::Listed(Some(&config))));
        assert_eq!(selection.harness, Some(HarnessId::ClaudeCode));
        let resolved = selection.resolved();
        assert_eq!(resolved.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(resolved.reasoning, Some(ReasoningLevel::Medium));
        assert_eq!(
            resolved.model_options,
            options(json!({ CONNECTION: "direct" }))
        );
    }

    /// #498: CLIProxyAPI is its own entry, but it runs Claude Code: a chat
    /// saved on the proxy reads as the entry and sends Claude Code through
    /// the proxy, without a saved account.
    #[test]
    fn the_cliproxyapi_entry_runs_claude_code_through_the_proxy() {
        let world = World::local(&[HarnessId::ClaudeCode, HarnessId::ClaudeProxy]);
        let config = chat_config(
            HarnessId::ClaudeCode,
            "claude-haiku-4-5",
            json!({ CONNECTION: "proxy" }),
        );
        let selection = world.select(Mode::Composer(Chat::Listed(Some(&config))));
        assert_eq!(selection.harness, Some(HarnessId::ClaudeProxy));
        let resolved = selection.resolved();
        assert_eq!(resolved.harness, Some(HarnessId::ClaudeCode));
        assert_eq!(
            resolved.model_options,
            options(json!({ CONNECTION: "proxy" }))
        );

        let mut world = world;
        world.draft.harness = Some(HarnessId::ClaudeProxy);
        world.account = Some((HarnessId::ClaudeProxy, "work".into()));
        let resolved = world.new_chat().resolved();
        assert_eq!(resolved.harness, Some(HarnessId::ClaudeCode));
        assert_eq!(
            resolved.model_options,
            options(json!({ CONNECTION: "proxy" }))
        );
    }

    /// #483/#522: an account picked from a provider's tab runs that
    /// provider's chats on it (in place of a connection), and never leaks
    /// onto another provider or a cloud run.
    #[test]
    fn a_picked_account_applies_to_its_own_provider_only() {
        let account = accounts::OPTION;
        let mut world = World::local(&[HarnessId::ClaudeCode, HarnessId::Codex]);
        world.account = Some((HarnessId::ClaudeCode, "work".into()));
        world.draft.harness = Some(HarnessId::ClaudeCode);
        assert_eq!(
            world.new_chat().resolved().model_options,
            options(json!({ account: "work" }))
        );
        world.draft.harness = Some(HarnessId::Codex);
        assert!(world.new_chat().resolved().model_options.is_empty());

        let mut cloud = World::cloud(Some(cloud_catalog(&[(
            HarnessId::ClaudeCode,
            "claude-sonnet-5",
            &["claude-sonnet-5"],
        )])));
        cloud.account = Some((HarnessId::ClaudeCode, "work".into()));
        assert!(cloud.new_chat().options().is_empty());
    }

    /// #498: a new chat nobody pointed at a Claude Code connection leaves it
    /// to the computer (its CLIProxyAPI setup, else its own sign-in), and the
    /// chip shows the entry that computer marks. A recorded connection, an
    /// explicit pick, an existing chat or a cloud run is never rewritten.
    #[test]
    fn an_unrecorded_claude_choice_is_left_to_the_computer() {
        let computer = zuse_providers::claude::COMPUTER_CONNECTION;
        let mut world = World::local(&[HarnessId::ClaudeCode, HarnessId::ClaudeProxy]);
        if let Loadable::Ready(list) = &mut world.harnesses {
            list[1].claude_default = true;
        }
        let resolved_on = |world: &World| world.new_chat().resolved();

        // Remembered without a connection (older defaults), and no memory.
        for memory in [Some(HarnessId::ClaudeCode), None] {
            world.sticky.harness = memory;
            assert_eq!(world.new_chat().harness, Some(HarnessId::ClaudeProxy));
            let resolved = resolved_on(&world);
            assert_eq!(resolved.harness, Some(HarnessId::ClaudeCode));
            assert_eq!(
                resolved.model_options,
                options(json!({ CONNECTION: computer }))
            );
        }

        world.sticky.remember_harness(HarnessId::ClaudeCode);
        assert_eq!(world.new_chat().harness, Some(HarnessId::ClaudeCode));
        assert_eq!(
            resolved_on(&world).model_options,
            options(json!({ CONNECTION: "direct" })),
            "a recorded direct choice stays direct"
        );

        world.sticky = ComposerDefaults::default();
        world.draft.harness = Some(HarnessId::ClaudeCode);
        assert_eq!(
            resolved_on(&world).model_options,
            options(json!({ CONNECTION: "direct" })),
            "an explicit pick is the user's"
        );

        world.draft = DraftConfig::default();
        let config = ChatConfig {
            model_options: Options::new(),
            ..chat_config(HarnessId::ClaudeCode, "opus", json!({}))
        };
        let existing = world
            .select(Mode::Composer(Chat::Listed(Some(&config))))
            .resolved();
        assert_eq!(
            existing.model_options,
            options(json!({ CONNECTION: "direct" }))
        );

        let cloud = World::cloud(Some(cloud_catalog(&[(
            HarnessId::ClaudeCode,
            "claude-sonnet-5",
            &["claude-sonnet-5"],
        )])));
        assert!(
            !cloud
                .new_chat()
                .resolved()
                .model_options
                .contains_key(CONNECTION)
        );
    }
}
