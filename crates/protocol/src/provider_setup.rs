//! Portable agent installation guidance shared by native and browser settings.
use crate::HarnessId;
pub fn manual_command(id: HarnessId) -> Option<&'static str> {
    use HarnessId::*;
    Some(match id {
        ClaudeCode => "curl -fsSL https://claude.ai/install.sh | bash",
        Codex => "npm install -g @openai/codex",
        Cursor => "curl https://cursor.com/install -fsS | bash",
        Opencode => "npm install -g @opencode/cli",
        Pi => "npm install -g --ignore-scripts @earendil-works/pi-coding-agent",
        OhMyPi => "curl -fsSL https://omp.sh/install | sh",
        Grok => "npm install -g @xai-official/grok",
        Hermes => "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
        Devin => "curl -fsSL https://cli.devin.ai/install.sh | bash",
        Gemini => "npm install -g @google/gemini-cli",
        Muse => "curl -fsSL https://dev.meta.ai/install.sh | bash",
        Zuse | Kiro | Antigravity | ClaudeProxy | Mock | CustomAcp(_) => return None,
    })
}

/// What signs an agent in from a terminal.
pub fn login_command(harness: HarnessId) -> Option<&'static str> {
    Some(match harness {
        HarnessId::ClaudeCode => "claude /login",
        HarnessId::Codex => "codex login",
        HarnessId::Cursor => "cursor-agent login",
        HarnessId::Gemini => "gemini /auth",
        HarnessId::Grok => "grok login",
        HarnessId::Devin => "devin auth login",
        HarnessId::Opencode => "opencode auth login",
        HarnessId::Pi => "pi",
        HarnessId::OhMyPi => "omp login",
        HarnessId::Hermes => "hermes auth add",
        HarnessId::Kiro => "kiro-cli login",
        HarnessId::Muse => "muse login",
        _ => return None,
    })
}
