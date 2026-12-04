// A compact checklist above the sidebar account controls. Completed steps leave the list.
import { createEffect, For, Show } from "solid-js";
import { narrowLayout, navigate, setSidebarVisible } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { owner, ownerKey } from "../account";
import { checklistVisible, completed, dismissChecklist, remaining, steps, type Step } from "./checklist";
import { cloud, loadRepositories } from "./state";

export function focusComposer() {
  requestAnimationFrame(() => {
    const input = document.querySelector<HTMLTextAreaElement>(".wt-input");
    input?.scrollIntoView({ behavior: "instant", block: "center" });
    input?.focus({ preventScroll: true });
  });
}

/** Environment progress is shown on its step, so a build in flight never reads as "not started". */
function stepState(step: Step) {
  if (step.id !== "environment") return null;
  const state = cloud.image.value?.state;
  if (cloud.image.building || state === "building") return "busy";
  if (state === "failed" || state === "auth-broken") return "error";
  return null;
}

export function WorkspaceSetup() {
  createEffect(() => [ownerKey(owner()), cloud.repos.loaded] as const, ([key, loaded]) => {
    if (key && !loaded) void loadRepositories();
  });
  const open = (step: Step) => {
    navigate({ kind: "webWorkspace", section: step.section });
    if (narrowLayout()) setSidebarVisible(false);
    if (step.id === "task") focusComposer();
  };
  return (
    <Show when={checklistVisible()}>
      <section class="ws-setup" aria-labelledby="ws-setup-title">
        <header class="ws-setup-head">
          <h2 id="ws-setup-title">Get started</h2>
          <span class="ws-setup-count">{completed()}/{steps.length}</span>
          <button type="button" class="ws-setup-dismiss" aria-label="Dismiss setup checklist" title="Dismiss" onClick={dismissChecklist}>
            <Icon name="close" size={12} />
          </button>
        </header>
        <div class="ws-setup-progress" role="progressbar" aria-label="Setup progress" aria-valuemin={0} aria-valuemax={steps.length} aria-valuenow={completed()}>
          <For each={steps}>{step => <span data-done={step.done() ? "true" : undefined} />}</For>
        </div>
        <ol class="ws-setup-steps">
          <For each={remaining()}>
            {(step, index) => (
              <li>
                <button type="button" data-step={step.id} data-current={index() === 0 ? "true" : undefined} data-state={stepState(step) ?? undefined} onClick={() => open(step)}>
                  <Show when={stepState(step) === "busy"} fallback={<span class="ws-setup-mark" aria-hidden="true" />}>
                    <GlyphSpinner box={12} cell={1.5} decorative />
                  </Show>
                  <span class="ws-setup-title">{step.title}</span>
                  <Show when={index() === 0}><Icon name="alt-arrow-right" size={12} /></Show>
                </button>
              </li>
            )}
          </For>
        </ol>
      </section>
    </Show>
  );
}
