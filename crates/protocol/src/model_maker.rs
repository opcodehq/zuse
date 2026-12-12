//! Who makes a model, from its id and label. The picker groups and badges
//! models by maker, and the engine uses the same answer to prefer a user's
//! own sign-in over a credit-billed copy of that maker's models.

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ModelMaker {
    Claude,
    OpenAi,
    Grok,
    Gemini,
    DeepSeek,
    Kimi,
    Glm,
    Qwen,
    MiniMax,
    Other,
}

impl ModelMaker {
    pub fn of(id: &str, label: &str) -> Self {
        match id.split('/').take(2).collect::<Vec<_>>()[..] {
            ["local" | "cloud", "codex"] => return Self::OpenAi,
            ["local", "claude"] => return Self::Claude,
            ["local" | "cloud", "grok"] => return Self::Grok,
            _ => {}
        }
        let text = format!("{id} {label}").to_ascii_lowercase();
        let has = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
        if has(&["claude", "anthropic", "opus", "sonnet", "haiku"]) {
            Self::Claude
        } else if has(&["grok", "x-ai", "xai/"]) {
            Self::Grok
        } else if has(&["gemini", "gemma"]) {
            Self::Gemini
        } else if has(&["deepseek"]) {
            Self::DeepSeek
        } else if has(&["kimi", "moonshot"]) {
            Self::Kimi
        } else if has(&["glm", "zhipu", "z-ai"]) {
            Self::Glm
        } else if has(&["qwen", "qwq"]) {
            Self::Qwen
        } else if has(&["minimax"]) {
            Self::MiniMax
        } else if has(&["gpt", "codex", "openai"])
            || text
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| {
                    word.len() >= 2
                        && word.starts_with('o')
                        && word[1..].bytes().all(|b| b.is_ascii_digit())
                })
        {
            Self::OpenAi
        } else {
            Self::Other
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::OpenAi => "OpenAI",
            Self::Grok => "Grok",
            Self::Gemini => "Gemini",
            Self::DeepSeek => "DeepSeek",
            Self::Kimi => "Kimi",
            Self::Glm => "GLM",
            Self::Qwen => "Qwen",
            Self::MiniMax => "MiniMax",
            Self::Other => "Other models",
        }
    }

    /// The subscription a user can sign in with to run this maker's models
    /// on their own plan instead of credits.
    pub fn subscription(self) -> Option<&'static str> {
        match self {
            Self::Claude => Some("Claude Code"),
            Self::OpenAi => Some("Codex"),
            Self::Grok => Some("Grok"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ModelMaker::*;
    use super::*;

    #[test]
    fn makers_come_from_ids_and_labels() {
        for (id, label, maker) in [
            ("local/codex/gpt-6.1", "GPT-6.1", OpenAi),
            ("local/grok/grok-5", "Grok 5", Grok),
            ("claude-opus-5-5", "Opus 5.5", Claude),
            ("anthropic/claude-sonnet-5", "Claude Sonnet 5", Claude),
            ("managed/deepseek-v4.1", "DeepSeek V4.1", DeepSeek),
            ("managed/kimi-k3", "Kimi K3", Kimi),
            ("managed/glm-5.1", "GLM 5.1", Glm),
            ("qwen3-coder", "Qwen3 Coder", Qwen),
            ("minimax-m3", "MiniMax M3", MiniMax),
            ("gemini-3-pro", "Gemini 3 Pro", Gemini),
            ("o4-mini", "o4-mini", OpenAi),
            ("managed/luna", "Luna", Other),
        ] {
            assert_eq!(ModelMaker::of(id, label), maker, "{id}");
        }
    }

    #[test]
    fn only_subscription_makers_offer_a_sign_in() {
        assert_eq!(Claude.subscription(), Some("Claude Code"));
        assert_eq!(OpenAi.subscription(), Some("Codex"));
        assert_eq!(DeepSeek.subscription(), None);
    }
}
