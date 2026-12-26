// The sidebar's "Get started" checklist for the hosted web app
// (crates/ui/src/shell/setup_checklist.rs).
import { hostedBrowser } from "@/core/auth";
import { internsEnabled } from "@/core/experiments";
import { state } from "@/core/store";
import { navigate } from "@/core/view";
import { openNewIntern } from "@/features/interns/state";
import { draftCloudChat } from "@/features/composer/cloud";
import { owner, ownerKey, signedIn } from "@/features/plugins-cloud/account";
import { followChanges } from "@/features/plugins-cloud/changes";
import { loadMachine, machine, setupChatPrompt } from "@/features/plugins-cloud/cloud/machine";
import { onboardingFinished } from "@/features/plugins-cloud/cloud/onboarding";
import { cloud, loadRepositories, loadSubscription, loadWorkspaces } from "@/features/plugins-cloud/cloud/state";
import { plugins } from "@/features/plugins-cloud/plugins/state";
import { newChat } from "@/features/sidebar/actions";
import { canInvite, hasInvitedAnyone, loadTeam, team } from "@/features/team/state";
import { cloudInterns } from "@/features/interns/cloud";
import { Icon } from "@/ui/Icon";
import { Tooltip } from "@/ui/primitives";
import { createEffect, createMemo, createRoot, createSignal, createStore, For, Show } from "solid-js";
import "./checklist.css";
import {
  baseComputerBuilding,
  baseComputerConfigured,
  baseSetupTarget,
  choiceFor,
  deriveTasks,
  emptyStoredState,
  enrolls,
  hasActiveCloudChat,
  hasInstalledPlugin,
  inviteSignal,
  isCollapsedFor,
  parseStoredState,
  serializeStoredState,
  summarize,
  visible,
  withChoice,
  withToggledCollapse,
  workspaceKey,
  internSignal,
  type SetupTaskId,
  type StoredChecklistState,
} from "./model";

const STORAGE_KEY = "zuse.web.setupChecklist.v1";
const MACHINE_POLL_MS = 10_000;
const RING_RADIUS = 5.25;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

function readStored(): StoredChecklistState {
  try {
    return parseStoredState(localStorage.getItem(STORAGE_KEY));
  } catch {
    return emptyStoredState();
  }
}

const [stored, setStored] = createSignal<StoredChecklistState>(readStored());

function updateStored(change: (current: StoredChecklistState) => StoredChecklistState) {
  const next = change(stored());
  if (next === stored()) return;
  setStored(next);
  try {
    localStorage.setItem(STORAGE_KEY, serializeStoredState(next));
  } catch {
    // Private browsing can block storage; this tab still keeps the state.
  }
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", event => {
    if (event.key === null || event.key === STORAGE_KEY) setStored(readStored());
  });
}

// Track whether each workspace's initial repo & chat reads have settled so 15s polling never flickers
// the checklist and an established workspace is never enrolled while its projects are still loading.
const [settled, setSettled] = createStore({ key: "", repos: false, workspaces: false });
createRoot(() => {
  createEffect(
    () => [
      workspaceKey(owner()),
      cloud.repos.loaded && !cloud.repos.listing,
      cloud.workspaces.loaded && !cloud.workspaces.loading,
    ] as const,
    ([key, reposDone, workspacesDone]) => {
      const nextKey = key ?? "";
      setSettled(draft => {
        if (draft.key !== nextKey) {
          draft.key = nextKey;
          draft.repos = reposDone;
          draft.workspaces = workspacesDone;
          return;
        }
        if (reposDone) draft.repos = true;
        if (workspacesDone) draft.workspaces = true;
      });
    },
  );
});

function ProgressRing(props: { percent: number }) {
  const offset = () => RING_CIRCUMFERENCE * (1 - Math.min(100, Math.max(0, props.percent)) / 100);
  return (
    <svg class="sc-ring" viewBox="0 0 13 13" aria-hidden="true">
      <circle class="sc-ring-track" cx="6.5" cy="6.5" r={RING_RADIUS} />
      <circle
        class="sc-ring-arc"
        cx="6.5"
        cy="6.5"
        r={RING_RADIUS}
        stroke-dasharray={`${RING_CIRCUMFERENCE}`}
        stroke-dashoffset={`${offset()}`}
      />
    </svg>
  );
}

function runTask(id: SetupTaskId) {
  switch (id) {
    case "baseComputer": {
      const target = baseSetupTarget(cloud.repos.projects);
      if (target) draftCloudChat(setupChatPrompt(target.names), { projectId: target.projectId, setup: true });
      // A setup chat needs a repository: add one first.
      else navigate({ kind: "settings", section: "cloud" });
      return;
    }
    case "project":
      navigate({ kind: "settings", section: "cloud" });
      return;
    case "chat":
      newChat();
      return;
    case "intern":
      openNewIntern();
      return;
    case "invite":
      navigate({ kind: "settings", section: "workspace" });
      return;
    case "plugin":
      navigate({ kind: "plugins" });
      return;
  }
}

