// Browser workspace: a compact toolbar over tasks, repositories and usage. The composer is the primary surface.
import { createEffect, For, Match, Show, Switch } from "solid-js";
import { narrowLayout, navigate, setSidebarVisible, sidebarVisible, view } from "@/core/view";
import { GlyphSpinner } from "@/ui/loaders";
import { IconButton } from "@/ui/primitives";
import { owner, ownerKey, signedIn } from "../account";
import { Archives, archiveVisible } from "./Archives";
import { Hosting, Usage } from "./Billing";
import { checklistVisible, completed, steps, type Section } from "./checklist";
import { History } from "./History";
import { cloud, loadBilling, loadRepositories } from "./state";
import { hasTasks, WebTasks } from "./WebTasks";
import { WebRepositories } from "./WebRepositories";
import "./web-workspace.css";

const sections: { id: Section; label: string }[] = [
  { id: "chats", label: "Tasks" },
  { id: "projects", label: "Repositories" },
  { id: "usage", label: "Usage" },
];

/** The environment's real state, shown at the toolbar edge on every section. */
function environment(): { tone: "ok" | "busy" | "error" | "idle"; label: string } | null {
  if (!cloud.repos.loaded && !cloud.image.value) return null;
  const state = cloud.image.value?.state;
  if (cloud.image.building || state === "building") return { tone: "busy", label: "Preparing environment" };
  if (state === "failed" || state === "auth-broken") return { tone: "error", label: "Environment needs attention" };
  if (state === "ready") return { tone: "ok", label: "Environment ready" };
  if (state === "outdated") return { tone: "idle", label: "Environment out of date" };
  if (state === "not-built") return { tone: "idle", label: "No environment" };
  return null;
}

export function WebWorkspace() {
  const section = (): Section => (view.route.kind === "webWorkspace" ? view.route.section : view.route.kind === "newProject" ? "projects" : "chats");
  const open = (id: Section) => navigate({ kind: "webWorkspace", section: id });
  createEffect(() => ownerKey(owner()), () => open("chats"));
  // Keyed on the loaded flags too: an account change resets the cloud store after this effect may have run.
  createEffect(() => [ownerKey(owner()), cloud.billing.loaded, cloud.repos.loaded] as const, ([key, billing, repos]) => {
    if (!key) return;
    if (!billing) void loadBilling();
    if (!repos) void loadRepositories();
  });
  return (
    <div class="pc-root"><div class="pc-scroll">
      <Show when={!cloud.history.workspaceId} fallback={<History />}>
        <div class="web-workspace">
          <header class="ww-bar">
            <Show when={!sidebarVisible() || narrowLayout()}>
              <IconButton icon="split-columns" label="Show sidebar" size="sm" onClick={() => setSidebarVisible(true)} />
            </Show>
            <nav class="ww-nav" aria-label="Workspace">
              <For each={sections}>
                {item => <button type="button" data-section={item.id} aria-current={section() === item.id ? "page" : undefined} onClick={() => open(item.id)}>{item.label}</button>}
              </For>
            </nav>
            <Show when={narrowLayout() && checklistVisible()}>
              <button type="button" class="ww-setup" aria-label={`Setup checklist, ${completed()} of ${steps.length} done`} onClick={() => setSidebarVisible(true)}>
                Setup <span>{completed()}/{steps.length}</span>
              </button>
            </Show>
            <Show when={signedIn() ? environment() : null}>
              {env => (
                <button type="button" class="ww-env" data-tone={env().tone} title={env().label} onClick={() => open("projects")}>
                  <Show when={env().tone === "busy"} fallback={<span class="ww-dot" aria-hidden="true" />}>
                    <GlyphSpinner box={10} cell={1.25} decorative />
                  </Show>
                  <span class="ww-env-label">{env().label}</span>
                </button>
              )}
            </Show>
          </header>
          <div class="ww-content" data-section={section()} data-empty={section() === "chats" && !hasTasks() ? "true" : undefined}>
            <Show when={signedIn()}>
              <Switch>
                <Match when={section() === "chats"}>
                  <WebTasks />
                  <Show when={!owner()?.organizationId && cloud.workspaces.rows.some(archiveVisible)}><Archives /></Show>
                </Match>
                <Match when={section() === "projects"}><WebRepositories /></Match>
                <Match when={section() === "usage"}><div class="wr"><Hosting /><Usage /></div></Match>
              </Switch>
            </Show>
          </div>
        </div>
      </Show>
    </div></div>
  );
}
