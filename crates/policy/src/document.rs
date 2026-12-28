//! From what an administrator wrote to the rules in force.
//!
//! A mistake never allows more than was meant: a rule that can't be read
//! applies at its strictest and is reported. An entry of a list that can't be
//! read is left out, which only ever allows less.
use serde_json::Value;
use zuse_protocol::managed_policy::{CUSTOM_AGENTS, Capability, Problem, Rules, agent_id};
use zuse_protocol::{HarnessId, SandboxLevel};

/// A policy as its place keeps it: names and values, in order.
pub(crate) type Entries = Vec<(String, Value)>;

const ORGANIZATION: &str = "organization";
const AGENTS: &str = "allowedAgents";
const MODELS: &str = "allowedModels";
const ACCESS: &str = "maxAccess";

/// How far a misspelled name may be from the rule it was meant to be.
const TYPO: usize = 2;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Document {
    pub organization: Option<String>,
    pub rules: Rules,
    pub problems: Vec<Problem>,
}

pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    [ORGANIZATION, AGENTS, MODELS, ACCESS]
        .into_iter()
        .chain(Capability::ALL.map(Capability::rule))
}

impl Document {
    pub fn parse(entries: Entries) -> Self {
        let mut document = Self::default();
        let mut seen = Vec::new();
        for (key, value) in entries {
            if ignored(&key) {
                continue;
            }
            let Some(name) = names().find(|name| name.eq_ignore_ascii_case(&key)) else {
                document.misnamed(&key);
                continue;
            };
            if seen.contains(&name) {
                document.fail(name, "It is set more than once.");
                continue;
            }
            seen.push(name);
            document.read(name, value);
        }
        document
    }

    fn read(&mut self, name: &'static str, value: Value) {
        match name {
            ORGANIZATION => match value.as_str().map(str::trim) {
                Some(text) if !text.is_empty() && text.chars().count() <= 100 => {
                    self.organization = Some(text.to_owned());
                }
                _ => self.report(name, "Use a name of up to 100 characters."),
            },
            AGENTS => {
                let read = self.list(name, value, |entry| {
                    if entry.eq_ignore_ascii_case(CUSTOM_AGENTS) {
                        return Ok(CUSTOM_AGENTS.to_owned());
                    }
                    match HarnessId::try_from(entry.to_ascii_lowercase()) {
                        Ok(HarnessId::CustomAcp(_)) => Err(format!(
                            "“{entry}” is an agent someone added on a computer. Allow all of them with “{CUSTOM_AGENTS}”, or none."
                        )),
                        Ok(HarnessId::Mock | HarnessId::ClaudeProxy) | Err(_) => {
                            Err(format!("“{entry}” isn’t an agent this version of Zuse knows."))
                        }
                        Ok(agent) => Ok(agent_id(agent)),
                    }
                });
                self.restrict(|rules| &mut rules.allowed_agents, read);
            }
            MODELS => {
                let read = self.list(name, value, |entry| {
                    let start = entry.strip_suffix('*').unwrap_or(entry);
                    if start.contains('*') {
                        Err(format!("In “{entry}”, * can only be the last character."))
                    } else {
                        Ok(entry.to_owned())
                    }
                });
                self.restrict(|rules| &mut rules.allowed_models, read);
            }
            ACCESS => {
                let level = match value.as_str().map(str::to_ascii_lowercase).as_deref() {
                    Some("ask") => SandboxLevel::WorkspaceWrite,
                    Some("auto") => SandboxLevel::Auto,
                    Some("full") => SandboxLevel::DangerFullAccess,
                    _ => return self.fail(name, "Use “ask”, “auto” or “full”."),
                };
                // A second, misspelled `maxAccess` may already have set it.
                self.rules.max_access = Some(self.rules.clamp_access(level));
            }
            _ => match switch(&value) {
                Some(true) => {}
                Some(false) => self.strictest(name),
                None => self.fail(name, "Use true or false."),
            },
        }
    }

    /// A list rule's readable entries, or `None` when it isn't a list.
    fn list(
        &mut self,
        name: &'static str,
        value: Value,
        entry: impl Fn(&str) -> Result<String, String>,
    ) -> Option<Vec<String>> {
        let Value::Array(items) = value else {
            self.fail(name, "Use a list of names.");
            return None;
        };
        let mut read = Vec::new();
        for item in items {
            match item.as_str().map(str::trim).filter(|text| !text.is_empty()) {
                Some(text) => match entry(text) {
                    Ok(text) => read.push(text),
                    Err(message) => self.report(name, &format!("{message} It was left out.")),
                },
                None => self.report(name, "An entry isn’t a name. It was left out."),
            }
        }
        Some(read)
    }

    /// Set a list rule, unless a misspelled twin already made it strictest.
    fn restrict(
        &mut self,
        rule: impl Fn(&mut Rules) -> &mut Option<Vec<String>>,
        read: Option<Vec<String>>,
    ) {
        if let Some(read) = read {
            rule(&mut self.rules).get_or_insert(read);
        }
    }

    fn strictest(&mut self, name: &str) {
        let strictest = Rules::strictest();
        match name {
            AGENTS => self.rules.allowed_agents = strictest.allowed_agents,
            MODELS => self.rules.allowed_models = strictest.allowed_models,
            ACCESS => self.rules.max_access = strictest.max_access,
            name => {
                if let Some(capability) = Capability::ALL.into_iter().find(|c| c.rule() == name) {
                    self.rules.block(capability);
                }
            }
        }
    }

    /// `name` can't be read: its strictest applies.
    fn fail(&mut self, name: &'static str, why: &str) {
        if name == ORGANIZATION {
            return self.report(name, why);
        }
        self.strictest(name);
        self.report(
            name,
            &format!("{why} Until then it applies at its strictest."),
        );
    }

