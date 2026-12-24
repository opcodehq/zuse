import type { Sandbox } from "./catalog";

export interface CommandSandboxStatus {
  enabled: boolean;
  /** Why this computer cannot sandbox commands. */
  unavailable?: "landlock" | "refused" | "system";
  /** An Intern runs the chat asked about, so its commands have no sandbox. */
  intern?: boolean;
}

/** crates/protocol/src/command_sandbox.rs access_description. Undefined keeps the level's ordinary line. */
export function describeAccess(level: Sandbox, harness: string | undefined, status: CommandSandboxStatus | undefined): string | undefined {
  // Codex brings its own sandbox, set by the same access level.
  const codex = harness === "codex";
  if (!codex && (harness !== "zuse" || !status)) return undefined;
  if (level === "danger-full-access") return "No approvals and no sandbox.";
  if (level === "auto") return codex ? "Reviews actions in a sandbox." : undefined;
  if (!codex && status) {
    if (status.intern) return "Interns run without a sandbox.";
    if (status.unavailable) return "No sandbox on this computer.";
    if (!status.enabled) return "The sandbox is off.";
  }
  return "Commands run in a sandbox.";
}
