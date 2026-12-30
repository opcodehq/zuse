//! What a model is called, for every surface that names one: the composer
//! chip, the model picker, chat details and the Intern form all ask here.
//!
//! Catalogs come and go (a cloud chat's catalog is cleared and rebuilt on
//! every context refresh, an older catalog may lack a model, a live row may
//! carry only its id), so a name never depends on the catalog in front of
//! the surface right now:
//!
//! - every readable label any catalog showed is remembered for the life of
//!   the process, and a row whose label is just its id never replaces it;
//! - a native subscription id (`chatgpt/…`, `supergrok/…`) shares its name
//!   with the agent's own id for the same model;
//! - a model nothing has named reads as a humanised id, never the raw id.

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

use crate::Model;

static KNOWN: LazyLock<RwLock<HashMap<String, String>>> = LazyLock::new(Default::default);

/// The provider prefixes a native subscription id carries over the agent's
/// own id for the same model.
const NATIVE_PREFIXES: [&str; 2] = ["chatgpt/", "supergrok/"];

/// The id the same model has without a native subscription prefix.
fn bare(id: &str) -> &str {
    NATIVE_PREFIXES
        .iter()
        .find_map(|prefix| id.strip_prefix(prefix))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(id)
}

/// Whether two ids, whoever sells them, are the same model: credits write
/// `managed/claude-sonnet-5.6` for the `claude-sonnet-5-6` an agent runs.
pub fn same_model(a: &str, b: &str) -> bool {
    fn key(id: &str) -> String {
        let slug = id.rsplit('/').next().unwrap_or(id);
        let slug = slug.split([':', '[']).next().unwrap_or(slug);
        let slug = slug.to_ascii_lowercase().replace(['.', '_', ' '], "-");
        // A dated release (`…-20251001`) is the model it dates.
        match slug.rsplit_once('-') {
            Some((name, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => {
                name.to_owned()
            }
            _ => slug,
        }
    }
    let key_a = key(a);
    !key_a.is_empty() && key_a == key(b)
}

/// Whether `label` names the model rather than repeating its id.
fn readable(id: &str, label: &str) -> bool {
    let label = label.trim();
    !label.is_empty() && !label.eq_ignore_ascii_case(id) && !label.eq_ignore_ascii_case(bare(id))
}

/// Remember one model's label. Ignored when it only repeats the id.
pub fn remember(id: &str, label: &str) {
    if !readable(id, label) {
        return;
    }
    let Ok(mut known) = KNOWN.write() else {
        return;
    };
    known.insert(id.to_owned(), label.to_owned());
    let bare = bare(id);
    if bare != id {
        known.insert(bare.to_owned(), label.to_owned());
    }
}

/// Remember every readable label in a catalog.
pub fn remember_all<'a>(models: impl IntoIterator<Item = &'a Model>) {
    for model in models {
        remember(&model.id, &model.label);
    }
}

/// A label some catalog showed for `id` (or the same model's other id).
pub fn known(id: &str) -> Option<String> {
    let known = KNOWN.read().ok()?;
    known
        .get(id)
        .or_else(|| known.get(bare(id)))
        .or_else(|| {
            NATIVE_PREFIXES
                .iter()
                .find_map(|prefix| known.get(&format!("{prefix}{id}")))
        })
        .cloned()
}

/// The name to show for `id`. `label` is what the caller's own source
/// says (a catalog row, a remembered pick); it wins when readable.
pub fn name(id: &str, label: Option<&str>) -> String {
    if let Some(label) = label.filter(|label| readable(id, label)) {
        return label.to_owned();
    }
    known(id).unwrap_or_else(|| humanize(id))
}

/// Learn a catalog's labels, then give every row a readable one. Used where
/// catalogs enter a surface, so rows, chips and menus agree.
pub fn name_rows(models: &mut [Model]) {
    remember_all(models.iter());
    for model in models.iter_mut() {
        if !readable(&model.id, &model.label) {
            model.label = name(&model.id, None);
        }
    }
}

/// A readable name made from an id alone: `chatgpt/gpt-6.3-astra` reads
/// "GPT-6.3 Astra", `managed/moonshotai/kimi-k2` reads "Kimi K2".
pub fn humanize(id: &str) -> String {
    let slug = id.rsplit('/').next().unwrap_or(id);
    let slug = slug.split(':').next().unwrap_or(slug);
    let mut words: Vec<String> = Vec::new();
    for token in slug.split(['-', '_', ' ']).filter(|t| !t.is_empty()) {
        let numeric = token.starts_with(|c: char| c.is_ascii_digit());
        match words.last_mut() {
            // "gpt-6.3" keeps its hyphen, as the vendor writes it.
            Some(last) if numeric && last == "GPT" => {
                last.push('-');
                last.push_str(token);
            }
            // "4-5" is a version: "4.5".
            Some(last)
                if numeric
                    && token.len() <= 2
                    && last.len() <= 2
                    && last.chars().all(|c| c.is_ascii_digit()) =>
            {
                last.push('.');
                last.push_str(token);
            }
            _ => words.push(word(token)),
        }
    }
    if words.is_empty() {
        return id.to_owned();
    }
    words.join(" ")
}

fn word(token: &str) -> String {
    const UPPER: [&str; 6] = ["gpt", "glm", "ai", "api", "llm", "oss"];
    if UPPER.contains(&token.to_ascii_lowercase().as_str()) {
        return token.to_ascii_uppercase();
    }
    let mut chars = token.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, label: &str) -> Model {
        Model {
            id: id.into(),
            label: label.into(),
            description: None,
            reasoning_levels: vec![],
            options: vec![],
            unlimited: false,
        }
    }

    #[test]
    fn a_prefixed_id_reads_as_its_agents_name() {
        remember("gpt-test-prefixed", "GPT Test Prefixed");
        assert_eq!(name("chatgpt/gpt-test-prefixed", None), "GPT Test Prefixed");
        remember("supergrok/grok-test-x", "Grok Test X");
        assert_eq!(name("grok-test-x", None), "Grok Test X");
    }

    #[test]
    fn a_row_that_only_repeats_its_id_never_replaces_a_name() {
        let mut first = [row("chatgpt/gpt-test-keep", "GPT Keep")];
        name_rows(&mut first);
        let mut refreshed = [row("chatgpt/gpt-test-keep", "chatgpt/gpt-test-keep")];
        name_rows(&mut refreshed);
        assert_eq!(refreshed[0].label, "GPT Keep");
        let mut bare = [row("chatgpt/gpt-test-keep", "gpt-test-keep")];
        name_rows(&mut bare);
        assert_eq!(bare[0].label, "GPT Keep");
        assert_eq!(name("chatgpt/gpt-test-keep", None), "GPT Keep");
    }

    #[test]
    fn a_model_nothing_named_still_reads_as_a_name() {
        assert_eq!(name("chatgpt/gpt-9.9-unseen", None), "GPT-9.9 Unseen");
        assert_eq!(
            name("chatgpt/gpt-9.9-unseen", Some("chatgpt/gpt-9.9-unseen")),
            "GPT-9.9 Unseen"
        );
        assert_eq!(humanize("claude-sonnet-4-5"), "Claude Sonnet 4.5");
        assert_eq!(humanize("managed/moonshotai/kimi-k2"), "Kimi K2");
        assert_eq!(humanize("grok-4-fast"), "Grok 4 Fast");
        assert_eq!(humanize("z-ai/glm-5.3"), "GLM 5.3");
    }

    #[test]
    fn a_model_is_the_same_whoever_sells_it() {
        for (credits, own) in [
            ("managed/claude-sonnet-5.6", "claude-sonnet-5-6"),
            ("managed/gpt-6-luna", "chatgpt/gpt-6-luna"),
            ("managed/openai/gpt-6.1", "gpt-6.1"),
            ("managed/claude-haiku-4.5", "claude-haiku-4-5-20251001"),
            ("managed/claude-opus-5.6", "claude-opus-5-6[1m]"),
        ] {
            assert!(same_model(credits, own), "{credits} {own}");
        }
        for (credits, other) in [
            ("managed/claude-sonnet-5", "claude-sonnet-5-6"),
            ("managed/gpt-6", "gpt-6-luna"),
            ("managed/glm-5.3-flash", "glm-5.3"),
            ("", ""),
        ] {
            assert!(!same_model(credits, other), "{credits} {other}");
        }
    }

    #[test]
    fn a_readable_label_from_the_caller_wins() {
        assert_eq!(name("gpt-test-own", Some("Own Label")), "Own Label");
    }
}
