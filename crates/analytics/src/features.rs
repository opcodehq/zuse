//! Product actions only. Watches, polling, file contents and keystrokes are excluded.
//! A method's feature is declared on its row in [`m::spec`]; commands,
//! mutations and plugin actions are told apart here by their params.
use serde_json::Value;
use zuse_protocol::methods as m;

const COMMANDS: &[(&str, &str)] = &[
    ("run", "message submitted"),
    ("steer", "message submitted"),
    ("interrupt", "turn interrupted"),
    ("respondInput", "permission answered"),
    ("stopBackgroundTask", "background task stopped"),
];
const MUTATIONS: &[(&str, &str)] = &[
    ("createChat", "chat created"),
    ("createSpace", "project created"),
    ("deleteSpace", "project deleted"),
    ("deleteChat", "chat deleted"),
    ("forceDeleteChat", "chat deleted"),
    ("setChatArchived", "chat archived"),
    ("setChatCwd", "chat checkout changed"),
    ("changeSidebarPin", "sidebar pin changed"),
];
const PLUGINS: &[(&str, &str)] = &[
    ("connect", "plugin connected"),
    ("addServer", "plugin connected"),
    ("addLocalServer", "plugin connected"),
    ("removeServer", "plugin removed"),
];
const GIT_ACTIONS: &[&str] = &[
    "stage",
    "unstage",
    "commit",
    "push",
    "pull",
    "fetch",
    "createBranch",
    "switchBranch",
    "createPullRequest",
];
const REQUEST_ACTIONS: &[&str] = &[
    "edit",
    "addReviewers",
    "merge",
    "enableAutoMerge",
    "disableAutoMerge",
    "markReady",
    "markDraft",
    "close",
    "reopen",
];

fn lookup(rows: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    rows.iter()
        .find_map(|(candidate, name)| (*candidate == key).then_some(*name))
}

pub fn feature(method: &str, params: &Value) -> Option<&'static str> {
    match method {
        m::QUEUE_COMMAND => lookup(COMMANDS, params.pointer("/command/kind")?.as_str()?),
        m::MUTATE => lookup(MUTATIONS, params.get("op")?.as_str()?),
        m::PLUGINS => lookup(PLUGINS, params.get("action")?.as_str()?),
        _ => m::spec(method).feature,
    }
}

pub fn valid_name(name: &str) -> bool {
    m::METHODS.iter().any(|method| method.feature == Some(name))
        || [COMMANDS, MUTATIONS, PLUGINS]
            .into_iter()
            .any(|rows| rows.iter().any(|(_, candidate)| *candidate == name))
}

pub fn variant(method: &str, params: &Value) -> Option<&'static str> {
    let name = feature(method, params)?;
    let candidate = match method {
        m::GIT_WORKSPACE_ACTION => params.pointer("/operation/action")?.as_str()?,
        m::UPDATE_CHANGE_REQUEST | m::UPDATE_CHANGE_REQUEST_AT_HEAD => {
            params.pointer("/update/kind")?.as_str()?
        }
        m::MUTATE if name == "chat archived" => match params.get("archived")?.as_bool()? {
            true => "archive",
            false => "restore",
        },
        m::QUEUE_COMMAND => params.pointer("/command/kind")?.as_str()?,
        _ => return None,
    };
    variants(name)
        .iter()
        .copied()
        .find(|value| *value == candidate)
}

fn variants(feature: &str) -> &'static [&'static str] {
    match feature {
        "git action" => GIT_ACTIONS,
        "pull request updated" => REQUEST_ACTIONS,
        "chat archived" => &["archive", "restore"],
        "message submitted" => &["run", "steer"],
        "turn interrupted" => &["interrupt"],
        "permission answered" => &["respondInput"],
        "background task stopped" => &["stopBackgroundTask"],
        _ => &[],
    }
}

pub fn valid_variant(feature: &str, value: &str) -> bool {
    variants(feature).contains(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn actions_are_closed_and_do_not_read_private_values() {
        let params =
            json!({"operation": {"action": "commit", "message": "private"}, "cwd": "/private"});
        assert_eq!(
            feature(m::GIT_WORKSPACE_ACTION, &params),
            Some("git action")
        );
        assert_eq!(variant(m::GIT_WORKSPACE_ACTION, &params), Some("commit"));
        assert_eq!(
            variant(
                m::GIT_WORKSPACE_ACTION,
                &json!({"operation":{"action":"private"}})
            ),
            None
        );
        assert!(!valid_variant("chat created", "commit"));
    }

    #[test]
    fn reads_polling_keystrokes_and_background_refresh_do_not_count() {
        for method in [
            m::WATCH_CHAT_CONFIG,
            m::WRITE_TERMINAL,
            m::WATCH_CONNECTIVITY,
            m::WARM_WORKSPACE_SEARCH,
            m::LIST_CHANGE_REQUEST_PAGE,
            m::READ_WORKSPACE_FILE,
            m::RESIZE_TERMINAL,
            m::WATCH_TRANSFERS,
        ] {
            assert!(feature(method, &json!({})).is_none(), "{method}");
        }
    }

    #[test]
    fn command_and_lifecycle_variants_do_not_conflate_reverse_actions() {
        assert_eq!(
            variant(m::MUTATE, &json!({"op":"setChatArchived","archived":false})),
            Some("restore")
        );
        assert_eq!(
            variant(
                m::QUEUE_COMMAND,
                &json!({"command":{"kind":"steer","prompt":"private"}})
            ),
            Some("steer")
        );
        assert_eq!(
            variant(
                m::UPDATE_CHANGE_REQUEST,
                &json!({"update":{"kind":"enableAutoMerge","method":"squash"}})
            ),
            Some("enableAutoMerge")
        );
        assert!(feature(m::PLUGINS, &json!({"action":"private"})).is_none());
    }
}
