// Search index and matcher for web Settings.
// Keeps every visible settings section and its individual controls searchable
// from the search bar at the top of Settings.
import type { SectionId } from "./Settings";

export interface SettingSearchEntry {
  section: SectionId;
  group: string;
  title: string;
  description: string;
  keywords: readonly string[];
}

export interface SettingSearchHit {
  entry: SettingSearchEntry;
  score: number;
}

export interface SettingSearchGroup {
  section: SectionId;
  label: string;
  hits: SettingSearchHit[];
}

export const SETTING_SEARCH_ENTRIES: readonly SettingSearchEntry[] = [
  // ---- General ----
  {
    section: "general",
    group: "Appearance",
    title: "Theme",
    description: "Choose Light, Dark, or follow your system theme.",
    keywords: ["light", "dark", "system", "color", "mode"],
  },
  {
    section: "general",
    group: "Composer",
    title: "Enter key behavior",
    description: "Choose whether Enter sends messages or inserts a new line.",
    keywords: ["enter", "submit", "send", "newline", "composer", "keyboard"],
  },
  {
    section: "general",
    group: "Composer",
    title: "Check spelling",
    description: "Let your browser underline misspelled words in your message.",
    keywords: ["spellcheck", "spelling", "typo", "dictionary"],
  },
  {
    section: "general",
    group: "Notifications",
    title: "Provider update notifications",
    description: "Show a notice when an installed coding agent CLI has an update.",
    keywords: ["updates", "cli", "providers", "agents", "banner"],
  },
  {
    section: "general",
    group: "Notifications",
    title: "Agent completion sound",
    description: "Play a short sound and choose a preset when an agent finishes.",
    keywords: ["sound", "audio", "chime", "bell", "preset", "done"],
  },
  {
    section: "general",
    group: "Thread naming",
    title: "Title model",
    description: "Choose which agent and model automatically name new threads.",
    keywords: ["title", "auto-title", "naming", "thread", "conversation"],
  },
  {
    section: "general",
    group: "Worktrees",
    title: "Worktree location",
    description: "Choose where Zuse creates Git worktrees on this computer.",
    keywords: ["git", "worktree", "folder", "directory", "path", "custom"],
  },
  {
    section: "general",
    group: "Sleep",
    title: "Keep this computer awake",
    description: "Stop this computer from sleeping while a chat works.",
    keywords: ["sleep", "battery", "power", "lid", "suspend"],
  },
  {
    section: "general",
    group: "Long chats",
    title: "Compact long Claude chats",
    description: "Compact a long chat around the time its prompt cache expires.",
    keywords: ["compact", "context", "summary", "cache", "idle", "tokens"],
  },
  {
    section: "general",
    group: "Usage limits",
    title: "Auto-resume after usage limits",
    description: "Automatically resume interrupted chats when a provider's usage limit resets.",
    keywords: ["resume", "rate limit", "quota", "reset", "claude", "codex"],
  },
  {
    section: "general",
    group: "Account",
    title: "Account & sign in",
    description: "Sign in to sync your Zuse account, cloud workspaces, and plugins.",
    keywords: ["login", "sign in", "sign out", "sync", "profile"],
  },
  {
    section: "general",
    group: "Privacy",
    title: "Usage analytics",
    description: "Control sharing of pseudonymous browser and engine usage analytics.",
    keywords: ["telemetry", "analytics", "privacy", "tracking", "opt-out"],
  },
  {
    section: "general",
    group: "About Zuse",
    title: "App updates & version",
    description: "Check the installed version and look for newer Zuse updates.",
    keywords: ["version", "update", "about", "release"],
  },
  {
    section: "general",
    group: "Help",
    title: "Tour",
    description: "Replay the quick walkthrough of Zuse's interface.",
    keywords: ["onboarding", "walkthrough", "guide", "help"],
  },
  // ---- Appearance ----
  {
    section: "appearance",
    group: "Appearance",
    title: "Theme & color scheme",
    description: "Follow your system appearance or pin a light or dark color scheme.",
    keywords: ["dark", "light", "system", "colors", "palette", "fonts"],
  },
  {
    section: "appearance",
    group: "Interns",
    title: "Character style",
    description: "Draw Intern characters flat, or shaded in 3D.",
    keywords: ["mascot", "intern", "avatar", "3d", "flat"],
  },
  {
    section: "appearance",
    group: "Motion",
    title: "Reduce motion",
    description: "Minimize transitions and animations in the interface.",
    keywords: ["accessibility", "animations", "motion", "transitions"],
  },
  // ---- Notifications ----
  {
    section: "notifications",
    group: "Desktop",
    title: "Desktop notifications",
    description: "Show system banners when a run finishes, fails, or needs your input.",
    keywords: ["alerts", "banners", "browser", "push", "background"],
  },
  {
    section: "notifications",
    group: "Sounds",
    title: "Session sounds",
    description: "Play audio alerts when tasks complete, require input, or encounter errors.",
    keywords: ["audio", "sound", "chime", "completed", "input", "error"],
  },
  // ---- Providers ----
  {
    section: "providers",
    group: "Agent providers",
    title: "Providers & installed agents",
    description: "Enable coding agents, verify sign-in and versions, manage updates, and configure ACP agents.",
    keywords: ["harnesses", "claude", "codex", "gemini", "opencode", "acp", "cli", "proxy", "accounts"],
  },
  // ---- Defaults ----
  {
    section: "defaults",
    group: "Chat defaults",
    title: "Default model",
    description: "Choose the default provider and model for new chats.",
    keywords: ["model", "provider", "new chat", "default"],
  },
  {
    section: "defaults",
    group: "Chat defaults",
    title: "Default permission mode",
    description: "Choose how new chats handle tool calls and approvals by default.",
    keywords: ["permissions", "approval", "auto-approve", "tools", "safety", "sandbox"],
  },
  // ---- Plugins ----
  {
    section: "plugins",
    group: "Plugins",
    title: "Plugins & MCP",
    description: "Manage plugins and shared MCP tools available to your agents.",
    keywords: ["mcp", "tools", "integrations", "extensions", "servers"],
  },
  // ---- Devices ----
  {
    section: "devices",
    group: "Remote access",
    title: "Remote access & your computers",
    description: "Connect and manage paired computers you can access from this browser or phone.",
    keywords: ["remote", "pair", "pairing", "computers", "devices", "phone", "tailscale"],
  },
  // ---- Cloud ----
  {
    section: "cloud",
    group: "Cloud",
    title: "Cloud workspaces & cloud chats",
    description: "Run agents on cloud computers that keep working after you close the browser.",
    keywords: ["cloud", "workspaces", "vm", "remote", "repositories"],
  },
  // ---- Voice ----
  {
    section: "voice",
    group: "Dictation",
    title: "Transcribe with",
    description: "Choose who turns your voice into text.",
    keywords: ["voice", "dictation", "microphone", "speech", "transcribe", "audio", "offline", "codex"],
  },
  {
    section: "voice",
    group: "Dictation",
    title: "Your words",
    description: "Names and terms dictation should get right.",
    keywords: ["voice", "dictation", "dictionary", "vocabulary", "words", "names", "spelling", "custom"],
  },
  // ---- Shortcuts ----
  {
    section: "shortcuts",
    group: "Shortcuts",
    title: "Keyboard shortcuts",
    description: "View keyboard shortcuts for navigation, sessions, and settings.",
    keywords: ["keybindings", "hotkeys", "keymap", "cmd", "ctrl", "keys"],
  },
  // ---- Experimental ----
  {
    section: "experimental",
    group: "Agents",
    title: "Interns",
    description: "Coordinate work across multiple threads with experimental Interns.",
    keywords: ["beta", "labs", "flags", "experimental", "multi-thread", "coordinator"],
  },
  {
    section: "experimental",
    group: "Agents",
    title: "Lead",
    description: "One chat that answers your other chats when they stop.",
    keywords: ["beta", "labs", "flags", "experimental", "auto", "reply", "interns"],
  },
  // ---- Archived ----
  {
    section: "archived",
    group: "Archive",
    title: "Archived chats",
    description: "Browse, search, and restore saved chats or cloud archives.",
    keywords: ["archive", "history", "saved", "restore", "chats"],
  },
  // ---- Hosted workspace & cloud sections ----
  {
    section: "workspace",
    group: "Workspace",
    title: "Workspace members & settings",
    description: "Manage workspace name, members, roles, and invitations.",
    keywords: ["team", "members", "roles", "invite", "org", "organization"],
  },
  {
    section: "billing",
    group: "Workspace",
    title: "Billing, plan & credits",
    description: "View your plan, balance, usage, invoices, and payment settings.",
    keywords: ["plan", "subscription", "credits", "invoices", "payment", "usage", "overage"],
  },
  {
    section: "slack",
    group: "Workspace",
    title: "Slack integration",
    description: "Connect Slack to talk to agents and Interns from your channels.",
    keywords: ["slack", "chat", "bot", "channels", "integration"],
  },
  {
    section: "machine",
    group: "Cloud",
    title: "Base computer image",
    description: "Customize the base cloud machine image, packages, tools, and instructions.",
    keywords: ["machine", "image", "packages", "base", "tools", "docker"],
  },
  {
    section: "subscriptions",
    group: "Cloud",
    title: "AI subscriptions & agent accounts",
    description: "Connect your AI subscriptions and API keys for cloud chats.",
    keywords: ["api key", "subscription", "claude", "codex", "gemini", "openai", "anthropic", "providers"],
  },
  {
    section: "environments",
    group: "Cloud",
    title: "Environments & secrets",
    description: "Configure repository setup commands, services, and environment secrets.",
    keywords: ["env", "secrets", "variables", "setup", "services", "repositories"],
  },
];

