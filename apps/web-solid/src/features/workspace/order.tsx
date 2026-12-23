// The order changed files are listed in: the engine's most important first, or by path.
import { setView, view } from "@/core/view";
import { IconButton } from "@/ui/primitives";
import { Show } from "solid-js";
import { arrangeFiles, type DiffOrder, type Ranks } from "./order-model";
export type { Ranks } from "./order-model";

export const diffOrder = (): DiffOrder => (view.preferences.diffOrder === "path" ? "path" : "importance");

/** Files in the reader's order. Without ranks, from an older engine, that is the patch's own. */
export const arrange = <T,>(files: T[], pathOf: (file: T) => string, ranks: Ranks | undefined) => arrangeFiles(files, pathOf, ranks, diffOrder());

/** Generated files start folded, but only when they have been moved to the end. */
export function foldedFiles(ranks: Ranks | undefined): ReadonlySet<string> {
  if (diffOrder() === "path") return new Set();
  return new Set([...(ranks ?? [])].filter(([, rank]) => rank.collapsed).map(([path]) => path));
}

/** Hidden without ranks, when path order is all there is. */
export function OrderToggle(props: { ranks: Ranks | undefined }) {
  const active = () => diffOrder() === "importance";
  return (
    <Show when={(props.ranks?.size ?? 0) > 1}>
      <IconButton
        icon="sort-vertical"
        label="Most important first"
        active={active()}
        aria-pressed={active() ? "true" : "false"}
        size="sm"
        iconSize={14}
        onClick={() => { const next = active() ? "path" : "importance"; setView((draft) => { draft.preferences.diffOrder = next; }); }}
      />
    </Show>
  );
}
