import type { Lead, LeadMode } from "@/core/lead-types";

export const MODES: { value: LeadMode; label: string; note: string; icon: string }[] = [
  { value: "ask", label: "Ask first", note: "You send every reply", icon: "status-question" },
  { value: "auto", label: "Auto", note: "Asks only when unsure", icon: "magic-stick-3" },
  { value: "off", label: "Off", note: "Leaves your chats alone", icon: "moon" },
];
export const modeLabel = (mode: LeadMode) => MODES.find(m => m.value === mode)!.label;
/** Longest waiting first, so nothing sinks to the bottom. */
export const waitingCases = (lead: Lead | undefined) => [...(lead?.cases ?? [])].sort((a, b) => a.stoppedAt - b.stoppedAt);
