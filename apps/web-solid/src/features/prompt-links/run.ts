import type { Loadable, Model } from "@/features/composer/catalog";

export interface Run { agent: string; model: string | null }
/** `agent` stays the linked one when only its model is missing. */
export interface SettledRun { agent?: string; model?: string; missing: boolean }

/** The first of `runs` this computer offers, or null while its lists load. Mirrors crates/ui/src/pickers/linked_run.rs. */
export function settleRun(
  runs: Run[],
  offered: string[],
  models: (agent: string) => Loadable<Model[]>,
  find: (agent: string, models: Model[], id: string) => string | undefined,
): SettledRun | null {
  const here = runs.filter(run => offered.includes(run.agent));
  if (!here.length) return { missing: true };
  for (const run of here) {
    if (!run.model) return { agent: run.agent, missing: false };
    const list = models(run.agent);
    if (list.status === "loading") return null;
    if (list.status === "error") continue;
    const wanted = run.model;
    const model = wanted.endsWith("/") ? list.value.find(row => row.id.startsWith(wanted))?.id : find(run.agent, list.value, wanted);
    if (model) return { agent: run.agent, model, missing: false };
  }
  return { agent: here[0]!.agent, missing: true };
}
