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
