//! Settings → Providers as a list and a detail pane: every agent on the left
//! (set up first, then the ones still to install), the selected one on the
//! right with its Accounts, Models and Settings.
use super::*;
use zuse_protocol::{
    AgentAccountsSnapshot, ClaudeConnection, CustomModel, InferenceEndpoint,
    InferenceEndpointModel, InferenceProtocol, ModelApiKey, ProviderModel, ProviderModelPrefs,
    ProxyHealth, SaveInferenceEndpointRequest,
    secret_reference::{SecretProblem, is_reference},
};
use zuse_viewport::secret_reference::ReferenceCheck;

/// The selected provider's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum ProviderTab {
    #[default]
    Accounts,
    Models,
    Settings,
}

impl ProviderTab {
    const ALL: [ProviderTab; 3] = [
        ProviderTab::Accounts,
        ProviderTab::Models,
        ProviderTab::Settings,
    ];
    fn label(self) -> &'static str {
        match self {
            ProviderTab::Accounts => "Accounts",
            ProviderTab::Models => "Models",
            ProviderTab::Settings => "Settings",
        }
    }
}

/// Everything the browser keeps beside the page's own state.
pub(super) struct BrowserState {
    pub tab: ProviderTab,
    pub accounts: Option<AgentAccountsSnapshot>,
    pub accounts_task: Option<Task<()>>,
    pub models: std::collections::HashMap<HarnessId, Loadable<Vec<ProviderModel>>>,
    pub models_task: Option<Task<()>>,
    pub model_error: Option<String>,
    pub model_input: Entity<ComposerInput>,
    pub connection: Loadable<ClaudeConnection>,
    pub connection_task: Option<Task<()>>,
    pub connection_error: Option<String>,
    pub connection_busy: bool,
    pub proxy_editing: bool,
    pub proxy_url_input: Entity<ComposerInput>,
    pub proxy_key_input: Entity<ComposerInput>,
    pub proxy_key_check: Entity<ReferenceCheck>,
    /// The Zuse agent's built-in Kimi and GLM key connections.
    pub api_keys: Loadable<Vec<ModelApiKey>>,
    pub api_keys_task: Option<Task<()>>,
    pub api_key_editing: Option<String>,
    pub api_key_input: Entity<ComposerInput>,
    pub api_key_check: Entity<ReferenceCheck>,
    pub api_key_error: Option<String>,
    pub api_key_busy: bool,
    /// User-configured custom inference endpoints (Vercel Token Pass, OpenRouter, custom URLs).
    pub endpoints: Loadable<Vec<InferenceEndpoint>>,
    pub endpoints_task: Option<Task<()>>,
    pub endpoint_editing: bool,
    pub endpoint_edit_id: Option<String>,
    pub endpoint_preset: String,
    pub endpoint_protocol: InferenceProtocol,
    pub endpoint_cloud_sync: bool,
    pub endpoint_advanced: bool,
    pub endpoint_busy: bool,
    pub endpoint_error: Option<String>,
    pub endpoint_name_input: Entity<ComposerInput>,
    pub endpoint_url_input: Entity<ComposerInput>,
    pub endpoint_key_input: Entity<ComposerInput>,
    pub endpoint_key_check: Entity<ReferenceCheck>,
    pub endpoint_models_input: Entity<ComposerInput>,
    pub _subscriptions: Vec<gpui::Subscription>,
}

/// The check under `input`, which holds the values `read` finds in its text.
pub(super) fn reference_check(
    input: &Entity<ComposerInput>,
    read: impl Fn(&str) -> Vec<String> + 'static,
    cx: &mut Context<HarnessesPage>,
) -> Entity<ReferenceCheck> {
    let page = cx.weak_entity();
    let check = cx.new(|_| {
        crate::secret_checks::field_check(std::rc::Rc::new(move |reference, cx| {
            let Ok((state, target)) = page.read_with(cx, |page, _| {
                (page.state.clone(), page.target_device.clone())
            }) else {
                return Task::ready(Ok(Err(SecretProblem::Failed).into()));
            };
            crate::secret_checks::ask(&state, target, reference, cx)
        }))
    });
    let shown = check.clone();
    cx.observe(input, move |_, input, cx| {
        let values = read(input.read(cx).text());
        shown.update(cx, |check, cx| {
            check.set_values(values.iter().map(String::as_str), cx)
        });
        cx.notify();
    })
    .detach();
    check
}

impl BrowserState {
    pub fn new(cx: &mut Context<HarnessesPage>) -> Self {
        let model_input = cx.new(|cx| ComposerInput::new("Model ID, e.g. claude-opus-5-5", cx));
        let proxy_url_input = cx.new(|cx| ComposerInput::new("http://127.0.0.1:8317", cx));
        let proxy_key_input =
            cx.new(|cx| ComposerInput::new("Access key (optional)", cx).with_sensitive_text());
        let api_key_input = cx.new(|cx| {
            ComposerInput::new("Paste your API key or a 1Password reference", cx)
                .with_sensitive_text()
        });
        let endpoint_name_input = cx.new(|cx| ComposerInput::new("Vercel Token Pass", cx));
        let endpoint_url_input =
            cx.new(|cx| ComposerInput::new("https://ai-gateway.vercel.sh/v1", cx));
        let endpoint_key_input = cx.new(|cx| {
            ComposerInput::new("Paste an API key or a 1Password reference", cx)
                .with_sensitive_text()
        });
        let endpoint_models_input = cx
            .new(|cx| ComposerInput::new("Optional: model-1, model-2 (auto-fetched if empty)", cx));
        let whole = |text: &str| vec![text.to_owned()];
        let proxy_key_check = reference_check(&proxy_key_input, whole, cx);
        let api_key_check = reference_check(&api_key_input, whole, cx);
        let endpoint_key_check = reference_check(&endpoint_key_input, whole, cx);
        let subscriptions = vec![
            cx.subscribe(&api_key_input, |page: &mut HarnessesPage, _, event, cx| {
                if matches!(event, ComposerInputEvent::Submitted) {
                    page.save_api_key(cx);
                }
            }),
            cx.subscribe(
                &endpoint_key_input,
                |page: &mut HarnessesPage, _, event, cx| {
                    if matches!(event, ComposerInputEvent::Submitted) {
                        page.save_endpoint(cx);
                    }
                },
            ),
            cx.subscribe(
                &endpoint_url_input,
                |page: &mut HarnessesPage, _, event, cx| {
                    if matches!(event, ComposerInputEvent::Submitted) {
                        page.save_endpoint(cx);
                    }
                },
            ),
            cx.subscribe(&model_input, |page: &mut HarnessesPage, _, event, cx| {
                if matches!(event, ComposerInputEvent::Submitted) {
                    page.add_model(cx);
                }
            }),
            cx.subscribe(
                &proxy_url_input,
                |page: &mut HarnessesPage, _, event, cx| {
                    if matches!(event, ComposerInputEvent::Submitted) {
                        page.save_proxy(cx);
                    }
                },
            ),
            cx.subscribe(
                &proxy_key_input,
                |page: &mut HarnessesPage, _, event, cx| {
                    if matches!(event, ComposerInputEvent::Submitted) {
                        page.save_proxy(cx);
                    }
                },
            ),
        ];
        Self {
            tab: ProviderTab::default(),
            accounts: None,
            accounts_task: None,
            models: Default::default(),
            models_task: None,
            model_error: None,
            model_input,
            connection: Loadable::Idle,
            connection_task: None,
            connection_error: None,
            connection_busy: false,
            proxy_editing: false,
            proxy_url_input,
            proxy_key_input,
            proxy_key_check,
            api_keys: Loadable::Idle,
            api_keys_task: None,
            api_key_editing: None,
            api_key_input,
            api_key_check,
            api_key_error: None,
            api_key_busy: false,
            endpoints: Loadable::Idle,
            endpoints_task: None,
            endpoint_editing: false,
            endpoint_edit_id: None,
            endpoint_preset: "vercel-token-pass".into(),
            endpoint_protocol: InferenceProtocol::ChatCompletions,
            endpoint_cloud_sync: true,
            endpoint_advanced: false,
            endpoint_busy: false,
            endpoint_error: None,
            endpoint_name_input,
            endpoint_url_input,
            endpoint_key_input,
            endpoint_key_check,
            endpoint_models_input,
            _subscriptions: subscriptions,
        }
    }
}

const LIST_WIDTH: f32 = 248.0;

