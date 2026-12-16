// Slack for the signed-in person: connect, confirm and disconnect (crates/viewport/src/slack_settings.rs).
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { bound, boundReply, errorText, owner, ownerKey, type Owner } from "@/features/plugins-cloud/account";
import { createEffect, createRoot, createStore } from "solid-js";

export interface SlackConnection { teamId: string; slackUserId: string; teamName: string; projectId: string; agent: string }
export interface SlackPending { pendingId: string; slackUserId: string; slackUserName?: string | null; teamName: string }
export interface SlackProject { projectId: string; displayName?: string; prepared?: boolean; state?: string; supportsSlack?: boolean }
export interface SlackAgent { id: string; name: string; defaultModel: string; models: { id: string; label: string }[] }
type Busy = "list" | "connect" | "confirm" | "disconnect";
const initial = () => ({
  loaded: false, busy: null as Busy | null, available: false,
  connections: [] as SlackConnection[], pending: [] as SlackPending[], projects: [] as SlackProject[], agents: [] as SlackAgent[],
  projectId: "", model: "", error: null as string | null, notice: null as string | null,
});
const [slack, setSlack] = createStore(initial());
export { slack };
let generation = 0;

createRoot(() => {
  createEffect(() => ownerKey(owner()), (key, previous) => {
    if (key === previous) return;
    generation++;
    setSlack(draft => { Object.assign(draft, initial()); });
  });
});
onConnected(() => { generation++; setSlack(draft => { draft.busy = null; }); });

const scope = (who: Owner) => (who.organizationId ? `organization:${who.organizationId}` : "personal");
export function slackLink(value: unknown): string | null {
  try {
    const url = new URL(String(value));
    return url.protocol === "https:" && !url.username && !url.password && url.pathname === "/slack/oauth/start" && !url.hash ? url.href : null;
  } catch { return null; }
}

async function call<T>(busy: Busy, method: string, params: Record<string, unknown>): Promise<{ value: T } | { error: string } | null> {
  const who = owner();
  if (!who || slack.busy) return null;
  const mine = generation;
  setSlack(draft => { draft.busy = busy; draft.error = null; });
  let result: { value: T } | { error: string };
  try {
    const reply = await rpc.call<unknown>(method, bound(who, { workspaceId: scope(who), ...params }));
    result = boundReply(reply, who) ? { value: reply.data as T } : { error: "Your workspace changed. Refresh Slack settings." };
  } catch (error) { result = { error: errorText(error) }; }
  if (mine !== generation) return null;
  setSlack(draft => { draft.busy = null; if ("error" in result) draft.error = result.error; });
  await Promise.resolve();
  return result;
}

interface SlackSettings { workspaceId?: string; executionAvailable?: boolean; connections?: SlackConnection[]; pending?: SlackPending[]; projects?: SlackProject[]; catalog?: { providers?: SlackAgent[] } }
export async function loadSlack() {
  const who = owner();
  const result = await call<SlackSettings>("list", M.SLACK_CONNECTIONS, {});
  if (!result || !who) return;
  setSlack(draft => {
    draft.loaded = true;
    if ("error" in result) return;
    const data = result.value;
    if (!data || !Array.isArray(data.connections) || (data.workspaceId && data.workspaceId !== scope(who))) { draft.error = "Slack settings returned an invalid response. Refresh to retry."; return; }
    draft.available = data.executionAvailable === true;
    draft.connections = data.connections;
    draft.pending = data.pending ?? [];
    draft.projects = (data.projects ?? []).filter(project => project.prepared === true && project.state === "ready" && project.supportsSlack === true);
    draft.agents = data.catalog?.providers ?? [];
    if (!draft.projects.some(project => project.projectId === draft.projectId)) draft.projectId = draft.projects[0]?.projectId ?? "";
    const agent = draft.agents[0];
    if (!agent?.models.some(model => model.id === draft.model)) draft.model = agent?.defaultModel || agent?.models[0]?.id || "";
  });
}
export const chooseSlackProject = (id: string) => setSlack(draft => { draft.projectId = id; });
export const chooseSlackModel = (id: string) => setSlack(draft => { draft.model = id; });
export const slackReady = () => slack.available && !slack.busy && !!slack.projectId && !!slack.model;

/** Opens Slack's approval page. The tab opens during the click, since one opened after the reply is blocked. */
export async function connectSlack() {
  const agent = slack.agents[0];
  if (!agent || !slackReady()) return;
  const tab = window.open("about:blank", "_blank");
  if (tab) tab.opener = null;
  const result = await call<{ url?: unknown }>("connect", M.SLACK_CONNECT, { projectId: slack.projectId, agent: agent.id, model: slack.model });
  const url = result && "value" in result ? slackLink(result.value?.url) : null;
  if (url && tab && !tab.closed) tab.location.href = url;
  else tab?.close();
  if (url) setSlack(draft => { draft.notice = "Choose your Slack workspace in the tab that opened, then come back and confirm."; });
  else if (result && "value" in result) setSlack(draft => { draft.error = "Slack returned an invalid sign-in link."; });
}
/** A finished Slack sign-in links only after it is confirmed here, so a leaked link can't attach someone else. */
export async function confirmSlack(pendingId: string, accept: boolean) {
  const result = await call<{ confirmed?: boolean }>("confirm", M.SLACK_CONFIRM, { pendingId, accept });
  if (result && "value" in result) setSlack(draft => { draft.notice = result.value?.confirmed ? "Slack connected. Mention Zuse in a channel or send it a direct message to start a task." : "Slack sign-in declined. Nothing was connected."; });
  await loadSlack();
}
export async function disconnectSlack(row: SlackConnection) {
  const result = await call("disconnect", M.SLACK_DISCONNECT, { teamId: row.teamId, slackUserId: row.slackUserId });
  if (result && "value" in result) setSlack(draft => { draft.notice = "Slack account disconnected."; });
  await loadSlack();
}
