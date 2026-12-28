// What the administrator of the connected computer allows (crates/protocol/src/managed_policy.rs).
// The engine enforces it; this only lets controls say so before someone tries them.
import { createSignal } from "solid-js";

export type Capability = "remoteAccess" | "cloudComputers" | "sharing" | "pluginsAndMcp" | "automaticUpdates" | "usageData";
export type Access = "workspace-write" | "auto" | "danger-full-access";

export interface Rules {
  allowedAgents?: string[];
  allowedModels?: string[];
  maxAccess?: Access;
  blocked?: Capability[];
}

export interface ManagedPolicy {
  state: "applied" | "refused" | "none";
  source: string;
  organization?: string;
  rules: Rules;
  problems?: { rule?: string; message: string }[];
}

const NONE: ManagedPolicy = { state: "none", source: "", rules: {} };
const LEVELS: Access[] = ["workspace-write", "auto", "danger-full-access"];

const [managedPolicy, setPolicy] = createSignal<ManagedPolicy>(NONE);
export { managedPolicy };

/** An engine that knows no policies has none. */
export const setManagedPolicy = (policy: ManagedPolicy | null) => setPolicy(policy ?? NONE);

export const managedOff = (capability: Capability) => managedPolicy().rules.blocked?.includes(capability) ?? false;

export function agentAllowed(harness: string): boolean {
  const allowed = managedPolicy().rules.allowedAgents;
  const id = harness.startsWith("acp-") ? "custom" : harness === "cliproxyapi" ? "claude-code" : harness;
  return !allowed || allowed.includes(id);
}

/** `level`, or the highest one allowed when it is above that. */
export function clampAccess<T extends Access>(level: T): Access {
  const highest = managedPolicy().rules.maxAccess;
  return highest && LEVELS.indexOf(level) > LEVELS.indexOf(highest) ? highest : level;
}

export const accessAllowed = (level: Access) => clampAccess(level) === level;
