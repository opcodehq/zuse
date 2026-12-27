// The line under an Intern's name in the sidebar (crates/ui/src/shell/interns.rs).
import type { Intern } from "@/core/intern-types";
import { needsCount, needsLabel } from "./cloud-model";
import { moodLabel, type Mood } from "./mascot-motion";

const STATUS: Partial<Record<Intern["status"], string>> = { paused: "Paused", stopped: "Stopped", archived: "Archived" };
const NEWS: ReadonlySet<Mood> = new Set(["working", "delegating", "blocked", "offline"]);

/** Its status when it isn't active, then what waits for the person, then what it is doing. Null when nothing is new. */
export function rowNote(intern: Pick<Intern, "status" | "decisions" | "issues">, mood: Mood): string | null {
  const waiting = needsCount(intern);
  return STATUS[intern.status] ?? (waiting ? needsLabel(waiting) : NEWS.has(mood) ? moodLabel[mood] : null);
}
