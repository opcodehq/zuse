import type { Sandbox } from "./catalog";

export interface CommandSandboxStatus {
  enabled: boolean;
  /** Why this computer cannot sandbox commands. */
  unavailable?: string;
  /** Older chats changed and nobody was told yet. */
  introduce?: boolean;
}

/** crates/protocol/src/command_sandbox.rs access_description. Undefined keeps the level's ordinary line. */
export function describeAccess(level: Sandbox, harness: string | undefined, status: CommandSandboxStatus | undefined): string | undefined {
  if (level === "danger-full-access") return "No approvals, no sandbox.";
  // Codex brings its own sandbox, set by the same access level.
  let sandboxed = harness === "codex";
  if (harness === "zuse") {
    if (!status) return undefined;
    if (status.unavailable) return "Asks first. Sandbox unavailable.";
    if (!status.enabled) return "Asks first. Sandbox is off.";
    sandboxed = true;
  }
  if (level === "auto") return sandboxed ? "Reviews actions. Sandboxed." : "Reviews actions. No sandbox.";
  return sandboxed ? "Asks first. Commands are sandboxed." : "Asks first. No sandbox.";
}
