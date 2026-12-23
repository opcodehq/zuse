// The runs of one automation, newest first.
import { selectChat } from "@/features/sidebar/actions";
import { SettingsDialog } from "@/features/settings/widgets";
import { describeTriggers } from "@/features/interns/automations-model";
import { Button, toast } from "@/ui/primitives";
import { createEffect, createSignal, For, Show } from "solid-js";
import { runTime, runTone, sourceLabel, type Automation, type Run } from "./model";
import { automationCall, failure, readRuns } from "./store";

export function History(props: { automation: Automation; running: boolean; onRun: () => void; onClose: () => void }) {
  const [runs, setRuns] = createSignal<Run[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const load = (id: string) => readRuns(id).then(rows => { setRuns(rows); setError(null); }, problem => { setError(failure(problem)); });
  createEffect(() => [props.automation.id, props.running] as const, ([id]) => {
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    const again = async () => { await load(id); if (live) timer = setTimeout(() => void again(), 3000); };
    void again();
    return () => { live = false; clearTimeout(timer); };
  });
  const cancel = (run: Run) => automationCall("cancel", { runId: run.id, automationId: props.automation.id }).then(() => load(props.automation.id), problem => { toast(`Could not cancel the run. ${failure(problem)}`, "danger"); });
  const open = (run: Run) => { props.onClose(); selectChat(run.chatId); };
  return (
    <SettingsDialog open onClose={props.onClose} wide title={props.automation.config.name} description={describeTriggers(props.automation.config.triggers)}
      footer={<><Button onClick={props.onClose}>Close</Button><Button icon="action-play" disabled={props.running || !props.automation.config.enabled} onClick={props.onRun}>Run now</Button></>}>
      <div class="am-runs">
        <Show when={error()}>{text => <p class="am-error">Couldn’t load runs. {text()}</p>}</Show>
        <Show when={runs()} fallback={<Show when={!error()}><div class="st-skeleton am-skeleton" /></Show>}>
          {rows => (
            <For each={rows()} fallback={<p class="am-none">No runs yet.</p>}>
              {run => (
                <div class="am-run">
                  <div class="am-run-line">
                    <span class="st-dot" data-tone={runTone(run.status)} />
                    <span class="am-row-text">
                      <span>{run.status[0]!.toUpperCase() + run.status.slice(1)}<span class="am-muted"> · {sourceLabel(run.source)}</span></span>
                      <small>{runTime(run)}</small>
                    </span>
                    <Show when={run.status === "queued" || run.status === "running"}><Button size="sm" variant="ghost" onClick={() => void cancel(run)}>Cancel</Button></Show>
                    <Show when={run.chatId && run.startedAt}><Button size="sm" variant="ghost" onClick={() => open(run)}>Open</Button></Show>
                  </div>
                  <Show when={run.error || run.output?.trim()}>{text => <p class="am-run-note" data-danger={run.error ? "true" : undefined}>{text()}</p>}</Show>
                </div>
              )}
            </For>
          )}
        </Show>
      </div>
    </SettingsDialog>
  );
}
