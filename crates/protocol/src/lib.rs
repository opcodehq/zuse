//! zuse-protocol — wire types shared by engine, UI, and RPC.
//!
//! Ported from zuse's `packages/control/src/wire.ts` + `packages/harness/src/types.ts`.
//! Context occupancy is replicated per chat; billing `Usage` remains a harness passthrough.

pub mod agent;
pub mod answer_files;
pub mod attachment_mentions;
pub mod automation;
pub mod branch_graph;
pub mod change_request_assessment;
pub mod chat_bridges;
pub mod chat_config;
pub mod chat_mentions;
pub mod chat_queue;
pub mod cloud;
pub mod cloud_billing;
pub mod cloud_catalog;
pub mod cloud_commands;
pub mod cloud_computers;
pub mod cloud_connections;
pub mod cloud_gateway;
pub mod cloud_handoff;
pub mod cloud_launch;
pub mod cloud_orchestration;
pub mod cloud_phones;
pub mod cloud_previews;
pub mod cloud_task_commands;
pub mod code_review;
pub mod compact_idle;
pub mod control;
pub mod creation_source;
pub mod custom_acp;
pub mod device_paths;
pub mod dictation;
pub mod discord;
pub mod doctor;
pub mod entities;
pub mod external_chat;
pub mod failure_class;
pub mod file_mentions;
pub mod git_text;
pub mod git_workspace;
pub mod github;
pub mod handoff;
pub mod input_answers;
pub mod invocation;
pub mod machine_setup;
pub mod managed_connection;
pub mod mcp_app;
pub mod message_search;
pub mod messages;
pub mod messages_fake;
pub mod methods;
pub mod model_defaults;
pub mod model_maker;
pub mod model_names;
pub mod model_offer;
pub mod motion;
pub mod pasted_keys;
pub mod permission;
pub mod phone_progress;
pub mod phone_relay;
pub mod phone_widgets;
pub mod plugin_mentions;
pub mod plugin_tools;
pub mod plugins;
pub mod pr_watch;
pub mod presentation;
pub mod preview;
pub mod project_creation;
pub mod projectless;
pub mod pull_request_flows;
pub mod pull_request_links;
pub mod pull_request_review;
pub mod pull_request_settings;
pub mod recovery;
pub mod rewind;
pub mod rpc_probe;
pub mod secret_reference;
pub mod session_commands;
pub mod shared_chats;
pub mod sidebar_pins;
pub mod skew;
pub mod t3_import;
pub mod thread_groups;
pub mod thread_launch;
pub mod view;
pub mod visual_session;
pub mod voice;
pub mod workflow;
pub mod workspace;
pub mod workspace_account;
pub use workspace_account::ChatOwnership;
pub mod intern_relay;
pub mod interns;
pub mod workspace_agreement;

pub use agent::*;
pub use chat_config::ChatConfigPatch;
pub use entities::*;
pub use preview::*;
pub use sidebar_pins::*;
pub use thread_groups::*;
pub use workflow::*;
pub use workspace::*;

/// Parse "0.2.12" (tolerating a `-suffix`/`+build` tail on the last part)
/// into a comparable triple — the fleet feature-gate primitive (device rows
/// stamp `Device::version` at boot). `None` for anything that doesn't lead
/// with three dotted integers, and gates treat `None` as "too old".
pub fn version_triple(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim().splitn(3, '.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch = parts.next()?;
    let patch: u64 = patch
        .split(['-', '+'])
        .next()
        .unwrap_or(patch)
        .parse()
        .ok()?;
    Some((major, minor, patch))
}

pub mod message_attachments;
pub mod message_budget;

pub mod browser_drafts;
pub mod browser_link;

pub mod prompt_link;
pub mod provider_setup;

pub mod completion_sound;
pub mod notifications;

pub mod plugin_setup;
pub mod plugin_state;
pub mod skill_catalog;

pub mod cloud_auth;

pub mod cloud_lifecycle;

pub mod cloud_harness_updates;
pub mod cloud_runtime_updates;

pub mod cloud_projects;

pub mod cloud_assets;
pub mod drive;

pub mod keep_awake;
pub mod running;
pub mod storage;
pub mod telemetry;
pub mod usage;
pub mod usage_format;
pub mod wrapped;

pub mod keybindings;
pub mod list_delta;
pub mod simulators;
pub mod slack;

pub mod computer_control;
pub mod computer_tasks;
pub mod workspace_automation;

pub mod activity;
pub mod attention;
pub use attention::{
    AttentionChange, AttentionEntry, AttentionPolicy, AttentionRequest, AttentionState,
    AttentionTarget, AttentionView, InternBinding, InternRole,
};

pub mod publications;
pub mod usage_limit;
pub mod usage_prices;