function scoreEntry(
  entry: SettingSearchEntry,
  sectionLabel: string,
  fullQuery: string,
  tokens: string[],
): number | null {
  const title = entry.title.toLowerCase();
  const section = sectionLabel.toLowerCase();
  const group = entry.group.toLowerCase();
  const description = entry.description.toLowerCase();

  let score = 0;
  if (title === fullQuery) score += 1000;
  else if (title.startsWith(fullQuery)) score += 500;
  else if (title.includes(fullQuery)) score += 300;

  if (section === fullQuery) score += 450;
  else if (section.startsWith(fullQuery)) score += 220;

  const titleWords = title.split(/[^a-z0-9]+/).filter(Boolean);
  for (const token of tokens) {
    let best = 0;
    if (titleWords.some((word) => word.startsWith(token))) best = Math.max(best, 60);
    else if (title.includes(token)) best = Math.max(best, 40);
    if (section.includes(token)) best = Math.max(best, 35);
    for (const kw of entry.keywords) {
      const lower = kw.toLowerCase();
      if (lower === token) best = Math.max(best, 38);
      else if (lower.startsWith(token)) best = Math.max(best, 30);
      else if (lower.includes(token)) best = Math.max(best, 20);
    }
    if (group.includes(token)) best = Math.max(best, 15);
    if (description.includes(token)) best = Math.max(best, 10);
    if (best === 0) return null;
    score += best;
  }
  return score;
}

/**
 * Search visible settings entries matching `query`, grouped by section in
 * descending relevance order.
 */
export function searchSettings(
  query: string,
  visibleSections: ReadonlyMap<SectionId, string>,
): SettingSearchGroup[] {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return [];
  const tokens = trimmed.split(/\s+/).filter(Boolean);
  const hits: SettingSearchHit[] = [];

  for (const entry of SETTING_SEARCH_ENTRIES) {
    const sectionLabel = visibleSections.get(entry.section);
    if (!sectionLabel) continue;
    const score = scoreEntry(entry, sectionLabel, trimmed, tokens);
    if (score !== null) {
      hits.push({ entry, score });
    }
  }

  hits.sort((a, b) => b.score - a.score);

  const groups: SettingSearchGroup[] = [];
  for (const hit of hits) {
    const existing = groups.find((g) => g.section === hit.entry.section);
    if (existing) {
      existing.hits.push(hit);
    } else {
      groups.push({
        section: hit.entry.section,
        label: visibleSections.get(hit.entry.section) ?? hit.entry.section,
        hits: [hit],
      });
    }
  }
  return groups;
}
