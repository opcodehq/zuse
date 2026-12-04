// "Get started": a flat sidebar section above the account controls. Completed steps leave the list.
import { narrowLayout, navigate, setSidebarVisible } from "@/core/view";
import { focusComposer } from "@/features/composer/drafts";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { createEffect, For, Show } from "solid-js";
import { openCloud } from "../index";
import { owner, ownerKey } from "../account";
import { activeSteps, checklistVisible, completed, dismissChecklist, remaining, type Step } from "./checklist";
import { cloud, loadBilling, loadRepositories } from "./state";

/** Environment progress shows on its step, so a build in flight never reads as "not started". */
function stepState(step: Step) {
  if (step.id !== "environment") return null;
  const state = cloud.image.value?.state;
  if (cloud.image.building || state === "building") return "busy";
  if (state === "failed" || state === "auth-broken") return "error";
  return null;
}

export function WorkspaceSetup() {
  // Keyed on the loaded flags: an account change resets the cloud store after this effect may have run.
  createEffect(() => [ownerKey(owner()), cloud.repos.loaded, cloud.billing.loaded] as const, ([key, repos, billing]) => {
    if (!key) return;
    if (!repos) void loadRepositories();
    if (!billing) void loadBilling();
  });
  const open = (step: Step) => {
    if (narrowLayout()) setSidebarVisible(false);
    if (step.id === "task") {
      navigate({ kind: "chat" });
      focusComposer();
    } else openCloud("setup");
  };
  return (
    <Show when={checklistVisible()}>
      <section class="sb-setup" aria-labelledby="sb-setup-title">
        <div class="sb-heading">
          <span class="sb-heading-label" id="sb-setup-title">Get started</span>
          <span class="sb-setup-count">{completed()} of {activeSteps().length}</span>
          <button type="button" class="sb-hbtn" aria-label="Dismiss setup" title="Dismiss" onClick={dismissChecklist}>
            <Icon name="close" size={12} />
          </button>
        </div>
        <ol class="sb-setup-steps">
          <For each={remaining()}>
            {(step, index) => (
              <li>
                <button type="button" class="sb-nav-row" data-step={step.id} data-current={index() === 0 ? "true" : undefined} data-state={stepState(step) ?? undefined} onClick={() => open(step)}>
                  <Show when={stepState(step) === "busy"} fallback={<span class="sb-setup-mark" aria-hidden="true" />}>
                    <GlyphSpinner box={14} cell={1.5} decorative />
                  </Show>
                  <span>{step.title}</span>
                </button>
              </li>
            )}
          </For>
        </ol>
      </section>
    </Show>
  );
}
