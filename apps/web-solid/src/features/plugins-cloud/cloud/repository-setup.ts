// A repository's setup state and the one step worth recommending (crates/viewport/src/cloud_repositories/repository_setup.rs).
export interface SetupStatus { kind: "none" | "preparing" | "ready" | "failed"; label: string; tone: "ok" | "warn" | "error" | "outline"; tip: string; action: "Set up with agent" | "Fix with agent" | "Edit setup"; agentFirst: boolean }
export function setupStatus(state: string): SetupStatus {
  switch (state) {
    case "preparing": return { kind: "preparing", label: "Setting up", tone: "warn", tip: "Your base computer is being built with this repository.", action: "Edit setup", agentFirst: false };
    case "ready": return { kind: "ready", label: "Ready", tone: "ok", tip: "On your base computer: chats start with it checked out and its tools installed.", action: "Edit setup", agentFirst: false };
    case "failed": return { kind: "failed", label: "Failed", tone: "error", tip: "The last base computer build failed. Ask the agent to fix the setup script.", action: "Fix with agent", agentFirst: true };
    default: return { kind: "none", label: "Not set up", tone: "outline", tip: "Not on your base computer yet. Chats still work, but install what this repository needs each time.", action: "Set up with agent", agentFirst: true };
  }
}

export interface NextStep { failed: boolean; title: string; reason: string; tip: string; action: string }
const fix = (name: string): NextStep => ({ failed: true, title: `Setup failed for ${name}`, reason: "Chats use the last working build.", tip: "Chats keep using your last working base computer. The agent can read the build log and fix the script.", action: "Fix with agent" });
/** `scriptEmpty` is null until the base computer's settings load. */
export function nextStep(scriptEmpty: boolean | null, imageFailed: boolean, failedRepository: string | null): NextStep | null {
  if (failedRepository) return fix(failedRepository);
  if (imageFailed) return fix("your base computer");
  return scriptEmpty ? { failed: false, title: "Your base computer isn’t set up", reason: "The agent can do it for you.", tip: "The agent reads your repositories, installs what they need (toolchains, package managers, dependencies) and proposes a script for you to review.", action: "Set up with agent" } : null;
}

/** Where GitHub lets someone change which repositories the app can see. */
export function manageAccessUrl(install: { installationId: number; accountLogin: string; accountType: string }): string {
  return install.accountType === "Organization" ? `https://github.com/organizations/${encodeURIComponent(install.accountLogin)}/settings/installations/${install.installationId}` : `https://github.com/settings/installations/${install.installationId}`;
}
