// The setup agent's drafts and the image builds they start (crates/ui/src/machine_setup_cards.rs). The controller
// answers these calls for both the settings tab and a cloud chat's frame.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { createEffect, createRoot, createStore } from "solid-js";
import { bound, boundReply, errorText, owner, ownerKey } from "../account";
import { loadMachine, machine } from "./machine";
import { buildLive, type ProposalCard, type ProposalView, readErrorCopy, refusalCopy, specProposals } from "./proposal-model";
import { cloud } from "./state";

const [proposals, setProposals] = createStore({
  cards: {} as Record<string, ProposalCard | undefined>,
  /** When this page first saw each phase of a proposal's build. */
  seen: {} as Record<string, [string, number][] | undefined>,
  dismissed: [] as string[],
  /** Drafts the account's setup chats showed, oldest first, for the settings page. */
  known: [] as string[],
});
export { proposals };
const timers = new Map<string, ReturnType<typeof setTimeout>>();
const reading = new Set<string>();
let searched = "";

createRoot(() => {
  createEffect(() => ownerKey(owner()), (key, previous) => {
    if (key === previous) return;
    for (const timer of timers.values()) clearTimeout(timer);
    timers.clear();
    reading.clear();
    searched = "";
    setProposals(draft => { Object.assign(draft, { cards: {}, seen: {}, dismissed: [], known: [] }); });
  });
});

const isView = (value: unknown): value is ProposalView => {
  const view = value as ProposalView | null;
  return typeof view?.proposal?.proposalId === "string" && Array.isArray(view.proposal.repositories) && typeof view.machine?.imageState === "string";
};

async function request(method: string, proposalId: string): Promise<{ view: ProposalView } | { error: string } | null> {
  const who = owner();
  if (!who) return null;
  const current = () => ownerKey(owner()) === ownerKey(who);
  try {
    const reply = await rpc.call<unknown>(method, bound(who, { proposalId }));
    if (!current()) return null;
    return boundReply(reply, who) && isView(reply.data) ? { view: reply.data } : { error: "invalid_reply" };
  } catch (error) { return current() ? { error: errorText(error) } : null; }
}
function receive(id: string, view: ProposalView) {
  setProposals(draft => {
    draft.cards[id] = { view, busy: false, error: null };
    const phase = view.machine.imageState === "queued" ? "queued" : view.machine.image?.phase;
    const seen = (draft.seen[id] ??= []);
    if (buildLive(view) && phase && !seen.some(([name]) => name === phase)) seen.push([phase, Date.now()]);
  });
  follow(id, buildLive(view));
}
function follow(id: string, live: boolean) {
  clearTimeout(timers.get(id));
  timers.delete(id);
  if (live) timers.set(id, setTimeout(() => void readProposal(id), 5000));
}

export async function readProposal(id: string) {
  if (reading.has(id) || proposals.cards[id]?.busy) return;
  reading.add(id);
  const result = await request(M.CLOUD_MACHINE_SETUP_PROPOSAL, id);
  reading.delete(id);
  // An answer that started before Rebuild was pressed must not undo it.
  if (!result || proposals.cards[id]?.busy) return;
  if ("view" in result) return receive(id, result.view);
  const last = proposals.cards[id]?.view ?? null;
  // A failed refresh keeps what was read; a first read says why there is nothing.
  if (!last) setProposals(draft => { draft.cards[id] = { view: null, busy: false, error: readErrorCopy(result.error) }; });
  follow(id, !!last && buildLive(last));
}
async function decide(method: string, id: string) {
  const card = proposals.cards[id];
  if (!card?.view || card.busy) return;
  setProposals(draft => { const row = draft.cards[id]; if (row) { row.busy = true; row.error = null; } });
  const result = await request(method, id);
  if (!result) return;
  if ("view" in result) {
    receive(id, result.view);
    if (machine.loaded) void loadMachine(true);
    return;
  }
  setProposals(draft => { const row = draft.cards[id]; if (row) { row.busy = false; row.error = refusalCopy(result.error); } });
}
export const applyProposal = (id: string) => decide(M.CLOUD_MACHINE_SETUP_APPLY, id);
export const discardProposal = (id: string) => decide(M.CLOUD_MACHINE_SETUP_DISCARD, id);
export const dismissBuild = (id: string) => setProposals(draft => { if (!draft.dismissed.includes(id)) draft.dismissed.push(id); });

/** Reads every draft a chat shows that this page hasn't read yet. */
export function watchProposals(ids: readonly string[]) {
  for (const id of ids) if (!proposals.cards[id]) void readProposal(id);
}

/**
 * The service has no list of drafts, so the settings page finds them in the saved history of the newest setup chats.
 */
export async function findProposals() {
  const who = owner();
  const key = ownerKey(who);
  const chats = cloud.workspaces.rows.filter(row => row.machineSetup).sort((a, b) => (b.createdAt ?? 0) - (a.createdAt ?? 0)).slice(0, 3);
  // The revision moves when a chat does, so a draft made since the last look is found.
  const stamp = `${key}|${chats.map(row => `${row.workspaceId}:${row.updatedAt ?? row.revision}`).join()}`;
  if (!who || !chats.length || stamp === searched) return;
  searched = stamp;
  const found: string[] = [];
  for (const chat of [...chats].reverse()) {
    try {
      const reply = await rpc.call<{ accountId?: string; head?: { transcript?: unknown } }>(M.CLOUD_HISTORY, bound(who, { workspaceId: chat.workspaceId }));
      if (ownerKey(owner()) !== key) return;
      if (reply?.accountId === who.accountId) found.push(...specProposals(JSON.stringify(reply.head?.transcript ?? null)));
    } catch { /* The chat itself still shows its draft. */ }
  }
  if (ownerKey(owner()) !== key) return;
  setProposals(draft => { draft.known = found; });
  // Drafts already read may have been replaced or applied from the chat since.
  for (const id of found) void readProposal(id);
}