impl HarnessesPage {
    /// One engine call whose reply lands back on the page.
    pub(super) fn browser_call(
        &self,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Context<Self>) + 'static,
    ) -> Option<Task<()>> {
        let state = self.state.read(cx);
        let engine = state.engine().cloned()?;
        let refusal =
            crate::secret_checks::refusal(state, self.target_device.as_deref(), &params, cx);
        let params = self.with_target(params);
        Some(cx.spawn(async move |this, cx| {
            let result = match refusal {
                Some(refusal) => Err(refusal),
                None => engine
                    .client()
                    .call(method, params)
                    .await
                    .map_err(|e| e.to_string()),
            };
            this.update(cx, |page, cx| {
                done(page, result, cx);
                cx.notify();
            })
            .ok();
        }))
    }

    pub(super) fn load_browser_accounts(&mut self, cx: &mut Context<Self>) {
        self.browser.accounts_task = self.browser_call(
            methods::LIST_AGENT_ACCOUNTS,
            serde_json::json!({ "forceUsage": false }),
            cx,
            |page, result, cx| {
                if let Ok(snapshot) =
                    result.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
                {
                    page.show_accounts(snapshot, cx);
                }
            },
        );
        self.load_account_labels(cx);
    }

    /// Pick the provider shown on the right (never collapses). CLIProxyAPI
    /// lives in Claude Code's accounts, so asking for it opens those.
    pub(crate) fn select_provider(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        let harness = if harness == HarnessId::ClaudeProxy {
            self.browser.tab = ProviderTab::Accounts;
            HarnessId::ClaudeCode
        } else {
            harness
        };
        self.acp.open = false;
        if self.expanded_harness != Some(harness) {
            self.expanded_harness = Some(harness);
            self.logins.confirm_remove = None;
            self.browser.model_error = None;
            self.browser.connection_error = None;
            self.browser.proxy_editing = false;
        }
        self.ensure_tab_data(cx);
        cx.notify();
    }

    fn select_tab(&mut self, tab: ProviderTab, cx: &mut Context<Self>) {
        self.browser.tab = tab;
        self.ensure_tab_data(cx);
        cx.notify();
    }

    pub(super) fn ensure_tab_data(&mut self, cx: &mut Context<Self>) {
        let Some(harness) = self.expanded_harness else {
            return;
        };
        if harness == HarnessId::ClaudeCode && self.browser.tab == ProviderTab::Accounts {
            self.load_connection(cx);
        }
        if self.browser.tab == ProviderTab::Accounts
            && accounts::signs_in(harness)
            && !self.usage_probed
        {
            self.usage_probed = true;
            self.refresh_usage(false, cx);
        }
        match self.browser.tab {
            ProviderTab::Models if !self.browser.models.contains_key(&harness) => {
                self.load_models(harness, false, cx)
            }
            ProviderTab::Accounts if harness == HarnessId::Zuse => {
                if matches!(self.browser.api_keys, Loadable::Idle) {
                    self.load_api_keys(cx);
                }
                if matches!(self.browser.endpoints, Loadable::Idle) {
                    self.load_endpoints(cx);
                }
            }
            _ => {}
        }
    }

    /// The first provider worth showing when nothing is picked yet.
    pub(super) fn default_selection(&mut self, cx: &mut Context<Self>) {
        let Loadable::Ready(list) = &self.harnesses else {
            return;
        };
        if self.expanded_harness.is_some() {
            return;
        }
        let first = visible_harnesses(list)
            .into_iter()
            .filter(|d| !matches!(d.id, HarnessId::CustomAcp(_)))
            .find(|d| d.installed && descriptor_enabled(d))
            .map(|d| d.id);
        if let Some(harness) = first {
            self.select_provider(harness, cx);
        }
    }

    // ── models ──────────────────────────────────────────────────────────────

    fn load_models(&mut self, harness: HarnessId, force: bool, cx: &mut Context<Self>) {
        self.browser.models.insert(harness, Loadable::Loading);
        self.browser.models_task = self.browser_call(
            methods::LIST_PROVIDER_MODELS,
            serde_json::json!({ "harness": harness, "force": force }),
            cx,
            move |page, result, _| page.apply_models(harness, result),
        );
    }

    fn apply_models(&mut self, harness: HarnessId, result: Result<serde_json::Value, String>) {
        let parsed = result.and_then(|v| {
            serde_json::from_value::<Vec<ProviderModel>>(v).map_err(|e| e.to_string())
        });
        match parsed {
            Ok(models) => {
                self.browser.models.insert(harness, Loadable::Ready(models));
                self.browser.model_error = None;
            }
            Err(error) => {
                if !matches!(self.browser.models.get(&harness), Some(Loadable::Ready(_))) {
                    self.browser
                        .models
                        .insert(harness, Loadable::Error(error.clone()));
                }
                self.browser.model_error = Some(error);
            }
        }
    }

    fn save_models(
        &mut self,
        harness: HarnessId,
        prefs: ProviderModelPrefs,
        cx: &mut Context<Self>,
    ) {
        self.browser.models_task = self.browser_call(
            methods::SET_PROVIDER_MODELS,
            serde_json::json!({ "harness": harness, "prefs": prefs }),
            cx,
            move |page, result, cx| {
                let ok = result.is_ok();
                page.apply_models(harness, result);
                if ok {
                    page.browser
                        .model_input
                        .update(cx, |input, cx| input.set_text("", cx));
                }
            },
        );
    }

    fn current_prefs(&self, harness: HarnessId) -> Option<ProviderModelPrefs> {
        let Some(Loadable::Ready(models)) = self.browser.models.get(&harness) else {
            return None;
        };
        Some(ProviderModelPrefs {
            hidden: models
                .iter()
                .filter(|m| m.hidden)
                .map(|m| m.id.clone())
                .collect(),
            custom: models
                .iter()
                .filter(|m| m.custom)
                .map(|m| CustomModel {
                    id: m.id.clone(),
                    label: (m.label != m.id).then(|| m.label.clone()),
                })
                .collect(),
        })
    }

    fn toggle_model(&mut self, harness: HarnessId, id: String, cx: &mut Context<Self>) {
        let Some(mut prefs) = self.current_prefs(harness) else {
            return;
        };
        if let Some(at) = prefs.hidden.iter().position(|h| h == &id) {
            prefs.hidden.remove(at);
        } else {
            prefs.hidden.push(id);
        }
        self.save_models(harness, prefs, cx);
    }

    fn remove_model(&mut self, harness: HarnessId, id: String, cx: &mut Context<Self>) {
        let Some(mut prefs) = self.current_prefs(harness) else {
            return;
        };
        prefs.custom.retain(|m| m.id != id);
        prefs.hidden.retain(|h| h != &id);
        self.save_models(harness, prefs, cx);
    }

    fn add_model(&mut self, cx: &mut Context<Self>) {
        let Some(harness) = self.expanded_harness else {
            return;
        };
        let id = self.browser.model_input.read(cx).text().trim().to_owned();
        if id.is_empty() {
            return;
        }
        let Some(mut prefs) = self.current_prefs(harness) else {
            return;
        };
        let known = matches!(self.browser.models.get(&harness), Some(Loadable::Ready(models)) if models.iter().any(|m| m.id == id));
        if known {
            // Already listed: make sure it's shown instead of adding a duplicate.
            prefs.hidden.retain(|h| h != &id);
        } else {
            prefs.custom.push(CustomModel { id, label: None });
        }
        self.save_models(harness, prefs, cx);
    }

    // ── Claude connection ───────────────────────────────────────────────────

    fn load_connection(&mut self, cx: &mut Context<Self>) {
        if matches!(self.browser.connection, Loadable::Idle) {
            self.browser.connection = Loadable::Loading;
        }
        self.browser.connection_task = self.browser_call(
            methods::GET_CLAUDE_CONNECTION,
            serde_json::json!({}),
            cx,
            |page, result, _| page.apply_connection(result, false),
        );
    }

    fn apply_connection(&mut self, result: Result<serde_json::Value, String>, from_edit: bool) {
        self.browser.connection_busy = false;
        match result
            .and_then(|v| serde_json::from_value::<ClaudeConnection>(v).map_err(|e| e.to_string()))
        {
            Ok(connection) => {
                self.browser.connection = Loadable::Ready(connection);
                self.browser.connection_error = None;
                if from_edit {
                    self.browser.proxy_editing = false;
                }
            }
            Err(error) => {
                if matches!(self.browser.connection, Loadable::Loading) {
                    self.browser.connection = Loadable::Error(error.clone());
                }
                self.browser.connection_error = Some(error);
            }
        }
    }

    fn set_connection(
        &mut self,
        params: serde_json::Value,
        from_edit: bool,
        cx: &mut Context<Self>,
    ) {
        self.browser.connection_busy = true;
        self.browser.connection_error = None;
        self.browser.connection_task = self.browser_call(
            methods::SET_CLAUDE_CONNECTION,
            params,
            cx,
            move |page, result, cx| {
                let saved = result.is_ok();
                page.apply_connection(result, from_edit);
                if saved {
                    page.clear_proxy_inputs(cx);
                    page.refresh_catalog(cx);
                }
            },
        );
        cx.notify();
    }

    fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        self.load_task = self.browser_call(
            methods::LIST_HARNESSES,
            serde_json::json!({}),
            cx,
            |page, result, cx| {
                if let Ok(list) = result.and_then(|v| {
                    serde_json::from_value::<Vec<HarnessDescriptor>>(v).map_err(|e| e.to_string())
                }) {
                    page.harnesses = Loadable::Ready(list);
                    page.default_selection(cx);
                }
                crate::pickers::bump_harness_catalog(cx);
            },
        );
    }

    fn clear_proxy_inputs(&mut self, cx: &mut Context<Self>) {
        for input in [&self.browser.proxy_url_input, &self.browser.proxy_key_input] {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
    }

    /// CLIProxyAPI's entry in the agent list, once its address is set up.
    fn proxy_descriptor(&self) -> Option<&HarnessDescriptor> {
        match &self.harnesses {
            Loadable::Ready(list) => list.iter().find(|d| d.id == HarnessId::ClaudeProxy),
            _ => None,
        }
    }

    fn save_proxy(&mut self, cx: &mut Context<Self>) {
        let url = self
            .browser
            .proxy_url_input
            .read(cx)
            .text()
            .trim()
            .to_owned();
        let key = self
            .browser
            .proxy_key_input
            .read(cx)
            .text()
            .trim()
            .to_owned();
        let url = if url.is_empty() {
            "http://127.0.0.1:8317".to_owned()
        } else {
            url
        };
        let mut params = serde_json::json!({ "baseUrl": url });
        if !key.is_empty() {
            params["apiKey"] = serde_json::json!(key);
        }
        self.set_connection(params, true, cx);
    }

    fn load_api_keys(&mut self, cx: &mut Context<Self>) {
        self.browser.api_keys = Loadable::Loading;
        self.browser.api_keys_task = self.browser_call(
            methods::GET_MODEL_API_KEYS,
            serde_json::json!({}),
            cx,
            |page, result, _| page.apply_api_keys(result),
        );
    }

    fn apply_api_keys(&mut self, result: Result<serde_json::Value, String>) {
        match result.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())) {
            Ok(rows) => {
                self.browser.api_keys = Loadable::Ready(rows);
                self.browser.api_key_error = None;
            }
            Err(error) => {
                if !matches!(self.browser.api_keys, Loadable::Ready(_)) {
                    self.browser.api_keys = Loadable::Error(error.clone());
                }
                self.browser.api_key_error = Some(error);
            }
        }
    }

    fn edit_api_key(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        // A pending save owns the editor until it lands.
        if self.browser.api_key_busy {
            return;
        }
        // A reference isn't a secret, so it can be corrected in place.
        let saved = match (&self.browser.api_keys, &id) {
            (Loadable::Ready(rows), Some(id)) => rows
                .iter()
                .find(|row| &row.id == id)
                .and_then(|row| row.secret_reference.clone()),
            _ => None,
        };
        self.browser.api_key_editing = id;
        self.browser.api_key_error = None;
        self.browser.api_key_input.update(cx, |input, cx| {
            input.set_text(saved.unwrap_or_default(), cx)
        });
        cx.notify();
    }

    fn save_api_key(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.browser.api_key_editing.clone() else {
            return;
        };
        let key = self.browser.api_key_input.read(cx).text().trim().to_owned();
        if key.is_empty() {
            self.browser.api_key_error = Some("Paste an API key first.".into());
            cx.notify();
            return;
        }
        self.write_api_key(id, key, cx);
    }

    fn write_api_key(&mut self, id: String, key: String, cx: &mut Context<Self>) {
        if self.browser.api_key_busy {
            return;
        }
        self.browser.api_key_busy = true;
        self.browser.api_keys_task = self.browser_call(
            methods::SET_MODEL_API_KEY,
            serde_json::json!({ "id": id, "apiKey": key }),
            cx,
            |page, result, cx| {
                page.browser.api_key_busy = false;
                let saved = result.is_ok();
                page.apply_api_keys(result);
                if saved {
                    page.browser.api_key_editing = None;
                    page.browser
                        .api_key_input
                        .update(cx, |input, cx| input.set_text("", cx));
                    // New models appear in the composer without a restart.
                    crate::pickers::bump_harness_catalog(cx);
                }
            },
        );
        cx.notify();
    }

    fn load_endpoints(&mut self, cx: &mut Context<Self>) {
        self.browser.endpoints = Loadable::Loading;
        self.browser.endpoints_task = self.browser_call(
            methods::LIST_INFERENCE_ENDPOINTS,
            serde_json::json!({}),
            cx,
            |page, result, _| page.apply_endpoints(result),
        );
    }

    fn apply_endpoints(&mut self, result: Result<serde_json::Value, String>) {
        match result.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())) {
            Ok(rows) => {
                self.browser.endpoints = Loadable::Ready(rows);
                self.browser.endpoint_error = None;
            }
            Err(error) => {
                if !matches!(self.browser.endpoints, Loadable::Ready(_)) {
                    self.browser.endpoints = Loadable::Error(error.clone());
                }
                self.browser.endpoint_error = Some(error);
            }
        }
    }

    fn apply_endpoint_preset(&mut self, preset: &str, cx: &mut Context<Self>) {
        self.browser.endpoint_preset = preset.to_owned();
        self.browser.endpoint_error = None;
        let (name, url, protocol, cloud_sync) = match preset {
            "vercel-token-pass" => (
                "Vercel Token Pass",
                "https://ai-gateway.vercel.sh/v1",
                InferenceProtocol::ChatCompletions,
                true,
            ),
            "openrouter" => (
                "OpenRouter",
                "https://openrouter.ai/api/v1",
                InferenceProtocol::ChatCompletions,
                true,
            ),
            "local" => (
                "Local Ollama",
                "http://127.0.0.1:11434/v1",
                InferenceProtocol::ChatCompletions,
                false,
            ),
            _ => ("", "", InferenceProtocol::ChatCompletions, true),
        };
        self.browser.endpoint_protocol = protocol;
        self.browser.endpoint_cloud_sync = cloud_sync;
        self.browser
            .endpoint_name_input
            .update(cx, |input, cx| input.set_text(name, cx));
        self.browser
            .endpoint_url_input
            .update(cx, |input, cx| input.set_text(url, cx));
        cx.notify();
    }

    fn start_add_endpoint(&mut self, cx: &mut Context<Self>) {
        if self.browser.endpoint_busy {
            return;
        }
        self.browser.endpoint_editing = true;
        self.browser.endpoint_edit_id = None;
        self.browser.endpoint_advanced = false;
        self.browser
            .endpoint_key_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.browser
            .endpoint_models_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.apply_endpoint_preset("vercel-token-pass", cx);
    }

    fn start_edit_endpoint(&mut self, ep: &InferenceEndpoint, cx: &mut Context<Self>) {
        if self.browser.endpoint_busy {
            return;
        }
        self.browser.endpoint_editing = true;
        self.browser.endpoint_edit_id = Some(ep.id.clone());
        self.browser.endpoint_preset = ep.preset.clone().unwrap_or_else(|| "custom".to_owned());
        self.browser.endpoint_protocol = ep.protocol;
        self.browser.endpoint_cloud_sync = ep.cloud_sync;
        self.browser.endpoint_advanced = true;
        self.browser.endpoint_error = None;
        let name = ep.label.clone();
        let url = ep.endpoint.clone();
        let models = ep
            .models
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        self.browser
            .endpoint_name_input
            .update(cx, |input, cx| input.set_text(name, cx));
        self.browser
            .endpoint_url_input
            .update(cx, |input, cx| input.set_text(url, cx));
        let reference = ep.secret_reference.clone().unwrap_or_default();
        self.browser
            .endpoint_key_input
            .update(cx, |input, cx| input.set_text(reference, cx));
        self.browser
            .endpoint_models_input
            .update(cx, |input, cx| input.set_text(models, cx));
        cx.notify();
    }

    fn cancel_endpoint_edit(&mut self, cx: &mut Context<Self>) {
        if self.browser.endpoint_busy {
            return;
        }
        self.browser.endpoint_editing = false;
        self.browser.endpoint_edit_id = None;
        self.browser.endpoint_error = None;
        cx.notify();
    }

    fn save_endpoint(&mut self, cx: &mut Context<Self>) {
        if self.browser.endpoint_busy {
            return;
        }
        let label = self
            .browser
            .endpoint_name_input
            .read(cx)
            .text()
            .trim()
            .to_owned();
        let endpoint = self
            .browser
            .endpoint_url_input
            .read(cx)
            .text()
            .trim()
            .to_owned();
        let key_text = self
            .browser
            .endpoint_key_input
            .read(cx)
            .text()
            .trim()
            .to_owned();
        let models_text = self
            .browser
            .endpoint_models_input
            .read(cx)
            .text()
            .trim()
            .to_owned();
        let is_local = self.browser.endpoint_preset == "local"
            || endpoint.starts_with("http://127.0.0.1")
            || endpoint.starts_with("http://localhost");

        if label.is_empty() {
            self.browser.endpoint_error = Some("Enter a display name for this endpoint.".into());
            cx.notify();
            return;
        }
        if endpoint.is_empty() {
            self.browser.endpoint_error = Some("Enter an inference endpoint URL.".into());
            cx.notify();
            return;
        }
        if self.browser.endpoint_edit_id.is_none() && key_text.is_empty() && !is_local {
            self.browser.endpoint_error = Some("Paste an API key first.".into());
            cx.notify();
            return;
        }

        let models: Vec<InferenceEndpointModel> = models_text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|id| InferenceEndpointModel {
                id: id.to_owned(),
                label: id.rsplit('/').next().unwrap_or(id).to_owned(),
                context_window_tokens: 128_000,
            })
            .collect();

        let api_key = if key_text.is_empty() {
            None
        } else {
            Some(key_text)
        };

        let req = SaveInferenceEndpointRequest {
            id: self.browser.endpoint_edit_id.clone(),
            label,
            endpoint,
            protocol: self.browser.endpoint_protocol,
            api_key,
            cloud_sync: self.browser.endpoint_cloud_sync && !is_local,
            preset: Some(self.browser.endpoint_preset.clone()),
            models,
        };
        let Ok(params) = serde_json::to_value(req) else {
            return;
        };

        self.browser.endpoint_busy = true;
        self.browser.endpoint_error = None;
        self.browser.endpoints_task = self.browser_call(
            methods::SAVE_INFERENCE_ENDPOINT,
            params,
            cx,
            |page, result, cx| {
                page.browser.endpoint_busy = false;
                let ok = result.is_ok();
                page.apply_endpoints(result);
                if ok {
                    page.browser.endpoint_editing = false;
                    page.browser.endpoint_edit_id = None;
                    page.browser
                        .endpoint_key_input
                        .update(cx, |input, cx| input.set_text("", cx));
                    crate::pickers::bump_harness_catalog(cx);
                }
            },
        );
        cx.notify();
    }

    fn delete_endpoint(&mut self, id: String, cx: &mut Context<Self>) {
        if self.browser.endpoint_busy {
            return;
        }
        self.browser.endpoint_busy = true;
        self.browser.endpoints_task = self.browser_call(
            methods::DELETE_INFERENCE_ENDPOINT,
            serde_json::json!({ "id": id }),
            cx,
            |page, result, cx| {
                page.browser.endpoint_busy = false;
                let ok = result.is_ok();
                page.apply_endpoints(result);
                if ok {
                    crate::pickers::bump_harness_catalog(cx);
                }
            },
        );
        cx.notify();
    }

    // ── rendering ───────────────────────────────────────────────────────────

    pub(super) fn render_browser(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Loadable::Ready(list) = &self.harnesses else {
            return div().into_any_element();
        };
        // CLIProxyAPI has no entry of its own: it lives in Claude Code's.
        let descriptors: Vec<HarnessDescriptor> = visible_harnesses(list)
            .into_iter()
            .filter(|d| d.id != HarnessId::ClaudeProxy)
            .collect();
        let (acp, builtin): (Vec<_>, Vec<_>) = descriptors
            .iter()
            .partition(|d| matches!(d.id, HarnessId::CustomAcp(_)));
        let (ready, rest): (Vec<_>, Vec<_>) = builtin
            .into_iter()
            .partition(|d| d.installed && descriptor_enabled(d));
        let (off, missing): (Vec<_>, Vec<_>) = rest.into_iter().partition(|d| d.installed);
        let divider = widgets::row_divider(theme);
        let mut column = div().flex().flex_col().py(px(8.)).gap(px(2.));
        for (label, group) in [
            ("Ready", ready),
            ("ACP agents", acp),
            ("Turned off", off),
            ("Not installed", missing),
        ] {
            if group.is_empty() {
                continue;
            }
            column = column.child(
                div()
                    .px(px(16.))
                    .pt(px(10.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .text_color(theme.text_muted.opacity(0.8))
                    .child(label),
            );
            for descriptor in group {
                column = column.child(self.list_item(descriptor, theme, cx));
            }
        }
        let adding = self.acp.open;
        let custom_allowed = self.custom_agents_allowed(cx);
        let active_bg = if theme.variant_id.as_ref() == "zuse-dark" {
            zuse_viewport::settings_style::SIDEBAR_ACTIVE
        } else {
            theme.bg_selected
        };
        column = column.child(
            div()
                .id("provider-add-acp")
                .mx(px(8.))
                .mt(px(8.))
                .px(px(8.))
                .h(px(40.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .border_1()
                .border_dashed()
                .border_color(theme.border)
                .when(adding, |el| el.bg(active_bg))
                .when(!adding, |el| el.hover(|s| s.bg(active_bg.opacity(0.5))))
                .when(custom_allowed, |el| {
                    el.on_click(cx.listener(|page, _, _, cx| page.open_acp(cx)))
                })
                .child(
                    div()
                        .flex_none()
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            crate::icons::icon(crate::icons::PLUS)
                                .size(px(14.))
                                .text_color(theme.text),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(theme.text)
                        .child("Add ACP agent"),
                )
                .when(!custom_allowed, |el| el.opacity(0.5).cursor_default()),
        );
        if !custom_allowed {
            column = column.child(managed::lock(theme, cx).px(px(16.)).pt(px(4.)));
        }
        let selected = self
            .expanded_harness
            .and_then(|id| descriptors.iter().find(|d| d.id == id).cloned());
        let detail = match selected {
            _ if adding => self.render_acp_flow(theme, cx),
            Some(descriptor) => self.detail(&descriptor, theme, cx),
            None => div()
                .p(px(32.))
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child("Pick a provider to see its accounts, models and settings.")
                .into_any_element(),
        };
        widgets::section_card(theme)
            .mt_0()
            .flex_row()
            .items_stretch()
            .min_h(px(560.))
            .child(
                div()
                    .w(px(LIST_WIDTH))
                    .flex_none()
                    .border_r_1()
                    .border_color(divider)
                    .bg(theme.settings_frame_bg().opacity(0.25))
                    .child(column),
            )
            .child(div().flex_1().min_w_0().child(detail))
            .into_any_element()
    }

    fn active_account(&self, harness: HarnessId) -> Option<&zuse_protocol::AgentAccount> {
        self.browser
            .accounts
            .as_ref()?
            .accounts
            .iter()
            .find(|a| a.harness == harness && a.active)
    }

    fn account_count(&self, harness: HarnessId) -> usize {
        self.browser.accounts.as_ref().map_or(0, |s| {
            s.accounts.iter().filter(|a| a.harness == harness).count()
        })
    }

    fn list_item(
        &self,
        d: &HarnessDescriptor,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let harness = d.id;
        let selected = !self.acp.open && self.expanded_harness == Some(harness);
        let enabled = d.installed && descriptor_enabled(d);
        let (icon_path, tint) = crate::pickers::harness_brand_icon(harness);
        let custom = matches!(harness, HarnessId::CustomAcp(_));
        let subtitle: SharedString = if custom && enabled {
            match self.acp.checks.get(&harness) {
                Some(Err(_)) => "Not answering".into(),
                _ => "ACP agent".into(),
            }
        } else if !self.agent_allowed(harness, cx) {
            crate::localization::message(cx, zuse_i18n::messages::policy::managed).into()
        } else if !d.installed {
            "Not installed".into()
        } else if self.mixed(&harness, enabled) {
            // "All computers": on for some of them, off for others.
            "Mixed".into()
        } else if !enabled {
            "Off".into()
        } else if let Some(account) = self.active_account(harness) {
            let who = account
                .email
                .as_deref()
                .map(zuse_protocol::presentation::masked_email)
                .unwrap_or_else(|| "Signed in".into());
            match self.account_count(harness) {
                n if n > 1 => format!("{who} · {n} accounts").into(),
                _ => who.into(),
            }
        } else if d.signed_in == Some(false) {
            "Sign in to use it".into()
        } else {
            "Ready".into()
        };
        // Only agents that can't run without a login warn; the engine says
        // which (an API key counts as signed in).
        let dot = if !enabled {
            None
        } else if d.signed_in == Some(false) {
            Some(theme.warning)
        } else {
            Some(theme.success)
        };
        let active_bg = if theme.variant_id.as_ref() == "zuse-dark" {
            zuse_viewport::settings_style::SIDEBAR_ACTIVE
        } else {
            theme.bg_selected
        };
        div()
            .id(SharedString::from(format!("provider-item-{harness:?}")))
            .debug_selector(move || format!("provider-item-{harness:?}"))
            .mx(px(8.))
            .px(px(8.))
            .h(px(44.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .role(gpui::Role::Tab)
            .aria_selected(selected)
            .tab_index(0)
            .when(selected, |el| el.bg(active_bg))
            .when(!selected, |el| el.hover(|s| s.bg(active_bg.opacity(0.5))))
            .on_click(cx.listener(move |page, _, _, cx| page.select_provider(harness, cx)))
            .child(
                div()
                    .flex_none()
                    .size(px(28.))
                    .rounded(px(7.))
                    .bg(theme.settings_frame_bg().opacity(0.8))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!enabled, |el| el.opacity(0.55))
                    .child(crate::icons::brand_icon(
                        icon_path,
                        16.,
                        tint.unwrap_or(theme.text_muted),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if enabled {
                                theme.text_strong
                            } else {
                                theme.text_muted
                            })
                            .child(d.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme.text_muted)
                            .child(SensitiveText::new(subtitle)),
                    ),
            )
            .when_some(dot, |el, color| {
                el.child(div().flex_none().size(px(6.)).rounded_full().bg(color))
            })
            .into_any_element()
    }

    fn detail(&self, d: &HarnessDescriptor, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let harness = d.id;
        let enabled = match self.pending_toggle {
            Some((pending, on)) if pending == harness => on,
            _ => descriptor_enabled(d),
        };
        let (icon_path, tint) = crate::pickers::harness_brand_icon(harness);
        let update = match &self.updates {
            Loadable::Ready(statuses) => statuses.iter().find(|s| s.harness == harness),
            _ => None,
        };
        let version = update
            .filter(|_| d.installed)
            .and_then(|s| s.installed_version.clone())
            .map(|v| SharedString::from(format!("v{v}")));
        let (tone, status) = provider_status(harness, d.installed, enabled, d.can_install, update);
        let can_update = update.is_some_and(|s| {
            s.can_apply
                && matches!(
                    s.phase,
                    HarnessUpdatePhase::Available | HarnessUpdatePhase::ManualActionRequired
                )
        });
        let latest = update.and_then(|s| s.latest_version.clone());
        let updating = update.is_some_and(|s| {
            matches!(
                s.phase,
                HarnessUpdatePhase::WaitingForIdle
                    | HarnessUpdatePhase::Preparing
                    | HarnessUpdatePhase::Downloading
            )
        });
        let installing = self.installing == Some(harness);
        let custom_missing = matches!(harness, HarnessId::CustomAcp(_)) && !d.installed;
        let status = if installing {
            install_label(&d.name)
        } else if custom_missing {
            "Its command isn't found on this computer".into()
        } else if d.installed && enabled && d.signed_in == Some(false) {
            "Not signed in".into()
        } else {
            status
        };
        let enabled_count = match &self.harnesses {
            Loadable::Ready(list) if harness != HarnessId::ClaudeProxy => list
                .iter()
                .filter(|d| d.id != HarnessId::ClaudeProxy && descriptor_enabled(d))
                .count(),
            _ => 0,
        };
        let locked = !self.agent_allowed(harness, cx);
        let interactive =
            !(enabled && enabled_count == 1 && d.installed) && (enabled || d.installed) && !locked;

        let header = div()
            .px(px(24.))
            .pt(px(20.))
            .pb(px(16.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex_none()
                    .size(px(44.))
                    .rounded(px(11.))
                    .bg(theme.settings_frame_bg().opacity(0.9))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::icons::brand_icon(
                        icon_path,
                        24.,
                        tint.unwrap_or(theme.text),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_strong)
                                    .child(d.name.clone()),
                            )
                            .when_some(version, |el, v| {
                                el.child(
                                    div()
                                        .font_family(theme.font_mono.clone())
                                        .text_size(px(11.))
                                        .text_color(theme.text_muted)
                                        .child(v),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(theme.text_muted)
                            .child(div().size(px(6.)).rounded_full().bg(
                                if custom_missing
                                    || (d.installed && enabled && d.signed_in == Some(false))
                                {
                                    theme.warning
                                } else {
                                    tone.color(theme)
                                },
                            ))
                            .child(SharedString::from(status)),
                    ),
            )
            .when(can_update, |el| {
                el.child(
                    widgets::text_action(
                        theme,
                        widgets::ActionTone::Outlined,
                        latest.map_or_else(|| "Update".to_owned(), |v| format!("Update to v{v}")),
                    )
                    .id("provider-detail-update")
                    .on_click(
                        cx.listener(move |page, _, _, cx| page.apply_harness_update(harness, cx)),
                    ),
                )
            })
            .when(updating, |el| {
                el.child(
                    widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel update")
                        .id("provider-detail-cancel-update")
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.cancel_harness_update(harness, cx)
                        })),
                )
            })
            .when(locked, |el| el.child(managed::lock(theme, cx)))
            .when(
                offers_install(harness, d.installed, d.can_install) && !locked || installing,
                |el| {
                    el.child(
                        widgets::text_action(
                            theme,
                            widgets::ActionTone::Filled,
                            if installing {
                                "Cancel install"
                            } else {
                                "Install"
                            },
                        )
                        .id("provider-detail-install")
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if installing {
                                page.cancel_install(cx)
                            } else {
                                page.install(harness, cx)
                            }
                        })),
                    )
                },
            )
            .when(d.installed, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().text_size(px(11.)).text_color(theme.text_muted).child(
                            if self.mixed(&harness, enabled) {
                                "Mixed"
                            } else if enabled {
                                "On"
                            } else {
                                "Off"
                            },
                        ))
                        .child(
                            widgets::toggle_switch_mixed(
                                theme,
                                enabled,
                                self.mixed(&harness, enabled),
                                format!("provider-detail-{harness:?}"),
                            )
                            .id("provider-detail-toggle")
                            .debug_selector(|| "provider-detail-toggle".into())
                            .role(gpui::Role::Switch)
                            .aria_label(d.name.clone())
                            .when(!interactive, |el| el.opacity(0.5))
                            .when(interactive, |el| {
                                el.cursor_pointer()
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.toggle(harness, !enabled, cx)
                                    }))
                            }),
                        ),
                )
            });

        let custom = matches!(harness, HarnessId::CustomAcp(_));
        if !d.installed && !custom {
            let command = zuse_providers::install::manual_command(harness);
            let body = div()
                .px(px(24.))
                .pb(px(24.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().text_size(px(12.)).text_color(theme.text_muted).child(
                    if d.can_install {
                        "Zuse can install it for you, or run this yourself and refresh."
                    } else {
                        "Run this on this computer, then refresh."
                    },
                ))
                .when_some(command, |el, command| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(8.))
                            .bg(theme.settings_frame_bg().opacity(0.6))
                            .px(px(12.))
                            .py(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(theme.font_mono.clone())
                                    .text_size(px(11.5))
                                    .child(command),
                            )
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Copy")
                                    .id("provider-copy-install")
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            command.to_owned(),
                                        ))
                                    }),
                            ),
                    )
                });
            return div()
                .flex()
                .flex_col()
                .child(header)
                .child(body)
                .into_any_element();
        }

        let tabs = div()
            .px(px(20.))
            .flex()
            .items_end()
            .gap(px(4.))
            .border_b_1()
            .border_color(widgets::row_divider(theme))
            .children(ProviderTab::ALL.into_iter().map(|tab| {
                let selected = self.browser.tab == tab;
                let label = match (tab, harness) {
                    (ProviderTab::Accounts, HarnessId::CustomAcp(_)) => "Setup",
                    _ => tab.label(),
                };
                div()
                    .id(SharedString::from(format!("provider-tab-{}", tab.label())))
                    .px(px(10.))
                    .pt(px(6.))
                    .pb(px(9.))
                    .cursor_pointer()
                    .role(gpui::Role::Tab)
                    .aria_selected(selected)
                    .tab_index(0)
                    .text_size(px(12.5))
                    .font_weight(if selected {
                        gpui::FontWeight::MEDIUM
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .text_color(if selected {
                        theme.text_strong
                    } else {
                        theme.text_muted
                    })
                    .border_b_2()
                    .border_color(if selected {
                        theme.text_strong
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| s.text_color(theme.text))
                    .on_click(cx.listener(move |page, _, _, cx| page.select_tab(tab, cx)))
                    .child(label)
            }));

        let body: AnyElement = if custom && !d.installed {
            // Its command isn't found: the Setup tab says why and offers Edit.
            self.acp_agent_tab(harness, theme, cx)
        } else if !enabled {
            let why = if locked {
                managed::summary(self.state.read(cx).managed_policy(), cx).unwrap_or_default()
            } else {
                format!("{} is turned off. Turn it on to use it in chats.", d.name)
            };
            div()
                .p(px(24.))
                .flex()
                .flex_col()
                .gap(px(18.))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .child(why),
                )
                .when(harness == HarnessId::ClaudeCode, |el| {
                    el.child(self.connection_block(theme, cx))
                })
                .into_any_element()
        } else {
            match self.browser.tab {
                ProviderTab::Accounts if matches!(harness, HarnessId::CustomAcp(_)) => {
                    self.acp_agent_tab(harness, theme, cx)
                }
                ProviderTab::Accounts => self.accounts_tab(harness, theme, cx),
                ProviderTab::Models => self.models_tab(harness, theme, cx),
                ProviderTab::Settings => div()
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .child(self.render_completion_for(harness, theme, cx))
                    .children(self.render_updates_for(harness, theme, cx))
                    .into_any_element(),
            }
        };
        div()
            .flex()
            .flex_col()
            .child(header)
            .when(enabled && (d.installed || !custom), |el| el.child(tabs))
            .child(body)
            .into_any_element()
    }

    fn block_title(theme: &Theme, title: &str, description: &str) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(SharedString::from(title.to_owned())),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(description.to_owned())),
            )
    }

    fn accounts_tab(
        &self,
        harness: HarnessId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .px(px(24.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap(px(18.))
            .when(harness == HarnessId::ClaudeCode, |el| {
                el.child(self.connection_block(theme, cx))
            })
            .when(harness == HarnessId::Zuse, |el| {
                el.child(self.inference_endpoints_block(theme, cx))
                    .child(self.api_keys_block(theme, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(if accounts::signs_in(harness) {
                        div()
                            .child(self.accounts_panel(harness, theme, cx))
                            .into_any_element()
                    } else if harness == HarnessId::Zuse {
                        div().into_any_element()
                    } else {
                        div()
                            .text_size(px(12.))
                            .text_color(theme.text_muted)
                            .child(
                                "This agent signs in on its own; there's nothing to manage here.",
                            )
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn inference_endpoints_block(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .child(Self::block_title(
                theme,
                "Inference endpoints",
                "Run models from Vercel Token Pass, OpenRouter, or your own OpenAI / Anthropic-compatible URL locally and in Zuse Cloud.",
            ))
            .child(
                widgets::text_action(theme, widgets::ActionTone::Outlined, "Add")
                    .id("inference-endpoint-add")
                    .on_click(cx.listener(|page, _, _, cx| page.start_add_endpoint(cx))),
            );

        let mut block = div().flex().flex_col().gap(px(12.)).child(header);

        if let Loadable::Ready(rows) = &self.browser.endpoints {
            if !rows.is_empty() {
                let mut card = widgets::section_card(theme).mt_0();
                for (ix, ep) in rows.iter().enumerate() {
                    let ep_clone = ep.clone();
                    let del_id = ep.id.clone();
                    let scope = if ep.cloud_sync {
                        "Local & Cloud"
                    } else {
                        "Local only"
                    };
                    let meta = format!(
                        "{} · {} model{} · {scope}",
                        ep.endpoint
                            .trim_start_matches("https://")
                            .trim_start_matches("http://"),
                        ep.models.len(),
                        if ep.models.len() == 1 { "" } else { "s" }
                    );
                    card = card.child(
                        widgets::card_row(theme, ix == 0)
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(theme.success),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(widgets::row_title(theme, ep.label.clone()))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme.text_muted)
                                            .child(SensitiveText::new(meta)),
                                    ),
                            )
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Edit")
                                    .id(("endpoint-edit", ix))
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.start_edit_endpoint(&ep_clone, cx);
                                    })),
                            )
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Remove")
                                    .id(("endpoint-remove", ix))
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.delete_endpoint(del_id.clone(), cx);
                                    })),
                            ),
                    );
                }
                block = block.child(card);
            }
        }

        block.into_any_element()
    }

    pub(super) fn inference_endpoint_dialog(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.browser.endpoint_editing {
            return None;
        }
        let preset = self.browser.endpoint_preset.as_str();
        let is_custom = matches!(preset, "custom" | "local");
        let is_local = preset == "local";
        let console_url: Option<&'static str> = match preset {
            "vercel-token-pass" => Some("https://vercel.com/docs/ai-gateway/token-pass"),
            "openrouter" => Some("https://openrouter.ai/keys"),
            _ => None,
        };
        let preset_host = match preset {
            "vercel-token-pass" => "ai-gateway.vercel.sh",
            "openrouter" => "openrouter.ai",
            _ => "",
        };

        let tile = |ix: usize, id: &'static str, title: &'static str, sub: &'static str| {
            let active = preset == id;
            div()
                .id(("endpoint-preset", ix))
                .flex_1()
                .min_w_0()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .border_1()
                .border_color(if active {
                    theme.text_strong.opacity(0.32)
                } else {
                    theme.border
                })
                .bg(if active {
                    theme.text_strong.opacity(0.06)
                } else {
                    theme.text_strong.opacity(0.02)
                })
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(2.))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.apply_endpoint_preset(id, cx);
                }))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_strong)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_muted)
                        .child(sub),
                )
        };

        let presets_grid = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(tile(
                        0,
                        "vercel-token-pass",
                        "Vercel Token Pass",
                        "ai-gateway.vercel.sh",
                    ))
                    .child(tile(1, "openrouter", "OpenRouter", "openrouter.ai")),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(tile(2, "custom", "Custom URL", "OpenAI / Anthropic"))
                    .child(tile(3, "local", "Local", "Ollama / LM Studio")),
            );

        let protocol_chips = div().flex().flex_wrap().gap(px(6.)).children(
            [
                (InferenceProtocol::ChatCompletions, "OpenAI Chat"),
                (InferenceProtocol::Responses, "Responses"),
                (InferenceProtocol::Messages, "Anthropic"),
            ]
            .into_iter()
            .enumerate()
            .map(|(ix, (proto, label))| {
                let active = self.browser.endpoint_protocol == proto;
                let tone = if active {
                    widgets::ActionTone::Outlined
                } else {
                    widgets::ActionTone::Quiet
                };
                widgets::text_action(theme, tone, label)
                    .id(("endpoint-proto", ix))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.browser.endpoint_protocol = proto;
                        cx.notify();
                    }))
            }),
        );

        let modal = div()
            .id("inference-endpoint-modal")
            .w(px(440.))
            .rounded(px(14.))
            .border_1()
            .border_color(theme.text_strong.opacity(0.12))
            .bg(theme.bg)
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Header
            .child(
                div()
                    .px(px(20.))
                    .pt(px(20.))
                    .pb(px(14.))
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_strong)
                                    .child(if self.browser.endpoint_edit_id.is_some() {
                                        "Edit inference endpoint"
                                    } else {
                                        "Add inference endpoint"
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme.text_muted)
                                    .child("Use your own API key or inference URL locally and in Cloud."),
                            ),
                    )
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Quiet, "✕")
                            .id("endpoint-dialog-close")
                            .on_click(cx.listener(|page, _, _, cx| page.cancel_endpoint_edit(cx))),
                    ),
            )
            // Body
            .child(
                div()
                    .px(px(20.))
                    .pb(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(presets_grid)
                    .when(is_custom || self.browser.endpoint_advanced, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(widgets::field_label(theme, "Name"))
                                .child(popover::dialog_field(
                                    self.browser.endpoint_name_input.clone().into_any_element(),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(widgets::field_label(theme, "Endpoint URL"))
                                .child(popover::dialog_field(
                                    self.browser.endpoint_url_input.clone().into_any_element(),
                                )),
                        )
                    })
                    .when(!is_local, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(widgets::field_label(
                                            theme,
                                            if self.browser.endpoint_edit_id.is_some() {
                                                "API key (blank keeps saved key)"
                                            } else {
                                                "API key"
                                            },
                                        ))
                                        .when_some(console_url, |row, url| {
                                            row.child(
                                                div()
                                                    .id("endpoint-get-key")
                                                    .text_size(px(11.5))
                                                    .text_color(theme.text_muted)
                                                    .cursor_pointer()
                                                    .on_click(move |_, _, cx| cx.open_url(url))
                                                    .child("Get a key ↗"),
                                            )
                                        }),
                                )
                                .child(popover::dialog_field(
                                    self.browser.endpoint_key_input.clone().into_any_element(),
                                ))
                                .child(self.browser.endpoint_key_check.clone())
                                .when(!is_custom && !self.browser.endpoint_advanced, |col| {
                                    col.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme.text_muted)
                                            .child(SharedString::from(format!(
                                                "Models are fetched automatically from {preset_host}."
                                            ))),
                                    )
                                }),
                        )
                    })
                    .when(self.browser.endpoint_advanced, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(widgets::field_label(theme, "Protocol"))
                                .child(protocol_chips),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(widgets::field_label(theme, "Manual model IDs (optional)"))
                                .child(popover::dialog_field(
                                    self.browser.endpoint_models_input.clone().into_any_element(),
                                )),
                        )
                    })
                    .when(!is_local, |el| {
                        let reference = is_reference(self.browser.endpoint_key_input.read(cx).text());
                        let on = self.browser.endpoint_cloud_sync && !reference;
                        el.child(div().h(px(1.)).bg(theme.border)).child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(widgets::row_title(theme, "Use in Zuse Cloud"))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(theme.text_muted)
                                                .child(if reference {
                                                    tr(cx, msg::secrets::reference_local).into()
                                                } else {
                                                    SharedString::from(
                                                        "Deliver encrypted key to cloud workspaces",
                                                    )
                                                }),
                                        ),
                                )
                                .child(
                                    widgets::toggle_switch(theme, on, "endpoint-cloud-toggle")
                                        .id("endpoint-cloud-toggle")
                                        .when(reference, |toggle| toggle.opacity(0.5))
                                        .when(!reference, |toggle| {
                                            toggle.cursor_pointer().on_click(cx.listener(
                                                move |page, _, _, cx| {
                                                    page.browser.endpoint_cloud_sync = !on;
                                                    cx.notify();
                                                },
                                            ))
                                        }),
                                ),
                        )
                    })
                    .when_some(self.browser.endpoint_error.clone(), |el, error| {
                        el.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.danger_muted)
                                .child(SensitiveText::new(error)),
                        )
                    }),
            )
            // Footer
            .child(
                div()
                    .px(px(20.))
                    .py(px(13.))
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.text_strong.opacity(0.025))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        widgets::text_action(
                            theme,
                            widgets::ActionTone::Quiet,
                            if self.browser.endpoint_advanced {
                                "▾ Advanced"
                            } else {
                                "▸ Advanced"
                            },
                        )
                        .id("endpoint-advanced-toggle")
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.browser.endpoint_advanced = !page.browser.endpoint_advanced;
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                                    .id("endpoint-cancel")
                                    .on_click(
                                        cx.listener(|page, _, _, cx| page.cancel_endpoint_edit(cx)),
                                    ),
                            )
                            .child(
                                widgets::text_action(
                                    theme,
                                    widgets::ActionTone::Filled,
                                    if self.browser.endpoint_busy {
                                        "Connecting…"
                                    } else {
                                        "Connect"
                                    },
                                )
                                .id("endpoint-save")
                                .on_click(cx.listener(|page, _, _, cx| page.save_endpoint(cx))),
                            ),
                    ),
            );

        Some(
            div()
                .id("inference-endpoint-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::black().opacity(0.52))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|page, _, _, cx| page.cancel_endpoint_edit(cx)),
                )
                .child(modal)
                .into_any_element(),
        )
    }

    fn api_keys_block(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut block = div().flex().flex_col().gap(px(12.)).child(Self::block_title(
            theme,
            "API keys",
            "Run Kimi and GLM models in the Zuse agent with your own key. Keys are saved on this device and only sent to their provider.",
        ));
        let rows = match &self.browser.api_keys {
            Loadable::Ready(rows) => rows.clone(),
            Loadable::Error(error) => {
                return block
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.5))
                                    .text_color(theme.danger_muted)
                                    .child(SensitiveText::new(error.clone())),
                            )
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Outlined, "Retry")
                                    .id("api-keys-retry")
                                    .on_click(cx.listener(|page, _, _, cx| page.load_api_keys(cx))),
                            ),
                    )
                    .into_any_element();
            }
            _ => {
                return block
                    .child(popover::skeleton_rows(
                        "api-keys-skeleton",
                        theme,
                        3,
                        cx.entity_id(),
                        cx,
                    ))
                    .into_any_element();
            }
        };
        let mut card = widgets::section_card(theme).mt_0();
        for (ix, row) in rows.into_iter().enumerate() {
            let editing = self.browser.api_key_editing.as_deref() == Some(row.id.as_str());
            let models = row.models.join(", ");
            let status = if row.secret_reference.is_some() {
                models
            } else if row.has_key {
                format!("Key saved · {models}")
            } else if row.from_environment {
                let variable = &row.environment_variable;
                format!("Using {variable} from the environment · {models}")
            } else {
                format!("No key · {models}")
            };
            let dot = if row.has_key || row.from_environment {
                theme.success
            } else {
                theme.text_muted
            };
            let id = row.id.clone();
            let console = row.console_url.clone();
            card = card.child(
                widgets::card_row(theme, ix == 0)
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(widgets::row_title(theme, row.label.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(status)),
                            )
                            .child(div().text_size(px(11.)).text_color(theme.text_muted).child(
                                SharedString::from(match &row.secret_reference {
                                    Some(reference) => tr(cx, |l| {
                                        msg::secrets::reference_saved(l, reference.as_str())
                                    }),
                                    None => row.description.clone(),
                                }),
                            )),
                    )
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Quiet, "Get a key")
                            .id(("api-key-console", ix))
                            .on_click(move |_, _, cx| cx.open_url(&console)),
                    )
                    .when(row.has_key && !editing, |el| {
                        let id = id.clone();
                        el.child(
                            widgets::text_action(theme, widgets::ActionTone::Quiet, "Remove")
                                .id(("api-key-remove", ix))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.write_api_key(id.clone(), String::new(), cx)
                                })),
                        )
                    })
                    .when(!editing, |el| {
                        let id = id.clone();
                        el.child(
                            widgets::text_action(
                                theme,
                                widgets::ActionTone::Outlined,
                                if row.has_key { "Replace" } else { "Add key" },
                            )
                            .id(("api-key-edit", ix))
                            .on_click(cx.listener(
                                move |page, _, _, cx| page.edit_api_key(Some(id.clone()), cx),
                            )),
                        )
                    }),
            );
            if editing {
                card = card.child(
                    widgets::card_row(theme, false)
                        .flex_col()
                        .items_stretch()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(widgets::field_label(theme, "API key"))
                                .child(popover::dialog_field(
                                    self.browser.api_key_input.clone().into_any_element(),
                                ))
                                .child(self.browser.api_key_check.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    widgets::text_action(
                                        theme,
                                        widgets::ActionTone::Quiet,
                                        "Cancel",
                                    )
                                    .id("api-key-cancel")
                                    .on_click(
                                        cx.listener(|page, _, _, cx| page.edit_api_key(None, cx)),
                                    ),
                                )
                                .child(
                                    widgets::text_action(
                                        theme,
                                        widgets::ActionTone::Filled,
                                        if self.browser.api_key_busy {
                                            "Saving…"
                                        } else {
                                            "Save"
                                        },
                                    )
                                    .id("api-key-save")
                                    .on_click(cx.listener(|page, _, _, cx| page.save_api_key(cx))),
                                ),
                        ),
                );
            }
        }
        block = block.child(card);
        if let Some(error) = &self.browser.api_key_error {
            block = block.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.danger_muted)
                    .child(SensitiveText::new(error.clone())),
            );
        }
        block.into_any_element()
    }

    /// CLIProxyAPI, one more way to run Claude Code: its address, status,
    /// Check/Edit/Forget and On/Off, beside Claude Code's accounts.
    fn connection_block(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let connection = match &self.browser.connection {
            Loadable::Ready(c) if c.base_url.is_some() => Some(c.clone()),
            _ => None,
        };
        let proxy = connection.is_some();
        // On/Off is the proxy entry's own switch; it never counts as the
        // agent that keeps Claude Code's switch free.
        let switch = self.proxy_descriptor().filter(|_| proxy).map(|d| {
            let on = descriptor_enabled(d);
            widgets::toggle_switch(theme, on, "proxy-toggle")
                .id("proxy-toggle")
                .debug_selector(|| "proxy-toggle".into())
                .role(gpui::Role::Switch)
                .aria_label("CLIProxyAPI")
                .cursor_pointer()
                .on_click(
                    cx.listener(move |page, _, _, cx| page.toggle(HarnessId::ClaudeProxy, !on, cx)),
                )
        });
        let add = widgets::text_action(theme, widgets::ActionTone::Outlined, "Add")
            .id("proxy-add")
            .debug_selector(|| "proxy-add".into())
            .on_click(cx.listener(|page, _, _, cx| {
                page.clear_proxy_inputs(cx);
                page.browser.proxy_editing = true;
                cx.notify();
            }));

        let mut block = div().flex().flex_col().gap(px(12.)).child(
            div()
                .id("proxy-block")
                .debug_selector(|| "proxy-block".into())
                .flex()
                .items_start()
                .gap(px(16.))
                .child(
                    Self::block_title(
                        theme,
                        "CLIProxyAPI",
                        "Run Claude Code through a CLIProxyAPI you run. Pick it under Claude Code in the model picker; your accounts stay as they are.",
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .when(!proxy && !self.browser.proxy_editing, |el| el.child(add))
                .children(switch),
        );

        if proxy || self.browser.proxy_editing {
            let mut card = widgets::section_card(theme).mt_0();
            if let Some(c) = connection.as_ref() {
                let (color, line): (gpui::Hsla, String) = match c.health {
                    Some(ProxyHealth::Connected) => (
                        theme.success,
                        format!("Connected · {}", c.base_url.clone().unwrap_or_default()),
                    ),
                    Some(ProxyHealth::Unreachable) => (
                        theme.danger,
                        c.message
                            .clone()
                            .unwrap_or_else(|| "The proxy isn't answering.".into()),
                    ),
                    Some(ProxyHealth::Rejected) => (
                        theme.warning,
                        c.message
                            .clone()
                            .unwrap_or_else(|| "The proxy refused Zuse.".into()),
                    ),
                    None => (theme.text_muted, c.base_url.clone().unwrap_or_default()),
                };
                card = card.child(
                    widgets::card_row(theme, true)
                        .child(div().flex_none().size(px(7.)).rounded_full().bg(color))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(widgets::row_title(theme, line))
                                .child(
                                    div().text_size(px(11.)).text_color(theme.text_muted).child(
                                        match (&c.secret_reference, c.saved, c.has_key) {
                                            (Some(reference), ..) => {
                                                SharedString::from(tr(cx, |l| {
                                                    msg::secrets::reference_saved(
                                                        l,
                                                        reference.as_str(),
                                                    )
                                                }))
                                            }
                                            (None, false, _) => "Found on this computer".into(),
                                            (None, true, true) => "Access key saved".into(),
                                            (None, true, false) => "No access key".into(),
                                        },
                                    ),
                                ),
                        )
                        .child(
                            widgets::text_action(theme, widgets::ActionTone::Quiet, "Check")
                                .id("proxy-check")
                                .debug_selector(|| "proxy-check".into())
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.load_connection(cx);
                                    page.refresh_catalog(cx);
                                })),
                        )
                        .when(c.saved || c.health != Some(ProxyHealth::Connected), |el| {
                            el.child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Forget")
                                    .id("proxy-forget")
                                    .debug_selector(|| "proxy-forget".into())
                                    .text_color(theme.danger)
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.browser.proxy_editing = false;
                                        page.set_connection(
                                            serde_json::json!({ "forget": true }),
                                            false,
                                            cx,
                                        )
                                    })),
                            )
                        })
                        .when(!self.browser.proxy_editing, |el| {
                            el.child(
                                widgets::text_action(theme, widgets::ActionTone::Outlined, "Edit")
                                    .id("proxy-edit")
                                    .debug_selector(|| "proxy-edit".into())
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        let (url, reference) = match &page.browser.connection {
                                            Loadable::Ready(c) => (
                                                c.base_url.clone().unwrap_or_default(),
                                                c.secret_reference.clone().unwrap_or_default(),
                                            ),
                                            _ => Default::default(),
                                        };
                                        page.browser
                                            .proxy_url_input
                                            .update(cx, |i, cx| i.set_text(url, cx));
                                        page.browser
                                            .proxy_key_input
                                            .update(cx, |i, cx| i.set_text(reference, cx));
                                        page.browser.proxy_editing = true;
                                        cx.notify();
                                    })),
                            )
                        }),
                );
            }
            if self.browser.proxy_editing {
                card = card.child(
                    widgets::card_row(theme, connection.is_none())
                        .flex_col()
                        .items_stretch()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(widgets::field_label(theme, "Address"))
                                        .child(popover::dialog_field(
                                            self.browser.proxy_url_input.clone().into_any_element(),
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(widgets::field_label(theme, "Access key"))
                                        .child(popover::dialog_field(
                                            self.browser.proxy_key_input.clone().into_any_element(),
                                        )),
                                ),
                        )
                        .child(self.browser.proxy_key_check.clone())
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    widgets::text_action(
                                        theme,
                                        widgets::ActionTone::Quiet,
                                        "Cancel",
                                    )
                                    .id("proxy-cancel")
                                    .on_click(cx.listener(
                                        |page, _, _, cx| {
                                            page.browser.proxy_editing = false;
                                            page.browser.connection_error = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    widgets::text_action(
                                        theme,
                                        widgets::ActionTone::Filled,
                                        if self.browser.connection_busy {
                                            "Checking…"
                                        } else {
                                            "Save"
                                        },
                                    )
                                    .id("proxy-save")
                                    .debug_selector(|| "proxy-save".into())
                                    .on_click(cx.listener(|page, _, _, cx| page.save_proxy(cx))),
                                ),
                        ),
                );
            }
            block = block.child(card);
        }
        if let Some(error) = &self.browser.connection_error {
            block = block.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.danger_muted)
                    .child(SensitiveText::new(error.clone())),
            );
        }
        block.into_any_element()
    }

    fn models_tab(&self, harness: HarnessId, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let models = self.browser.models.get(&harness);
        let add = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(theme.font_mono.clone())
                    .child(popover::dialog_field(
                        self.browser.model_input.clone().into_any_element(),
                    )),
            )
            .child(
                widgets::action_button(theme, widgets::ActionTone::Outlined)
                    .id("provider-add-model")
                    .child(
                        crate::icons::icon(crate::icons::PLUS)
                            .size(px(12.))
                            .text_color(theme.text),
                    )
                    .child("Add model")
                    .on_click(cx.listener(|page, _, _, cx| page.add_model(cx))),
            );
        let list: AnyElement = match models {
            None | Some(Loadable::Idle | Loadable::Loading) => widgets::section_card(theme)
                .mt_0()
                .p(px(16.))
                .child(popover::skeleton_rows(
                    "provider-models-skeleton",
                    theme,
                    4,
                    cx.entity_id(),
                    cx,
                ))
                .into_any_element(),
            Some(Loadable::Error(error)) => div()
                .text_size(px(12.))
                .text_color(theme.danger_muted)
                .child(SensitiveText::new(format!("Couldn't load models: {error}")))
                .into_any_element(),
            Some(Loadable::Ready(models)) if models.is_empty() => div()
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child("This agent reported no models. Add a model ID above.")
                .into_any_element(),
            Some(Loadable::Ready(models)) => widgets::section_card(theme)
                .mt_0()
                .children(
                    models
                        .iter()
                        .filter(|m| m.custom)
                        .chain(models.iter().filter(|m| !m.custom))
                        .enumerate()
                        .map(|(ix, model)| {
                            let id = model.id.clone();
                            let remove_id = model.id.clone();
                            let shown = !model.hidden;
                            widgets::card_row(theme, ix == 0)
                                .flex_nowrap()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .child(
                                                    widgets::row_title(theme, model.label.clone())
                                                        .when(!shown, |el| {
                                                            el.text_color(theme.text_muted)
                                                        }),
                                                )
                                                .when(model.custom, |el| {
                                                    el.child(widgets::badge(theme, "Added"))
                                                }),
                                        )
                                        .when(model.label != model.id, |el| {
                                            el.child(
                                                div()
                                                    .truncate()
                                                    .font_family(theme.font_mono.clone())
                                                    .text_size(px(11.))
                                                    .text_color(theme.text_muted)
                                                    .child(model.id.clone()),
                                            )
                                        }),
                                )
                                .when(model.custom, |el| {
                                    el.child(
                                        div()
                                            .id(("provider-remove-model", ix))
                                            .size(px(26.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(6.))
                                            .cursor_pointer()
                                            .role(gpui::Role::Button)
                                            .aria_label("Remove model")
                                            .hover(|s| s.bg(theme.settings_frame_bg()))
                                            .on_click(cx.listener(move |page, _, _, cx| {
                                                page.remove_model(harness, remove_id.clone(), cx)
                                            }))
                                            .child(
                                                crate::icons::icon(
                                                    crate::icons::TRASH_BIN_MINIMALISTIC,
                                                )
                                                .size(px(14.))
                                                .text_color(theme.text_muted),
                                            ),
                                    )
                                })
                                .child(
                                    widgets::toggle_switch(
                                        theme,
                                        shown,
                                        format!("model-{harness:?}-{}", model.id),
                                    )
                                    .id(("provider-model-toggle", ix))
                                    .cursor_pointer()
                                    .role(gpui::Role::Switch)
                                    .aria_label(format!("Show {} in the model picker", model.label))
                                    .on_click(cx.listener(
                                        move |page, _, _, cx| {
                                            page.toggle_model(harness, id.clone(), cx)
                                        },
                                    )),
                                )
                        }),
                )
                .into_any_element(),
        };
        let summary = match models {
            Some(Loadable::Ready(models)) => {
                let hidden = models.iter().filter(|m| m.hidden).count();
                let shown = models.len() - hidden;
                if hidden > 0 {
                    format!("{shown} shown in the picker · {hidden} hidden")
                } else {
                    format!("{shown} shown in the picker")
                }
            }
            _ => String::new(),
        };
        div()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .child(Self::block_title(
                        theme,
                        "Models",
                        "Choose which models appear in the model picker. Older models start turned off. Add a model ID the agent doesn't list yet, like a new release or a proxy's model name.",
                    ).flex_1().min_w_0())
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Quiet, "Refresh")
                            .id("provider-models-refresh")
                            .on_click(cx.listener(move |page, _, _, cx| page.load_models(harness, true, cx))),
                    ),
            )
            .child(add)
            .when_some(self.browser.model_error.clone(), |el, error| {
                el.child(div().text_size(px(11.5)).text_color(theme.danger_muted).child(SensitiveText::new(error)))
            })
            .when(self.models_limited(cx), |el| el.child(managed::lock(theme, cx)))
            .when(!summary.is_empty(), |el| {
                el.child(div().text_size(px(11.)).text_color(theme.text_muted).child(SharedString::from(summary)))
            })
            .child(list)
            .into_any_element()
    }
}
