//! Account/profile-bound recorded usage; imports run on blocking workers and never start agents.
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use zuse_protocol::{
    Space,
    usage::{OVERVIEW, Request, SESSIONS},
    usage_prices::SetPrice,
};
use zuse_rpc::{RpcError, RpcReply};
use zuse_usage::{
    Data,
    aggregate::Selection,
    import::{Format, Importer, Source},
    pricing::Pricing,
};

#[derive(Clone)]
pub struct Usage {
    inner: Arc<Mutex<Cache>>,
    sources: Arc<Vec<Source>>,
    ledger: Option<Arc<PathBuf>>,
    pricing: Pricing,
}
struct Cache {
    importer: Importer,
    data: Option<Arc<Data>>,
    refreshed: Option<Instant>,
    ledger: Option<zuse_usage::ledger::Ledger>,
}
impl Usage {
    pub fn new(sources: Vec<Source>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Cache {
                importer: Importer::default(),
                data: None,
                refreshed: None,
                ledger: None,
            })),
            sources: Arc::new(sources),
            ledger: None,
            pricing: Pricing::bundled(),
        }
    }
    pub fn persistent(sources: Vec<Source>, ledger: PathBuf) -> Self {
        let mut usage = Self::new(sources);
        usage.ledger = Some(Arc::new(ledger));
        usage
    }
    pub fn with_pricing(mut self, pricing: Pricing) -> Self {
        self.pricing = pricing;
        self
    }
    pub fn local(journals: PathBuf) -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let roots = |name: &str, fallback: Vec<PathBuf>| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(|value| std::env::split_paths(&value).collect())
                .unwrap_or(fallback)
        };
        let mut sources = vec![
            Source::new(
                "zuse",
                "Zuse (Beta)",
                Format::Native,
                vec![journals.clone()],
            ),
            Source::new(
                "claude",
                "Claude Code",
                Format::Claude,
                roots(
                    "CLAUDE_CONFIG_DIR",
                    vec![config.join("claude"), home.join(".claude")],
                )
                .into_iter()
                .map(|p| p.join("projects"))
                .collect(),
            ),
            Source::new(
                "codex",
                "Codex",
                Format::Codex,
                roots("CODEX_HOME", vec![home.join(".codex")])
                    .into_iter()
                    .map(|p| p.join("sessions"))
                    .collect(),
            ),
            Source::new(
                "opencode",
                "OpenCode",
                Format::OpenCode,
                roots("OPENCODE_DATA_DIR", vec![data.join("opencode")]),
            ),
            Source::new(
                "amp",
                "Amp",
                Format::Amp,
                roots("AMP_DATA_DIR", vec![data.join("amp")])
                    .into_iter()
                    .map(|p| p.join("threads"))
                    .collect(),
            ),
            Source::new(
                "pi",
                "pi-agent",
                Format::Pi,
                roots("PI_AGENT_DIR", vec![home.join(".pi/agent/sessions")]),
            ),
            Source::new(
                "grok",
                "Grok",
                Format::Grok,
                roots("GROK_DATA_DIR", vec![home.join(".grok/sessions")]),
            ),
            Source::new("antigravity", "Antigravity", Format::Antigravity, {
                let base = zuse_providers::acp::antigravity_home()
                    .unwrap_or_else(|_| home.join(".gemini"));
                [
                    "antigravity-acp/conversations",
                    "antigravity-cli/conversations",
                    "antigravity/conversations",
                ]
                .into_iter()
                .map(|sub| base.join(sub))
                .collect()
            }),
        ];
        let legacy = std::env::var_os("ZUSE_USER_DATA_DIR")
            .map(PathBuf::from)
            .map(|p| vec![p.join("zuse.sqlite")])
            .unwrap_or_else(|| {
                if cfg!(target_os = "macos") {
                    vec![home.join("Library/Application Support/Zuse (Beta)/zuse.sqlite")]
                } else {
                    vec![data.join("zuse/zuse.sqlite")]
                }
            });
        sources.push(Source::new("zuse", "Zuse (Beta)", Format::Legacy, legacy));
        let profile = journals.parent().unwrap_or(&journals);
        Self::persistent(sources, profile.join("usage.sqlite"))
            .with_pricing(Pricing::cached(&profile.join("usage-pricing")))
    }
    async fn data(&self, force: bool, max_age: Duration) -> Result<Arc<Data>, RpcError> {
        let mut cache = self.inner.clone().lock_owned().await;
        if !force && cache.refreshed.is_some_and(|at| at.elapsed() < max_age) {
            if let Some(data) = cache.data.clone() {
                return Ok(data);
            }
        }
        let sources = self.sources.clone();
        let ledger_path = self.ledger.clone();
        let prices = self.pricing.load(force).await;
        let custom = self.pricing.custom().await.map_err(|error| {
            RpcError::Failed(format!("Your model prices could not be read: {error}"))
        })?;
        // Move the owned guard into the worker: disconnecting one caller cannot
        // start a second scan or lose the source cache halfway through a read.
        tokio::task::spawn_blocking(move || {
            if force {
                cache.importer.invalidate();
            }
            let mut data = cache.importer.scan(&sources);
            if let Some(path) = ledger_path {
                if cache.ledger.is_none() {
                    cache.ledger = Some(zuse_usage::ledger::Ledger::open(&path).map_err(|_| RpcError::Failed("Saved usage history could not be opened. Check profile storage and retry.".into()))?);
                }
                data = cache.ledger.as_mut().unwrap().merge(data).map_err(|_| RpcError::Failed("Saved usage history could not be updated. Check profile storage and retry.".into()))?;
            }
            // The ledger and import cache retain logged costs only, so a later
            // catalogue can reprice history even after its source file is pruned.
            prices.apply(&mut data, custom);
            let data = Arc::new(data);
            cache.data = Some(data.clone());
            cache.refreshed = Some(Instant::now());
            Ok(data)
        })
        .await
        .map_err(|_| {
            RpcError::Failed("Local usage history could not be read. Retry to scan again.".into())
        })?
    }
    /// Everything recorded on this computer, at most a minute old.
    pub async fn recorded(&self) -> Result<Arc<Data>, RpcError> {
        self.data(false, Duration::from_secs(60)).await
    }
    /// Sets or removes the user's own price for a model. The next report is
    /// estimated again, history included.
    pub async fn set_price(&self, change: SetPrice) -> Result<(), RpcError> {
        // Held until the saved estimates are gone, so none of them outlives
        // the price they were made with.
        let mut cache = self.inner.lock().await;
        self.pricing.set(change).await.map_err(RpcError::Failed)?;
        cache.data = None;
        Ok(())
    }
    pub async fn attributed(
        &self,
        workspace: &crate::workspace_host::WorkspaceHost,
        device_id: &str,
        force_refresh: bool,
    ) -> Result<Vec<zuse_usage::aggregate::AttributedRecord>, RpcError> {
        use std::collections::HashMap;
        use zuse_protocol::usage::MeteredRecord;
        use zuse_usage::aggregate::AttributedRecord;
        use zuse_usage::import::source_for_harness;

        let chats = workspace
            .read_chats()
            .map_err(|err| RpcError::Failed(err.to_string()))?;
        let data = self.data(force_refresh, Duration::from_secs(5)).await?;
        let local_chats: Vec<_> = chats
            .iter()
            .filter(|chat| chat.device_id == device_id)
            .collect();
        let by_chat: HashMap<_, _> = local_chats
            .iter()
            .map(|chat| (chat.id.as_str(), *chat))
            .collect();
        let mut by_session = HashMap::new();
        let mut associate = |source, session, chat: &zuse_protocol::Chat| {
            let existing = by_session
                .entry((source, session))
                .or_insert_with(|| Some(chat.id.clone()));
            if existing.as_deref() != Some(chat.id.as_str()) {
                *existing = None;
            }
        };
        for chat in local_chats {
            let Some(session) = chat
                .harness_session_id
                .as_deref()
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let harness = workspace
                .chat_harness_session_owner(&chat.id, session)
                .or_else(|| chat.config.as_ref().map(|config| config.harness));
            if let Some(source) = harness.and_then(source_for_harness) {
                associate(source, session, chat);
            }
        }
        for link in &data.session_links {
            if let Some(chat) = by_chat.get(link.chat_id.as_str()) {
                associate(link.source_id.as_str(), link.session_id.as_str(), chat);
            }
        }
        let mut funding_by_session = HashMap::<_, Vec<_>>::new();
        for window in &data.funding_windows {
            funding_by_session
                .entry((window.chat_id.as_str(), window.session_id.as_str()))
                .or_default()
                .push(window);
        }
        for windows in funding_by_session.values_mut() {
            windows.sort_by_key(|window| window.start);
        }
        Ok(data
            .records
            .iter()
            .filter_map(|record| {
                if record.possible_duplicate {
                    return None;
                }
                let session = record
                    .harness_session_id
                    .as_deref()
                    .or(record.session_id.as_deref())?;
                let chat = if record.source_id == "zuse" && record.confidence == "partial" {
                    by_chat.get(session).copied()
                } else {
                    by_session
                        .get(&(record.source_id.as_str(), session))
                        .and_then(Option::as_deref)
                        .and_then(|id| by_chat.get(id).copied())
                }?;
                let funding = (record.source_id == "codex")
                    .then(|| {
                        let windows = funding_by_session.get(&(chat.id.as_str(), session))?;
                        let end =
                            windows.partition_point(|window| window.start <= record.started_at);
                        let window = windows.get(end.checked_sub(1)?)?;
                        (record.ended_at <= window.end).then_some(window.funding)
                    })
                    .flatten();
                Some(AttributedRecord {
                    machine_id: device_id.into(),
                    machine_label: device_id.into(),
                    chat_id: chat.id.clone(),
                    chat_label: chat.title.clone().unwrap_or_else(|| "Untitled chat".into()),
                    usage: MeteredRecord {
                        id: record.id.clone(),
                        model: record.model.clone(),
                        started_at: record.started_at,
                        ended_at: record.ended_at,
                        tokens: record.tokens.clone(),
                        cost_usd: record.cost_usd,
                        funding,
                        partial: record.confidence == "partial" || record.source_id == "grok",
                    },
                })
            })
            .collect())
    }

    pub async fn handle(
        &self,
        method: &str,
        request: Request,
        workspace: &crate::workspace_host::WorkspaceHost,
        spaces: &[Space],
        device_id: &str,
    ) -> Result<RpcReply, RpcError> {
        if !matches!(method, OVERVIEW | SESSIONS) {
            return Err(RpcError::UnknownMethod(method.into()));
        }
        let project_paths = match request.project_id.as_deref() {
            None => None,
            Some(id) => {
                let selected = spaces.iter().find(|space| space.id == id).ok_or_else(|| {
                    RpcError::BadParams("Usage project is unavailable on this host.".into())
                })?;
                let key = zuse_protocol::view::project_key(selected);
                Some(
                    spaces
                        .iter()
                        .filter(|space| {
                            space.device_id == device_id
                                && zuse_protocol::view::project_key(space) == key
                        })
                        .map(|space| space.path.clone())
                        .collect(),
                )
            }
        };
        let selection = Selection {
            since: request.since,
            until: request.until,
            project_paths,
            timezone: request.timezone.clone(),
        };
        selection.validate().map_err(RpcError::BadParams)?;
        let data = self
            .data(request.force_refresh, Duration::from_secs(60))
            .await?;
        let enriched = Self::enrich_missing_paths(&data, workspace, spaces, device_id)?;
        let data = enriched.as_ref().unwrap_or(&data);
        if method == OVERVIEW {
            RpcReply::value(
                &data
                    .overview(&selection, chrono::Utc::now())
                    .map_err(RpcError::BadParams)?,
            )
        } else {
            RpcReply::value(
                &data
                    .sessions(&selection, &request)
                    .map_err(RpcError::BadParams)?,
            )
        }
    }

    fn enrich_missing_paths(
        data: &Data,
        workspace: &crate::workspace_host::WorkspaceHost,
        spaces: &[Space],
        device_id: &str,
    ) -> Result<Option<Data>, RpcError> {
        use std::collections::HashMap;
        use zuse_usage::import::source_for_harness;

        if !data
            .records
            .iter()
            .any(|record| record.project_path.is_none() && record.workspace_path.is_none())
        {
            return Ok(None);
        }
        let chats = workspace
            .read_chats()
            .map_err(|err| RpcError::Failed(err.to_string()))?;
        let local_chats: Vec<_> = chats
            .iter()
            .filter(|chat| chat.device_id == device_id)
            .collect();
        let by_chat: HashMap<_, _> = local_chats
            .iter()
            .map(|chat| (chat.id.as_str(), *chat))
            .collect();
        let mut by_session = HashMap::new();
        let mut associate = |source, session, chat: &zuse_protocol::Chat| {
            let existing = by_session
                .entry((source, session))
                .or_insert_with(|| Some(chat.id.clone()));
            if existing.as_deref() != Some(chat.id.as_str()) {
                *existing = None;
            }
        };
        for chat in local_chats {
            let Some(session) = chat
                .harness_session_id
                .as_deref()
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let harness = workspace
                .chat_harness_session_owner(&chat.id, session)
                .or_else(|| chat.config.as_ref().map(|config| config.harness));
            if let Some(source) = harness.and_then(source_for_harness) {
                associate(source, session, chat);
            }
        }
        for link in &data.session_links {
            if let Some(chat) = by_chat.get(link.chat_id.as_str()) {
                associate(link.source_id.as_str(), link.session_id.as_str(), chat);
            }
        }
        let space_paths: HashMap<_, _> = spaces
            .iter()
            .filter(|space| space.device_id == device_id && !space.path.is_empty())
            .map(|space| (space.id.as_str(), space.path.as_str()))
            .collect();
        let mut cloned: Option<Data> = None;
        for (idx, record) in data.records.iter().enumerate() {
            if record.project_path.is_some() || record.workspace_path.is_some() {
                continue;
            }
            let Some(session) = record
                .harness_session_id
                .as_deref()
                .or(record.session_id.as_deref())
            else {
                continue;
            };
            let chat = if record.source_id == "zuse" && record.confidence == "partial" {
                by_chat.get(session).copied()
            } else {
                by_session
                    .get(&(record.source_id.as_str(), session))
                    .and_then(Option::as_deref)
                    .and_then(|id| by_chat.get(id).copied())
            };
            let Some(path) = chat.and_then(|chat| {
                chat.harness_session_cwd
                    .as_deref()
                    .filter(|p| !p.is_empty())
                    .or_else(|| chat.cwd.as_deref().filter(|p| !p.is_empty()))
                    .or_else(|| {
                        chat.space_id
                            .as_deref()
                            .and_then(|id| space_paths.get(id).copied())
                    })
            }) else {
                continue;
            };
            let target = cloned.get_or_insert_with(|| data.clone());
            target.records[idx].project_path = Some(path.to_string());
            target.records[idx].workspace_path = Some(path.to_string());
        }
        Ok(cloned)
    }
}
