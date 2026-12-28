// Which mood an Intern's mascot shows, from statuses the client already derived.
// Mirrors mood_of in crates/ui/src/shell/intern_avatar.rs; see there for the order.
import type { Intern } from "@/core/intern-types";
import type { Indicator } from "@/features/sidebar/model";
import type { Mood } from "./mascot-motion";

/**
 * `coordinator` is undefined while its chat isn't synced; statuses arrive staleness-gated.
 * There is no loading mood: nothing marks an Intern as starting, and a thread's "Starting"
 * label only means no data has arrived yet, which a stuck thread looks the same as.
 */
export function moodFor(intern: Intern, homeOnline: boolean, coordinator: Indicator | undefined, workers: Indicator[]): Mood {
  if (intern.status !== "active") return "resting";
  if (!homeOnline) return "offline";
  const asks = intern.decisions.some(d => d.answer === null)
    || intern.issues.some(issue => issue.details.status === "needsYou")
    || coordinator === "awaitingInput"
    || workers.includes("awaitingInput");
  if (asks) return "needsYou";
  if (coordinator === "errored") return "blocked";
  if (coordinator === "working") return "working";
  if (workers.includes("working")) return "delegating";
  if (coordinator === "completed") return "done";
  // Nothing runs, or nothing is known to: asleep, so the list tells at a glance who is working.
  return "resting";
}
