// The end of a finished turn: what it ran, how that ended, and the screenshots it took.
import { Icon } from "@/ui/Icon";
import { createMemo, For, Show } from "solid-js";
import { type EvidenceImage, type EvidenceRun, evidenceSummary, imageNames, lookupsNote, runNote, type TurnEvidence } from "./evidence-text";
import type { ToolItem, ToolPart } from "./model";
import { ImageThumb } from "./parts";
import { isOpen, toggleOpen } from "./resources";
import { type GroupContext, ToolRow } from "./ToolGroup";

/** The run as the tool call it came from, so it opens to its output the way that call does. */
const asTool = (run: EvidenceRun): ToolItem => ({
  key: run.id,
  kind: "call",
  part: {
    id: run.id, kind: "tool", call: { kind: "exec", command: run.command }, resolved: run.status !== "unfinished",
    isError: run.status === "failed", output: run.output, outputRef: run.outputRef, outputBytes: run.outputBytes,
  } as unknown as ToolPart,
});

export function Evidence(props: { evidence: TurnEvidence; device: string | null; ctx: GroupContext }) {
  const id = () => `${props.evidence.entryId}#evidence`;
  const summary = () => evidenceSummary(props.evidence);
  const rows = createMemo(() => props.evidence.runs.map((run) => ({ item: asTool(run), note: runNote(run) })));
  const lookups = () => props.evidence.lookups ?? 0;
  const failed = () => props.evidence.outcome === "testsFailed";
  const open = () => rows().length > 0 && isOpen(id());
  const images = () => props.evidence.images ?? [];
  return (
    <section class="t-evidence" aria-label="What this turn ran">
      <Show when={summary()}>
        {(text) => (
          <Show when={rows().length} fallback={<div class="tool-group-head"><span class="tool-group-title">{text()}</span></div>}>
            <button type="button" class="tool-group-head" aria-expanded={open() ? "true" : "false"} aria-controls={`${id()}-body`} onClick={() => toggleOpen(id())}>
              <Show when={failed() || props.evidence.outcome === "testsPassed"}>
                <Icon name={failed() ? "close-circle" : "check-circle"} size={14} class={["t-evidence-mark", { error: failed() }]} />
              </Show>
              <span class="tool-group-title">{text()}</span>
            </button>
          </Show>
        )}
      </Show>
      <Show when={open()}>
        <div id={`${id()}-body`} class="tool-chips" data-rail="true">
          <For keyed={false} each={rows()}>
            {(row, ix) => (
              <ToolRow groupId={id()} item={row().item} note={row().note} index={ix} last={ix === rows().length - 1} rail live={false} ctx={props.ctx} />
            )}
          </For>
        </div>
        <Show when={lookups()}><div class="t-evidence-more">{lookupsNote(lookups())}</div></Show>
      </Show>
      <Strip images={images()} device={props.device} />
    </section>
  );
}

function Strip(props: { images: readonly EvidenceImage[]; device: string | null }) {
  const names = createMemo(() => imageNames(props.images));
  return (
    <Show when={props.images.length}>
      <div class="t-evidence-images">
        <For keyed={false} each={props.images}>{(image, ix) => <ImageThumb path={image().path} name={names()[ix] ?? ""} device={props.device} />}</For>
      </div>
    </Show>
  );
}

/** The same place before the engine has answered: the screenshots so far, and the line's height when one is sure to come. */
export function EvidenceSoFar(props: { images: readonly EvidenceImage[]; expected: boolean; device: string | null }) {
  return (
    <Show when={props.expected || props.images.length}>
      <div class="t-evidence">
        <Show when={props.expected}><div class="t-evidence-hold" /></Show>
        <Strip images={props.images} device={props.device} />
      </div>
    </Show>
  );
}
