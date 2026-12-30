//! Search index and matcher for Settings.
//!
//! Every visible settings section and its individual preferences, groups and
//! common synonyms are indexed here so typing in the Settings search bar
//! surfaces matching controls grouped by section.

use crate::shell::SettingsSection;
use crate::state::CloudAccess;

/// One searchable setting or settings group belonging to a [`SettingsSection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingEntry {
    pub section: SettingsSection,
    pub group: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub keywords: &'static [&'static str],
}

/// A matched [`SettingEntry`] with its relevance score.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchHit {
    pub entry: &'static SettingEntry,
    pub score: u32,
}

/// Search hits grouped by their owning [`SettingsSection`], ordered by the
/// highest-scoring hit in each section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSectionGroup {
    pub section: SettingsSection,
    pub hits: Vec<SearchHit>,
}

/// All searchable settings across Zuse Desktop.
pub const ENTRIES: &[SettingEntry] = &[
    // ---- General ----
    SettingEntry {
        section: SettingsSection::General,
        group: "Appearance",
        title: "Theme",
        description: "Choose the app theme or follow your system setting.",
        keywords: &["light", "dark", "system", "color", "mode"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Composer",
        title: "Send messages with",
        description: "Choose whether Enter or Cmd+Enter sends messages from the composer.",
        keywords: &["enter", "submit", "newline", "composer", "keyboard"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Composer",
        title: "Stop agent with Escape",
        description: "Press Escape to interrupt an active agent turn.",
        keywords: &["esc", "cancel", "interrupt", "abort", "stop"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Composer",
        title: "Direct steer",
        description: "Send follow-up messages straight to a running agent instead of queueing.",
        keywords: &["steer", "queue", "follow-up", "interrupt", "composer"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Composer",
        title: "Check spelling",
        description: "Underline misspelled English words in your message.",
        keywords: &["spellcheck", "spelling", "typo", "dictionary", "words"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Composer",
        title: "Auto-correct",
        description: "Fix common English typos when you finish a word.",
        keywords: &["autocorrect", "spelling", "typo", "fix"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Composer",
        title: "Compact mode",
        description: "Use a denser layout for sidebar rows and lists.",
        keywords: &["density", "sidebar", "compact", "spacing"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Composer",
        title: "Compact model picker",
        description: "Keep the composer model picker compact.",
        keywords: &["model", "picker", "dropdown", "composer"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Composer",
        title: "Open pull requests in",
        description: "Choose whether pull request links open inside Zuse or in your browser.",
        keywords: &["pr", "github", "browser", "links"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "App",
        title: "Quit Zuse with",
        description: "Require holding or pressing Cmd+Q twice before quitting Zuse.",
        keywords: &["quit", "exit", "confirm", "cmd+q", "shortcut"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Notifications",
        title: "Agent completion sound",
        description: "Play a short sound and pick a preset when an agent finishes.",
        keywords: &["sound", "audio", "chime", "bell", "preset", "done"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Notifications",
        title: "Provider update notifications",
        description: "Show a notice when a newer version of an installed agent CLI is available.",
        keywords: &["updates", "cli", "providers", "agents", "banner"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Thread names",
        title: "Thread names",
        description: "Configure automatic naming for new chat threads.",
        keywords: &["title", "auto-title", "naming", "conversation", "chat"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Worktrees",
        title: "Custom worktree location",
        description: "Choose where Zuse creates Git worktrees for chats.",
        keywords: &["git", "worktree", "directory", "folder", "path", "checkout"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Sleep",
        title: "Keep this computer awake",
        description: "Stop this computer from sleeping while a chat works.",
        keywords: &["sleep", "battery", "power", "lid", "suspend"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Long chats",
        title: "Compact long Claude chats",
        description: "Compact a long chat around the time its prompt cache expires.",
        keywords: &["compact", "context", "summary", "cache", "idle", "tokens"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Usage limits",
        title: "Auto-resume after usage limits",
        description: "Continue paused chats when Claude Code or Codex limits reset.",
        keywords: &["rate limit", "retry", "claude", "codex", "reset"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Privacy",
        title: "Hide sensitive text",
        description: "Cover keys, passwords, email and IP addresses, and amounts of money on this screen.",
        keywords: &[
            "screen share",
            "sharing",
            "stream",
            "record",
            "demo",
            "presentation",
            "mask",
            "blur",
            "redact",
            "secrets",
            "credentials",
            "tokens",
            "costs",
        ],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Privacy",
        title: "Share usage analytics",
        description: "Share pseudonymous product usage. Prompts, code, paths, and credentials are excluded.",
        keywords: &["telemetry", "analytics", "privacy", "tracking", "opt-out"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "About Zuse",
        title: "Release channel & app updates",
        description: "Switch between release channels and check for a newer version of Zuse.",
        keywords: &["version", "update", "beta", "stable", "about", "changelog"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Tour",
        title: "Replay tour",
        description: "Walk through Zuse's interface and shortcuts again.",
        keywords: &["onboarding", "walkthrough", "guide", "help"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Import",
        title: "Import from Electron",
        description: "Bring over settings and data from an older Zuse installation.",
        keywords: &["migrate", "import", "legacy"],
    },
    SettingEntry {
        section: SettingsSection::General,
        group: "Import",
        title: "Import from T3 Code",
        description: "Bring over projects and threads from every connected computer.",
        keywords: &["migrate", "import", "t3", "threads"],
    },
    // ---- Appearance ----
    SettingEntry {
        section: SettingsSection::Appearance,
        group: "Mode",
        title: "Appearance mode & themes",
        description: "Switch between Light, Dark, and System modes, or pick and import community themes.",
        keywords: &[
            "theme",
            "dark",
            "light",
            "system",
            "palette",
            "colors",
            "community",
        ],
    },
    SettingEntry {
        section: SettingsSection::Appearance,
        group: "Surface",
        title: "Glass",
        description: "Adjust window translucency and glass surface styling.",
        keywords: &["blur", "translucency", "vibrancy", "acrylic", "window"],
    },
    SettingEntry {
        section: SettingsSection::Appearance,
        group: "Layout",
        title: "Conversation width",
        description: "Adjust the maximum reading width of chat transcripts.",
        keywords: &["width", "reading", "narrow", "wide", "layout", "transcript"],
    },
    SettingEntry {
        section: SettingsSection::Appearance,
        group: "Wallpaper",
        title: "New thread background & wallpaper",
        description: "Choose a wallpaper image, folder, framing, and background effect (dither, grain, vignette, scanlines).",
        keywords: &[
            "wallpaper",
            "background",
            "image",
            "dither",
            "grain",
            "vignette",
            "scanlines",
        ],
    },
    SettingEntry {
        section: SettingsSection::Appearance,
        group: "Interns",
        title: "Character style",
        description: "Draw Intern characters flat, or shaded in 3D.",
        keywords: &["mascot", "intern", "avatar", "3d", "flat"],
    },
    SettingEntry {
        section: SettingsSection::Appearance,
        group: "Motion",
        title: "Reduce motion",
        description: "Minimize UI transitions and animations.",
        keywords: &["accessibility", "animations", "motion", "transitions"],
    },
    SettingEntry {
        section: SettingsSection::Appearance,
        group: "Motion",
        title: "Pause animations in background",
        description: "Pause visual animations when Zuse is not the active window.",
        keywords: &["battery", "cpu", "gpu", "performance", "animations"],
    },
    // ---- Notifications ----
    SettingEntry {
        section: SettingsSection::Notifications,
        group: "Sounds",
        title: "Session sounds",
        description: "Play sounds for task completed, input required, and errors or disconnections.",
        keywords: &["audio", "sound", "chime", "completed", "input", "error"],
    },
    SettingEntry {
        section: SettingsSection::Notifications,
        group: "Desktop",
        title: "Desktop notifications",
        description: "Show system notifications when agents finish, need input, or hit errors.",
        keywords: &["alerts", "banners", "os", "push", "background"],
    },
    SettingEntry {
        section: SettingsSection::Notifications,
        group: "Desktop",
        title: "Only when in the background",
        description: "Suppress desktop notifications while Zuse is focused.",
        keywords: &["focus", "unfocused", "background", "quiet"],
    },
    SettingEntry {
        section: SettingsSection::Notifications,
        group: "Updates",
        title: "Agent updates",
        description: "Notify when updates are available for installed coding agents.",
        keywords: &["provider", "cli", "update", "version"],
    },
    // ---- Bedtime ----
    SettingEntry {
        section: SettingsSection::Bedtime,
        group: "Schedule",
        title: "Bedtime lock",
        description: "Lock Zuse at night so you get to sleep; it opens again on its own in the morning.",
        keywords: &[
            "sleep", "night", "lock", "schedule", "hours", "nights", "passcode", "pin",
        ],
    },
    SettingEntry {
        section: SettingsSection::Bedtime,
        group: "Security",
        title: "Bedtime passcode",
        description: "Set or change the passcode required to unlock Zuse during bedtime hours.",
        keywords: &["password", "pin", "unlock", "bedtime"],
    },
    // ---- Pull requests ----
    SettingEntry {
        section: SettingsSection::PullRequests,
        group: "Branches",
        title: "Branch prefix",
        description: "Prefix used when chats create new Git branches for pull requests.",
        keywords: &["git", "branch", "prefix", "naming", "pr"],
    },
    SettingEntry {
        section: SettingsSection::PullRequests,
        group: "After a pull request opens",
        title: "Auto-fix & check watching",
        description: "Watch CI checks on open pull requests and automatically fix failing builds.",
        keywords: &["ci", "checks", "autofix", "auto-fix", "pr", "github"],
    },
    SettingEntry {
        section: SettingsSection::PullRequests,
        group: "Zuse Review",
        title: "Zuse Review",
        description: "Run automated code reviews on pull requests with your local agents.",
        keywords: &["review", "code review", "pr", "diff"],
    },
    // ---- Voice ----
    SettingEntry {
        section: SettingsSection::Voice,
        group: "Voice",
        title: "Voice & dictation",
        description: "Choose who transcribes your voice, the microphone and the shortcut.",
        keywords: &[
            "microphone",
            "mic",
            "dictation",
            "speech",
            "audio",
            "transcribe",
            "offline",
            "codex",
        ],
    },
    SettingEntry {
        section: SettingsSection::Voice,
        group: "Voice",
        title: "Your words",
        description: "Names and terms dictation should get right.",
        keywords: &[
            "dictation",
            "dictionary",
            "vocabulary",
            "words",
            "names",
            "spelling",
        ],
    },
    // ---- Shortcuts ----
    SettingEntry {
        section: SettingsSection::Shortcuts,
        group: "Shortcuts",
        title: "Keyboard shortcuts",
        description: "View and customize keybindings for navigation, sessions, and the composer.",
        keywords: &["keybindings", "hotkeys", "keymap", "cmd", "ctrl", "keys"],
    },
    // ---- Files ----
    SettingEntry {
        section: SettingsSection::Files,
        group: "Editor",
        title: "Autosave & autosave delay",
        description: "Automatically save edited files after a configurable delay.",
        keywords: &["save", "editor", "delay", "milliseconds", "files"],
    },
    SettingEntry {
        section: SettingsSection::Files,
        group: "Editor",
        title: "Word wrap",
        description: "Wrap long lines inside the file editor and diff views.",
        keywords: &["wrap", "lines", "editor", "code"],
    },
    SettingEntry {
        section: SettingsSection::Files,
        group: "Editor",
        title: "Show hidden and ignored files",
        description: "Display dotfiles and gitignored entries in the file explorer.",
        keywords: &["dotfiles", "gitignore", "hidden", "explorer", "tree"],
    },
    // ---- Appshots ----
    SettingEntry {
        section: SettingsSection::Appshots,
        group: "Capture",
        title: "Appshots capture",
        description: "Configure window screenshot capture, capture sound, and destination folder.",
        keywords: &[
            "screenshot",
            "capture",
            "screen",
            "image",
            "sound",
            "folder",
        ],
    },
    // ---- Experimental ----
    SettingEntry {
        section: SettingsSection::Experimental,
        group: "Experimental",
        title: "Interns",
        description: "Show Interns in the sidebar to coordinate work across multiple threads.",
        keywords: &[
            "beta",
            "labs",
            "flags",
            "experimental",
            "multi-thread",
            "coordinator",
        ],
    },
    SettingEntry {
        section: SettingsSection::Experimental,
        group: "Experimental",
        title: "Lead",
        description: "One chat that answers your other chats when they stop.",
        keywords: &[
            "beta",
            "labs",
            "flags",
            "experimental",
            "auto",
            "reply",
            "interns",
        ],
    },
    SettingEntry {
        section: SettingsSection::Experimental,
        group: "Experimental",
        title: "Navigation rail",
        description: "Show an icon rail beside the sidebar for sections, settings, and account controls.",
        keywords: &[
            "beta",
            "labs",
            "flags",
            "experimental",
            "sidebar",
            "rail",
            "icon rail",
            "navigation",
        ],
    },
    // ---- Archived ----
    SettingEntry {
        section: SettingsSection::Archived,
        group: "Archive",
        title: "Archived chats",
        description: "Browse, search, restore, or permanently delete saved conversations and cloud archives.",
        keywords: &["archive", "history", "saved", "restore", "delete", "chats"],
    },
    // ---- Storage ----
    SettingEntry {
        section: SettingsSection::Storage,
        group: "Storage",
        title: "Storage used by Zuse",
        description: "See the disk space worktrees, archives and chats take, and remove large files.",
        keywords: &["disk", "space", "size", "clean", "free", "gb", "files"],
    },
    SettingEntry {
        section: SettingsSection::Storage,
        group: "Storage",
        title: "Remove large files from archived chats",
        description: "Clear large files automatically some days after a chat is archived.",
        keywords: &["archive", "cleanup", "automatic", "days", "age", "disk"],
    },
    // ---- Diagnostics ----
    SettingEntry {
        section: SettingsSection::Diagnostics,
        group: "Diagnostics",
        title: "Running now",
        description: "See the processor and memory use of agents, MCP servers, terminals and dev servers, and stop them.",
        keywords: &[
            "process",
            "cpu",
            "ram",
            "slow",
            "kill",
            "stop",
            "port",
            "task manager",
        ],
    },
    SettingEntry {
        section: SettingsSection::Diagnostics,
        group: "Diagnostics",
        title: "Checks",
        description: "Find what is wrong with this installation and how to fix it.",
        keywords: &["doctor", "health", "error", "problem", "failed", "support"],
    },
    SettingEntry {
        section: SettingsSection::Diagnostics,
        group: "Diagnostics",
        title: "Traces and metrics",
        description: "Send turn times, tool calls, tokens and cost to your own OpenTelemetry collector.",
        keywords: &[
            "otel",
            "otlp",
            "opentelemetry",
            "telemetry",
            "export",
            "monitoring",
            "cost",
        ],
    },
    // ---- Workspace ----
    SettingEntry {
        section: SettingsSection::Workspace,
        group: "Workspace",
        title: "Workspace general & members",
        description: "Manage workspace name, members, roles, and invitations.",
        keywords: &["team", "members", "roles", "invite", "org", "organization"],
    },
    // ---- Plugins ----
    SettingEntry {
        section: SettingsSection::Plugins,
        group: "Plugins & MCP",
        title: "Plugins & MCP servers",
        description: "Turn plugins and MCP servers on or off, or import servers already configured on this computer.",
        keywords: &[
            "mcp",
            "tools",
            "integrations",
            "import",
            "servers",
            "extensions",
        ],
    },
    // ---- Cloud agents ----
    SettingEntry {
        section: SettingsSection::CloudAgents,
        group: "Workspace",
        title: "Agent accounts",
        description: "Manage the subscriptions and API keys that cloud chats run on.",
        keywords: &[
            "api key",
            "subscription",
            "claude",
            "codex",
            "gemini",
            "openai",
            "anthropic",
        ],
    },
    // ---- Cloud repositories ----
    SettingEntry {
        section: SettingsSection::CloudRepositories,
        group: "Workspace",
        title: "GitHub & repositories",
        description: "Connect GitHub and choose which repositories cloud computers can check out.",
        keywords: &["github", "git", "repos", "checkout", "connect"],
    },
    // ---- Billing ----
    SettingEntry {
        section: SettingsSection::Billing,
        group: "Workspace",
        title: "Billing, plan & credits",
        description: "View your plan, balance, invoices, payment method, and monthly overage cap.",
        keywords: &[
            "plan",
            "subscription",
            "credits",
            "invoices",
            "payment",
            "overage",
            "cost",
        ],
    },
    // ---- Usage ----
    SettingEntry {
        section: SettingsSection::Usage,
        group: "Workspace",
        title: "Usage & tokens",
        description: "Track model token spend, provider plan limits, and cloud computer machine minutes.",
        keywords: &[
            "tokens",
            "spend",
            "cost",
            "limits",
            "minutes",
            "quota",
            "analytics",
        ],
    },
    // ---- Harnesses / Local agents ----
    SettingEntry {
        section: SettingsSection::Harnesses,
        group: "This computer",
        title: "Local agents & providers",
        description: "Verify installed coding agents, sign in to provider accounts, add custom ACP agents, and manage updates.",
        keywords: &[
            "providers",
            "harnesses",
            "claude",
            "codex",
            "gemini",
            "opencode",
            "acp",
            "cli",
            "accounts",
        ],
    },
    // ---- Defaults ----
    SettingEntry {
        section: SettingsSection::Defaults,
        group: "Chat defaults",
        title: "Default model",
        description: "Choose the default provider and model used when starting a new chat.",
        keywords: &["model", "provider", "new chat", "default"],
    },
    SettingEntry {
        section: SettingsSection::Defaults,
        group: "Chat defaults",
        title: "Default permission mode",
        description: "Choose how new chats handle tool calls and approvals by default.",
        keywords: &[
            "permissions",
            "approval",
            "auto-approve",
            "tools",
            "safety",
            "sandbox",
        ],
    },
    // ---- Devices / Remote access ----
    SettingEntry {
        section: SettingsSection::Devices,
        group: "This computer",
        title: "Remote access & paired devices",
        description: "Use this computer from your phone, a browser, or another computer over pairing or Tailscale.",
        keywords: &[
            "remote",
            "pair",
            "pairing",
            "phone",
            "mobile",
            "tailnet",
            "tailscale",
            "devices",
        ],
    },
    #[cfg(windows)]
    SettingEntry {
        section: SettingsSection::Devices,
        group: "Windows Subsystem for Linux",
        title: "Run in WSL",
        description: "Run agents, terminals and git inside a Linux distribution on this computer.",
        keywords: &["wsl", "wsl2", "linux", "ubuntu", "debian", "subsystem"],
    },
    #[cfg(windows)]
    SettingEntry {
        section: SettingsSection::Devices,
        group: "Windows Subsystem for Linux",
        title: "WSL only",
        description: "Run only in WSL, with nothing on Windows but the window.",
        keywords: &["wsl", "wsl2", "linux", "only", "windows", "restart"],
    },
    // ---- Cloud ----
    SettingEntry {
        section: SettingsSection::Cloud,
        group: "Cloud computer",
        title: "Cloud computer overview",
        description: "Run agents on cloud computers that keep working after you close Zuse.",
        keywords: &["cloud", "vm", "remote", "overview"],
    },
    // ---- Cloud environments ----
    SettingEntry {
        section: SettingsSection::CloudEnvironments,
        group: "Cloud computer",
        title: "Cloud environments & secrets",
        description: "Configure setup commands, services, and environment secrets per repository.",
        keywords: &[
            "env",
            "secrets",
            "variables",
            "setup",
            "services",
            "scripts",
        ],
    },
    // ---- Cloud machine ----
    SettingEntry {
        section: SettingsSection::CloudMachine,
        group: "Cloud computer",
        title: "Cloud machine image",
        description: "Customize the base machine image, tools, packages, and instructions every cloud task starts with.",
        keywords: &["image", "packages", "base", "tools", "docker", "machine"],
    },
    // ---- Cloud computers ----
    SettingEntry {
        section: SettingsSection::CloudComputers,
        group: "Cloud computer",
        title: "Your computers",
        description: "Allow cloud chats to run approved commands on your own connected computers.",
        keywords: &["local", "computers", "bridge", "hybrid", "machines"],
    },
];

/// Search visible settings entries matching `query`.
///
/// Every whitespace-separated token in `query` must match at least one field
/// (title, section label, group, description, or keyword). Results are ranked
/// by match quality and only include sections visible for `access`.
pub fn search(query: &str, access: CloudAccess) -> Vec<SearchHit> {
    let trimmed = query.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let mut hits = Vec::new();
    for entry in ENTRIES {
        if !entry.section.visible_in_nav(access) {
            continue;
        }
        if let Some(score) = score_entry(entry, &trimmed, &tokens) {
            hits.push(SearchHit { entry, score });
        }
    }
    hits.sort_by(|a, b| b.score.cmp(&a.score));
    hits
}

/// Group flat search hits by section, preserving each section's best-match
/// ordering.
pub fn group_hits(hits: Vec<SearchHit>) -> Vec<SearchSectionGroup> {
    let mut groups: Vec<SearchSectionGroup> = Vec::new();
    for hit in hits {
        if let Some(group) = groups.iter_mut().find(|g| g.section == hit.entry.section) {
            group.hits.push(hit);
        } else {
            groups.push(SearchSectionGroup {
                section: hit.entry.section,
                hits: vec![hit],
            });
        }
    }
    groups
}

fn score_entry(entry: &SettingEntry, full_query: &str, tokens: &[&str]) -> Option<u32> {
    let title = entry.title.to_ascii_lowercase();
    let section = entry.section.label().to_ascii_lowercase();
    let group = entry.group.to_ascii_lowercase();
    let description = entry.description.to_ascii_lowercase();

    let mut score = 0u32;
    if title == full_query {
        score += 1000;
    } else if title.starts_with(full_query) {
        score += 500;
    } else if title.contains(full_query) {
        score += 300;
    }
    if section == full_query {
        score += 450;
    } else if section.starts_with(full_query) {
        score += 220;
    }

    for token in tokens {
        let mut token_best = 0u32;
        if title
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with(token))
        {
            token_best = token_best.max(60);
        } else if title.contains(token) {
            token_best = token_best.max(40);
        }
        if section.contains(token) {
            token_best = token_best.max(35);
        }
        for kw in entry.keywords {
            let kw_lower = kw.to_ascii_lowercase();
            if kw_lower == *token {
                token_best = token_best.max(38);
            } else if kw_lower.starts_with(token) {
                token_best = token_best.max(30);
            } else if kw_lower.contains(token) {
                token_best = token_best.max(20);
            }
        }
        if group.contains(token) {
            token_best = token_best.max(15);
        }
        if description.contains(token) {
            token_best = token_best.max(10);
        }
        if token_best == 0 {
            return None;
        }
        score += token_best;
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_returns_no_hits() {
        assert!(search("", CloudAccess::SignedOut).is_empty());
        assert!(search("   ", CloudAccess::SignedOut).is_empty());
    }

    #[test]
    fn ranks_exact_title_above_description_matches() {
        let hits = search("word wrap", CloudAccess::SignedOut);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].entry.title, "Word wrap");
        assert_eq!(hits[0].entry.section, SettingsSection::Files);
    }

    #[test]
    fn matches_keywords_and_multi_word_queries() {
        let hits = search("dark mode", CloudAccess::SignedOut);
        assert!(
            hits.iter()
                .any(|h| h.entry.section == SettingsSection::Appearance)
        );
        assert!(
            hits.iter()
                .any(|h| h.entry.section == SettingsSection::General)
        );

        let hits = search("git worktree", CloudAccess::SignedOut);
        assert_eq!(hits[0].entry.title, "Custom worktree location");

        for query in ["screen share", "stream", "record", "hide", "mask"] {
            let hits = search(query, CloudAccess::SignedOut);
            assert_eq!(hits[0].entry.title, "Hide sensitive text", "{query}");
        }
    }

    #[test]
    fn respects_section_visibility() {
        let signed_out = search("billing", CloudAccess::SignedOut);
        assert!(
            signed_out
                .iter()
                .all(|h| h.entry.section != SettingsSection::Billing)
        );
    }

    #[test]
    fn groups_hits_by_section_in_best_match_order() {
        let hits = search("sound", CloudAccess::SignedOut);
        let groups = group_hits(hits);
        assert!(!groups.is_empty());
        let mut seen = std::collections::HashSet::new();
        for group in &groups {
            assert!(seen.insert(group.section.label()));
            assert!(!group.hits.is_empty());
        }
    }
}
