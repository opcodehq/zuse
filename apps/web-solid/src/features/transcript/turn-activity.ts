import type { SessionMessageEntry } from "@/core/protocol";
import type { ToolCall } from "./model";

export function isSubagentSpawn(call: ToolCall) {
  const name = call.kind === "unknown" ? call.name : call.kind === "mcp" ? call.tool : null;
  return name !== null && (name === "Agent" || name.startsWith("Agent: "));
}

export type ToolActivity = "command" | "read" | "search" | "edit" | "write" | "webSearch" | "fetch" | "other";

export function activityOf(call: ToolCall): ToolActivity {
  switch (call.kind) {
    case "exec": return "command";
    case "readFile": return "read";
    case "search": case "glob": return "search";
    case "editFile": case "applyPatch": return "edit";
    case "writeFile": return "write";
    case "webSearch": return "webSearch";
    case "webFetch": return "fetch";
    default: return "other";
  }
}

export const ACTIVITY_RUNNING: Record<Exclude<ToolActivity, "other">, string> = {
  command: "Running command…",
  read: "Reading files…",
  search: "Searching files…",
  edit: "Editing files…",
  write: "Writing files…",
  webSearch: "Searching the web…",
  fetch: "Fetching page…",
};

export type Activity = ToolActivity | "thinking" | "stream" | "build" | "delegate" | "wait";

export function zapperActivity(entry?: SessionMessageEntry): Activity {
  if (entry?.role !== "assistant" || entry.status !== "streaming") return "thinking";
  let passedTool = false;
  for (let i = entry.parts.length - 1; i >= 0; i--) {
    const part = entry.parts[i]!;
    if (passedTool && part.kind !== "tool") continue;
    if (part.kind === "text" && part.text.length) return "stream";
    if (part.kind === "reasoning") return "thinking";
    if (part.kind === "uiBlock" || part.kind === "visual") return "build";
    if (part.kind !== "tool") continue;
    passedTool = true;
    if (part.resolved) continue;
    const call = part.call as unknown as ToolCall;
    return isSubagentSpawn(call) ? "delegate" : activityOf(call);
  }
  return "thinking";
}

export function activityLabel(activity: Activity, waiting: number) {
  switch (activity) {
    case "thinking": return "Thinking";
    case "stream": return "Writing";
    case "build": return "Building";
    case "delegate": return "Delegating";
    case "wait": return waiting === 1 ? "Waiting for 1 agent" : `Waiting for ${waiting} agents`;
    case "other": return "Working";
    default: return ACTIVITY_RUNNING[activity].replace(/…$/, "");
  }
}
