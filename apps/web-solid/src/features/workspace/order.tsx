// The order changed files are listed in: the engine's most important first, or by path.
import { setView, view } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { Menu } from "@/ui/primitives";
import { Show } from "solid-js";
import { arrangeFiles, type DiffOrder, type Ranks } from "./order-model";
export type { Ranks } from "./order-model";

const ORDERS: { value: DiffOrder; label: string }[] = [
  { value: "importance", label: "Most important first" },
  { value: "path", label: "By path" },
];

export const diffOrder = (): DiffOrder => (view.preferences.diffOrder === "path" ? "path" : "importance");

/** Files in the reader's order. Without ranks, from an older engine, that is the patch's own. */
export const arrange = <T,>(files: T[], pathOf: (file: T) => string, ranks: Ranks | undefined) => arrangeFiles(files, pathOf, ranks, diffOrder());

/** Generated files start folded, but only when they have been moved to the end. */
export function foldedFiles(ranks: Ranks | undefined): ReadonlySet<string> {
  if (diffOrder() === "path") return new Set();
  return new Set([...(ranks ?? [])].filter(([, rank]) => rank.collapsed).map(([path]) => path));
}

export function OrderMenu(props: { ranks: Ranks | undefined }) {
  const label = () => ORDERS.find((order) => order.value === diffOrder())!.label;
  return (
    <Show when={(props.ranks?.size ?? 0) > 1}>
      <Menu
        placement="bottom-end"
        trigger={(p) => (
          <button {...p} type="button" class="ws-select" aria-label={`Sort files: ${label()}`}>
            {label()}
            <Icon name="alt-arrow-down" size={12} class="ws-muted" />
          </button>
        )}
        items={ORDERS.map((order) => ({
          label: order.label,
          icon: order.value === diffOrder() ? "check" : undefined,
          onSelect: () => setView((draft) => { draft.preferences.diffOrder = order.value; }),
        }))}
      />
    </Show>
  );
}