export function SetupChecklist() {
  const key = () => workspaceKey(owner());
  const listsReady = () => !!key() && settled.key === key() && settled.repos && settled.workspaces;
  const hasProject = () => cloud.repos.projects.length > 0;
  const hasChat = () => hasActiveCloudChat(cloud.workspaces.rows);
  const hasIntern = () => cloudInterns.rows.length > 0 || cloudInterns.computers.length > 0 || state.interns.length > 0;
  const baseComputer = () => baseComputerConfigured(machine.value, cloud.billing.subscribed);
  const choice = () => {
    const k = key();
    return k ? choiceFor(stored(), k) : null;
  };
  const collapsed = () => {
    const k = key();
    return k ? isCollapsedFor(stored(), k) : false;
  };

  const tasks = createMemo(() =>
    deriveTasks({
      hasProject: hasProject(),
      hasChat: hasChat(),
      baseComputer: baseComputer(),
      intern: internSignal(internsEnabled(), hasIntern()),
      invite: inviteSignal(canInvite(), hasInvitedAnyone()),
      plugin: hasInstalledPlugin(plugins.snapshot),
    }),
  );

  const enrollsNow = () => {
    const finished = onboardingFinished();
    // Do not falsely enroll an established workspace if its project list failed to load.
    if (cloud.repos.error && !hasProject() && !finished) return false;
    return enrolls(hasProject(), finished);
  };

  const shown = createMemo(
    () => hostedBrowser() && signedIn() && listsReady() && visible(choice(), enrollsNow(), tasks()),
  );
  const summary = createMemo(() => summarize(tasks()));

  // Load the stores this checklist reads when mounted in hosted mode.
  createEffect(
    () => [hostedBrowser(), signedIn(), ownerKey(owner())] as const,
    ([hosted, authed, identity]) => {
      if (!hosted || !authed || !identity) return;
      if (!cloud.repos.loaded && !cloud.repos.listing) void loadRepositories();
      if (!cloud.workspaces.loaded && !cloud.workspaces.loading) void loadWorkspaces();
      if (cloud.billing.subscribed === null && !cloud.billing.subscriptionLoading) void loadSubscription();
      if (!machine.loaded && !machine.loading) void loadMachine();
      if (owner()?.organizationId && !team.team && !team.teamLoading) void loadTeam();
    },
  );

  // Persist enrollment once the workspace's initial lists confirm it qualifies.
  createEffect(
    () => [hostedBrowser(), signedIn(), key(), listsReady(), choice(), enrollsNow()] as const,
    ([hosted, authed, k, ready, currentChoice, shouldEnroll]) => {
      if (!hosted || !authed || !k || !ready || currentChoice !== null || !shouldEnroll) return;
      updateStored(prev => withChoice(prev, k, "enrolled"));
    },
  );

  // Keep watching the base computer while its task is still open and not already being polled by machine.ts.
  createEffect(
    () => shown() && cloud.billing.subscribed === true && baseComputer() === false && !baseComputerBuilding(machine.value),
    watch => {
      if (!watch) return;
      return followChanges(["machine-image"], () => void loadMachine(), MACHINE_POLL_MS);
    },
  );

  const toggle = () => {
    const k = key();
    if (k) updateStored(prev => withToggledCollapse(prev, k));
  };

  const dismiss = () => {
    const k = key();
    if (k) updateStored(prev => withChoice(prev, k, "dismissed"));
  };

  return (
    <Show when={shown()}>
      <section class="sc" aria-label="Get started">
        <div class="sc-header">
          <Tooltip content={summary().progressLabel}>
            <button
              type="button"
              class="sc-toggle"
              aria-label={collapsed() ? "Show Get started" : "Fold Get started"}
              aria-expanded={collapsed() ? "false" : "true"}
              onClick={toggle}
            >
              <span class="sc-slot" aria-hidden="true">
                <ProgressRing percent={summary().ringPercent} />
              </span>
              <span class="sc-title">Get started</span>
              <span class="sc-count">{summary().countLabel}</span>
            </button>
          </Tooltip>
          <Tooltip content="Hide for this workspace">
            <button type="button" class="sc-dismiss" aria-label="Hide Get started" onClick={dismiss}>
              <Icon name="close" size={9} />
            </button>
          </Tooltip>
        </div>
        <Show when={!collapsed()}>
          <div class="sc-list">
            <For each={summary().remaining}>
              {item => {
                const next = () => item.id === summary().nextId;
                return (
                  <Tooltip content={item.detail}>
                    <button
                      type="button"
                      class="sc-task"
                      data-next={next() ? "true" : undefined}
                      aria-label={item.label}
                      onClick={() => runTask(item.id)}
                    >
                      <span class="sc-slot" aria-hidden="true">
                        <span class="sc-circle" />
                      </span>
                      <span class="sc-label">{item.label}</span>
                    </button>
                  </Tooltip>
                );
              }}
            </For>
          </div>
        </Show>
      </section>
    </Show>
  );
}