    fn misnamed(&mut self, key: &str) {
        let meant = names()
            .map(|name| {
                let distance =
                    strsim::levenshtein(&name.to_ascii_lowercase(), &key.to_ascii_lowercase());
                (distance, name)
            })
            .min()
            .filter(|(distance, _)| *distance <= TYPO);
        match meant {
            Some((_, name)) => {
                self.strictest(name);
                self.report(
                    key,
                    &format!(
                        "There is no such rule. It looks like “{name}”, which applies at its strictest until this is fixed."
                    ),
                );
            }
            None => self.report(
                key,
                "This version of Zuse doesn’t know this rule, so it restricts nothing.",
            ),
        }
    }

    fn report(&mut self, rule: &str, message: &str) {
        self.problems.push(Problem {
            rule: Some(rule.to_owned()),
            message: message.to_owned(),
        });
    }
}

/// What the systems themselves put beside the rules: a JSON editor's schema
/// link, a configuration profile's own keys, a registry key's default value.
fn ignored(key: &str) -> bool {
    key.is_empty() || key == "$schema" || key.starts_with("Payload")
}

/// Group Policy and the registry write 1 and 0.
fn switch(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        Value::Number(number) => match number.as_u64() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: Value) -> Document {
        let Value::Object(map) = value else {
            panic!("an object")
        };
        Document::parse(map.into_iter().collect())
    }

    #[test]
    fn every_rule_reads() {
        let document = parse(json!({
            "$schema": "https://example.com",
            "organization": " Example Corp ",
            "allowedAgents": ["claude-code", "Codex", "custom"],
            "allowedModels": ["claude-*", "gpt-5"],
            "maxAccess": "auto",
            "remoteAccess": false,
            "cloudComputers": 0,
            "sharing": true,
            "usageData": 1,
        }));
        assert_eq!(document.problems, []);
        assert_eq!(document.organization.as_deref(), Some("Example Corp"));
        let rules = document.rules;
        assert_eq!(
            rules.allowed_agents.unwrap(),
            ["claude-code", "codex", "custom"]
        );
        assert_eq!(rules.allowed_models.unwrap(), ["claude-*", "gpt-5"]);
        assert_eq!(rules.max_access, Some(SandboxLevel::Auto));
        assert_eq!(
            rules.blocked,
            [Capability::RemoteAccess, Capability::CloudComputers]
        );
    }

    #[test]
    fn a_rule_that_cant_be_read_applies_at_its_strictest_and_is_named() {
        for name in names().filter(|name| *name != ORGANIZATION) {
            for wrong in [json!("sometimes"), json!(null), json!({}), json!(7)] {
                let document = parse(json!({ name: wrong }));
                let mut strictest = Document::default();
                strictest.strictest(name);
                assert_eq!(document.rules, strictest.rules, "{name}");
                assert!(!document.rules.is_empty(), "{name}");
                assert_eq!(document.problems.len(), 1);
                assert_eq!(document.problems[0].rule.as_deref(), Some(name));
            }
        }
    }

    #[test]
    fn a_misspelled_rule_is_strict_too_whichever_comes_first() {
        let document = parse(json!({ "remotAccess": true }));
        assert!(!document.rules.allows(Capability::RemoteAccess));
        assert_eq!(document.problems[0].rule.as_deref(), Some("remotAccess"));

        for entries in [
            [
                ("allowedAgent", json!(["codex"])),
                (AGENTS, json!(["codex"])),
            ],
            [
                (AGENTS, json!(["codex"])),
                ("allowedAgent", json!(["codex"])),
            ],
        ] {
            let document =
                Document::parse(entries.map(|(key, value)| (key.to_owned(), value)).into());
            assert_eq!(document.rules.allowed_agents, Some(vec![]));
        }
        let document = Document::parse(vec![
            ("maxAcces".into(), json!("ask")),
            (ACCESS.into(), json!("full")),
        ]);
        assert_eq!(
            document.rules.max_access,
            Some(SandboxLevel::WorkspaceWrite)
        );
    }

    #[test]
    fn a_rule_set_twice_is_strict() {
        let document = Document::parse(vec![
            ("sharing".into(), json!(false)),
            ("Sharing".into(), json!(true)),
            (AGENTS.into(), json!(["codex"])),
            (AGENTS.into(), json!(["codex", "claude-code"])),
        ]);
        assert!(!document.rules.allows(Capability::Sharing));
        assert_eq!(document.rules.allowed_agents, Some(vec![]));
        assert_eq!(document.problems.len(), 2);
    }

    #[test]
    fn a_rule_from_the_future_is_reported_and_changes_nothing() {
        let document = parse(json!({ "screenRecording": false }));
        assert!(document.rules.is_empty());
        assert_eq!(
            document.problems[0].rule.as_deref(),
            Some("screenRecording")
        );
    }

    #[test]
    fn entries_that_cant_be_read_are_left_out() {
        let document = parse(json!({
            "allowedAgents": ["codex", "acp-mine", "mock", "clippy", 3],
            "allowedModels": ["gpt-*", "*-mini", ""],
        }));
        assert_eq!(document.rules.allowed_agents, Some(vec!["codex".into()]));
        assert_eq!(document.rules.allowed_models, Some(vec!["gpt-*".into()]));
        assert_eq!(document.problems.len(), 6);
    }

    #[test]
    fn a_bad_organization_name_restricts_nothing() {
        let document = parse(json!({ "organization": 4 }));
        assert!(document.rules.is_empty());
        assert_eq!(document.organization, None);
        assert_eq!(document.problems.len(), 1);
    }
}
