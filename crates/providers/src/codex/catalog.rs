//! Model catalog + effort mapping for Codex, ported from zuse's
//! `packages/harness/src/codex.ts`.
//!
//! The live catalog comes from the app server's paginated `model/list`
//! (experimentalApi). This snapshot is the failure/offline fallback, kept in
//! newest-first order so a picker remains useful when discovery cannot run.

use zuse_protocol::{Model, ModelOption, ModelOptionChoice, ReasoningLevel, SandboxLevel};

/// Fallback when a model has no advertised ladder. Keep `persistent` opt-in
/// via `model/list` rather than offering it on unknown models.
pub(crate) const REASONING_LEVELS: &[ReasoningLevel] = &[
    ReasoningLevel::Minimal,
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
    ReasoningLevel::Max,
    ReasoningLevel::Ultra,
];

/// Codex's API rejects `minimal` when default tools (web_search, image_gen)
/// are enabled, and doesn't know Claude's ultracode/ultrathink modes. It DOES
/// accept `max` and `ultra` natively (gpt-5.6+), so those pass straight
/// through — only the levels Codex can't take are clamped to the nearest
/// effort (port of codex.ts `toEffort`).
pub(crate) fn to_effort(reasoning: Option<ReasoningLevel>) -> Option<&'static str> {
    Some(match reasoning? {
        ReasoningLevel::Minimal | ReasoningLevel::Low => "low",
        ReasoningLevel::Medium => "medium",
        ReasoningLevel::High => "high",
        ReasoningLevel::XHigh | ReasoningLevel::Ultracode | ReasoningLevel::Ultrathink => "xhigh",
        ReasoningLevel::Max => "max",
        ReasoningLevel::Ultra => "ultra",
        ReasoningLevel::Persistent => "persistent",
    })
}

/// `thread/start`'s `sandbox` param (kebab-case wire words). Plan mode runs
/// in Codex's read-only sandbox whatever the access level.
pub(crate) fn sandbox_mode(sandbox: SandboxLevel, plan: bool) -> &'static str {
    if plan {
        return "read-only";
    }
    match sandbox {
        SandboxLevel::WorkspaceWrite | SandboxLevel::Auto => "workspace-write",
        SandboxLevel::DangerFullAccess => "danger-full-access",
    }
}

/// `turn/start`'s `sandboxPolicy.type` (camelCase variant of the same policy).
pub(crate) fn sandbox_policy_type(sandbox: SandboxLevel, plan: bool) -> &'static str {
    if plan {
        return "readOnly";
    }
    match sandbox {
        SandboxLevel::WorkspaceWrite | SandboxLevel::Auto => "workspaceWrite",
        SandboxLevel::DangerFullAccess => "dangerFullAccess",
    }
}

/// Workspace-write keeps network restricted; the configured approval policy
/// lets the user explicitly approve required escalations.
pub(crate) fn sandbox_policy_value(sandbox: SandboxLevel, plan: bool) -> serde_json::Value {
    let mut policy = serde_json::Map::new();
    policy.insert("type".into(), sandbox_policy_type(sandbox, plan).into());
    if !plan && matches!(sandbox, SandboxLevel::WorkspaceWrite | SandboxLevel::Auto) {
        policy.insert("networkAccess".into(), false.into());
    }
    serde_json::Value::Object(policy)
}

/// `approvalsReviewer` for "Approve for me": Codex's automatic reviewer
/// decides escalations the workspace sandbox would otherwise ask about.
/// Other levels omit the parameter and keep the user as the reviewer.
pub(crate) fn approvals_reviewer(sandbox: SandboxLevel, plan: bool) -> Option<&'static str> {
    (!plan && sandbox.automatic_review()).then_some("auto_review")
}

const ULTRA_LADDER: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
    ReasoningLevel::Max,
    ReasoningLevel::Ultra,
];

const MAX_LADDER: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
    ReasoningLevel::Max,
];

const XHIGH_LADDER: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
];

/// The service-tier select the app server reports per model (`serviceTiers` /
/// `additionalSpeedTiers` in `model/list`); "default" means Standard and is
/// omitted from the wire params entirely.
fn service_tier() -> ModelOption {
    ModelOption {
        id: "serviceTier".into(),
        label: "Service Tier".into(),
        choices: vec![
            ModelOptionChoice {
                id: "default".into(),
                label: "Standard".into(),
            },
            ModelOptionChoice {
                id: "fast".into(),
                label: "Fast".into(),
            },
        ],
        default_choice: "default".into(),
    }
}

fn model(
    id: &str,
    label: &str,
    description: &str,
    ladder: &[ReasoningLevel],
    options: Vec<ModelOption>,
) -> Model {
    Model {
        id: id.into(),
        label: label.into(),
        description: (!description.is_empty()).then(|| description.into()),
        reasoning_levels: ladder.to_vec(),
        options,
        unlimited: false,
    }
}

/// The curated fallback catalog: newest family first, with efforts as the
/// app server reports them. Daybreak Blue reports NO service tiers, so it
/// carries no trait — sending `serviceTier: priority` for it would be
/// rejected. The live `model/list` remains authoritative whenever available.
pub(crate) fn static_models() -> Vec<Model> {
    vec![
        model(
            "gpt-6.3-astra",
            "GPT-6.3-Astra",
            "Our most capable and intuitive model.",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-6.2-astra",
            "GPT-6.2-Astra",
            "Previous generation model for complex coding and professional work.",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-6.2-sol",
            "GPT-6.2-Sol",
            "Fast, go-to model for coding and everyday work.",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-6.1-terra",
            "GPT-6.1 Terra",
            "Efficient model that excels at visual understanding and computer use.",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-6.1-sol",
            "GPT-6.1-Sol",
            "Previous generation model for coding and everyday work.",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-6-astra",
            "GPT-6-Astra",
            "Our most capable model for complex, demanding work.",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.6-sol",
            "GPT-5.6-Sol",
            "Frontier reasoning flagship",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.6-terra",
            "GPT-5.6-Terra",
            "Deep multi-step agentic work",
            ULTRA_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.6-luna",
            "GPT-5.6-Luna",
            "Fast frontier model",
            MAX_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-daybreak-blue-latest",
            "Daybreak Blue",
            "Frontier model for defensive cybersecurity work",
            ULTRA_LADDER,
            Vec::new(),
        ),
        model(
            "gpt-5.5",
            "GPT-5.5",
            "Previous generation flagship",
            XHIGH_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.4",
            "GPT-5.4",
            "Reliable general coding",
            XHIGH_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.4-mini",
            "GPT-5.4-Mini",
            "Small, fast and capable",
            XHIGH_LADDER,
            vec![service_tier()],
        ),
        model(
            "gpt-5.3-codex-spark",
            "GPT-5.3-Codex-Spark",
            "Ultra-fast lightweight coding",
            XHIGH_LADDER,
            vec![service_tier()],
        ),
    ]
}
