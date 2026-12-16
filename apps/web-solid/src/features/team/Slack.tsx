// Slack: the row in onboarding, and Settings → Slack.
import { Icon } from "@/ui/Icon";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { Connected, ErrorLine, ListRow, Note } from "@/features/plugins-cloud/cloud/OnboardingParts";
import { chooseSlackModel, chooseSlackProject, confirmSlack, connectSlack, disconnectSlack, loadSlack, slack, slackReady, type SlackConnection } from "./slack-state";
import { Action, ConfirmDialog, Group, PageTitle, Row } from "@/features/plugins-cloud/ui";

// Slack approval happens in another tab; look again on return.
function useSlack() {
  createEffect(() => slack.loaded, loaded => { if (!loaded) void loadSlack(); });
  const check = () => void loadSlack();
  window.addEventListener("focus", check);
  onCleanup(() => window.removeEventListener("focus", check));
}

export function SlackConnect() {
  useSlack();
  return (
    <>
      <ListRow
        mark={<span class="ob-mark"><Icon name="slack-mark" size={16} /></span>}
        title="Slack"
        sub={slack.pending.length ? `Confirm ${slack.pending[0]!.slackUserName ?? slack.pending[0]!.slackUserId} in ${slack.pending[0]!.teamName}` : slack.connections.length ? slack.connections.map(row => row.teamName).join(", ") : slack.notice ?? "Start cloud tasks from a channel"}
      >
        <Show
          when={slack.pending[0]}
          fallback={
            <Show when={!slack.connections.length} fallback={<Connected />}>
              <Show when={!slack.loaded || slackReady() || slack.busy} fallback={<span class="ob-row-meta">In Settings after setup</span>}>
                <button type="button" class="ob-secondary" disabled={!slackReady()} onClick={() => void connectSlack()}>{slack.busy === "connect" ? "Opening…" : "Connect"}</button>
              </Show>
            </Show>
          }
        >
          {pending => (
            <>
              <button type="button" class="ob-quiet" disabled={!!slack.busy} onClick={() => void confirmSlack(pending().pendingId, false)}>Decline</button>
              <button type="button" class="ob-secondary" disabled={!!slack.busy} onClick={() => void confirmSlack(pending().pendingId, true)}>Confirm</button>
            </>
          )}
        </Show>
      </ListRow>
    </>
  );
}

const projectName = (id: string) => slack.projects.find(project => project.projectId === id)?.displayName ?? "Repository unavailable";
const agentName = (id: string) => slack.agents.find(agent => agent.id === id)?.name ?? "Cloud agent";

export function SlackSettings() {
  useSlack();
  const [removing, setRemoving] = createSignal<SlackConnection | null>(null);
  return (
    <div class="pc-page">
      <PageTitle title="Slack" subtitle="Start cloud tasks from a mention or direct message and follow results in the thread." />
      <div class="pc-stack">
        <Show when={slack.pending.length}>
          <Group title="Confirm your account">
            <For each={slack.pending}>
              {row => (
                <Row
                  title={`Confirm ${row.slackUserName ?? row.slackUserId} in ${row.teamName}`}
                  description="Tasks from this Slack user will use this account's repositories and cloud usage."
                  action={<><Action disabled={!!slack.busy} onClick={() => void confirmSlack(row.pendingId, false)}>Decline</Action><Action primary disabled={!!slack.busy} onClick={() => void confirmSlack(row.pendingId, true)}>Confirm</Action></>}
                />
              )}
            </For>
          </Group>
        </Show>
        <Show when={slack.connections.length}>
          <Group title="Connected">
            <For each={slack.connections}>
              {row => <Row title={row.teamName} description={`${projectName(row.projectId)} · ${agentName(row.agent)}`} action={<Action disabled={!!slack.busy} onClick={() => setRemoving(row)}>Disconnect</Action>} />}
            </For>
          </Group>
        </Show>
        <Group title={slack.connections.length ? "Connect another Slack workspace" : "Connect Slack"} help="Each Slack member connects their own account. Existing threads keep their original account.">
          <Row
            title="Repository"
            description="New Slack threads use this repository."
            action={<select class="field pc-select" aria-label="Repository" disabled={!slack.projects.length} value={slack.projectId} onChange={event => chooseSlackProject(event.currentTarget.value)}><For each={slack.projects} fallback={<option value="">None ready</option>}>{project => <option value={project.projectId}>{project.displayName ?? project.projectId}</option>}</For></select>}
          />
          <Row
            title="Agent and model"
            description={slack.agents[0]?.name ?? "No agent available"}
            action={<select class="field pc-select" aria-label="Model" disabled={!slack.agents.length} value={slack.model} onChange={event => chooseSlackModel(event.currentTarget.value)}><For each={slack.agents[0]?.models ?? []}>{model => <option value={model.id}>{model.label}</option>}</For></select>}
          />
          <Row title="Connect Slack workspace" description={slack.notice ?? "Opens Slack in a new tab."} action={<Action primary busy={slack.busy === "connect"} disabled={!slackReady()} onClick={() => void connectSlack()}>Connect Slack</Action>} />
        </Group>
        <Show when={slack.loaded && !slack.busy && !slack.error}>
          <Show when={slack.available} fallback={<Note>Slack tasks are unavailable in this workspace.</Note>}>
            <Show when={!slack.projects.length}><Note>Build the base computer with a repository in Settings → Cloud before connecting.</Note></Show>
          </Show>
        </Show>
        <ErrorLine message={slack.error} />
      </div>
      <Show when={removing()}>
        {row => <ConfirmDialog title={`Disconnect ${row().teamName}?`} description="Mentions there stop starting tasks for you. Existing chats are kept." confirmLabel="Disconnect" onConfirm={() => { void disconnectSlack(row()); setRemoving(null); }} onCancel={() => setRemoving(null)} />}
      </Show>
    </div>
  );
}
