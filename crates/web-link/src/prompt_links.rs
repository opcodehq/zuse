//! Prompt links for the page: the same reading and writing as the app's.
use wasm_bindgen::prelude::*;
use zuse_protocol::HarnessId;
use zuse_protocol::prompt_link::{LinkedRepository, PromptLink, linked_runs};

/// `{ "link": … }` or `{ "error": … }` for a `zuse://new?…` link, `None` for
/// any other.
#[wasm_bindgen(js_name = readPromptLink)]
pub fn read_prompt_link(link: &str) -> Option<String> {
    Some(match PromptLink::parse(link)? {
        Ok(link) => serde_json::json!({ "link": link }).to_string(),
        Err(error) => serde_json::json!({ "error": error }).to_string(),
    })
}

/// The address that opens `prompt`. A repository or agent that can't be in a
/// link is left out.
#[wasm_bindgen(js_name = promptLinkUrl)]
pub fn prompt_link_url(
    prompt: &str,
    repository: Option<String>,
    agent: Option<String>,
    model: Option<String>,
) -> Result<String, JsError> {
    let mut link = PromptLink::new(prompt).map_err(|error| {
        let name = serde_json::to_value(error).ok();
        JsError::new(
            name.as_ref()
                .and_then(|name| name.as_str())
                .unwrap_or_default(),
        )
    })?;
    link.repository = repository.as_deref().and_then(LinkedRepository::read);
    if let Some(agent) = agent.filter(|agent| shared_agent(agent).is_some()) {
        link.agent = Some(agent);
        link.model = model;
    }
    Ok(link.web_url())
}

/// The runs a link's agent and model stand for, best first.
#[wasm_bindgen(js_name = linkedRuns)]
pub fn linked_runs_json(agent: &str, model: Option<String>) -> String {
    let runs = HarnessId::try_from(agent.to_owned())
        .map(|agent| linked_runs(agent, model.as_deref()))
        .unwrap_or_default();
    serde_json::to_string(&runs).unwrap_or_else(|_| "[]".into())
}

fn shared_agent(agent: &str) -> Option<HarnessId> {
    zuse_protocol::prompt_link::shared_agent(HarnessId::try_from(agent.to_owned()).ok()?)
}
