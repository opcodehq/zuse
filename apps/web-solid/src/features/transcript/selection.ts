/** Keep a contiguous window mounted so native selection can extend across virtual rows. */
export function selectionWindow(visible: number[], held: readonly number[] | null, count: number): number[] {
  if (!held?.length || !visible.length) return visible;
  const first = Math.max(0, Math.min(visible[0]!, ...held));
  const last = Math.min(count - 1, Math.max(visible[visible.length - 1]!, ...held));
  return Array.from({ length: Math.max(0, last - first + 1) }, (_, i) => first + i);
}

export function entryForNode(node: Node | null): HTMLElement | null {
  return (node instanceof Element ? node : node?.parentElement)?.closest<HTMLElement>("[data-entry]") ?? null;
}
