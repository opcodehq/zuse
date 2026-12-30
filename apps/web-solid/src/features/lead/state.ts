import { leadEnabled, setLeadEnabled } from "@/core/experiments";
import { state } from "@/core/store";
import { navigate, view } from "@/core/view";
import type { Intern } from "@/core/intern-types";
import { LEAD_ID, type LeadCommand, type LeadMode } from "@/core/lead-types";
import { moodOf } from "@/features/interns/Avatar";
import type { Mood } from "@/features/interns/mascot-motion";
import { act, command, openIntern } from "@/features/interns/state";

const CAPABILITY = "lead-v1";
/** A computer with an older Zuse can't run one. */
export const leadOffered = () => !!state.devices[state.localDeviceId ?? ""]?.capabilities?.includes(CAPABILITY);
export const LEAD_FACE = { mascot: "hex", color: "violet" };
/** This computer's lead, once it was started. */
export const leadIntern = () => state.interns.find(z => z.lead && z.config.homeDeviceId === state.localDeviceId);
export function openLead() {
  const found = leadIntern();
  if (found) openIntern(found);
  else navigate({ kind: "lead" });
}
export const leadShown = () => (leadIntern() ? view.selectedChatId === leadIntern()!.coordinatorChatId : view.route.kind === "lead");
/** Asleep when it is off; its count says the rest. */
export const leadMood = (intern: Intern | undefined, at: number): Mood =>
  !intern?.lead ? "awake" : intern.lead.mode === "off" ? "resting" : moodOf(intern, at) === "working" ? "working" : "awake";
export const tell = (lead: LeadCommand) => act(LEAD_ID, { type: "lead", lead });
export async function startLead(mode: LeadMode) {
  if (!state.localDeviceId) return;
  try {
    const intern = await command(LEAD_ID, { type: "lead", lead: { kind: "setMode", mode } }, state.localDeviceId);
    if (!intern) return;
    await Promise.resolve();
    openIntern(intern);
  } catch { /* The page shows the shared command error. */ }
}
const setMode = (mode: LeadMode) => command(LEAD_ID, { type: "lead", lead: { kind: "setMode", mode } });
/** Settings → Experimental. Off stops the lead first: one that nobody can see must not keep answering. */
export async function switchLead(on: boolean) {
  const mode = leadIntern()?.lead?.mode;
  if (on) {
    setLeadEnabled(true);
    if (mode === "off") await setMode("ask");
  } else {
    if (leadEnabled() && mode && mode !== "off") await setMode("off");
    setLeadEnabled(false);
  }
}
