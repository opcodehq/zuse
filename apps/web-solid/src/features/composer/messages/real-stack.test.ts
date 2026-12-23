// The web's outbox against the real server: the loopback stack of scripts/acceptance/team-live, through a fixture
// person's engine, which is the path the app takes (SubmitMessage, ActOnMessage and ReadMessages over /api/rpc).
//
//   ZUSE_FAST_FLOWS_NO_BUILD=1 scripts/fast-flows.sh --no-build --seed-only --keep     (the stack, seeded)
//   python3 apps/web-solid/e2e/real-stack/engine.py alice <web build>                  (Alice's engine)
//   ZUSE_REAL_STACK=$ZUSE_TEAM_LIVE_STATE bun test src/features/composer/messages/real-stack.test.ts
//
// ZUSE_REAL_STACK names the stack's state folder (its clients.json holds the engine's origin and browser token).
// Without it nothing here runs, and says so. A pass is a script-level check: nothing is verified until it is driven in
// the real app.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test, { after, before } from "node:test";
import { RpcClient } from "@/core/rpc";
import type { Transport } from "@/core/transport";
import { MESSAGES } from "@/features/connection/cloud";
import { contentOf, referenceOf, type MessageRecord, type Reply, type RunSelection } from "./contract";
import { Outbox, type Port, type Row } from "./outbox";

const stack = process.env.ZUSE_REAL_STACK;
const person = process.env.ZUSE_REAL_PERSON ?? "alice";
if (!stack) console.warn("SKIPPED: the real-stack run of the web outbox. Set ZUSE_REAL_STACK to the loopback stack's state folder to run it.");
const sleep = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));
const show = (what: string, value: unknown) => console.log(`${what} ${JSON.stringify(value)}`);
async function until<T>(what: string, check: () => Promise<T | false | undefined | null> | T | false | undefined | null, seconds = 120): Promise<T> {
  for (const stop = Date.now() + seconds * 1000; ; await sleep(500)) {
    const found = await check();
    if (found) return found;
    if (Date.now() > stop) throw new Error(`timed out: ${what}`);
  }
}

type Socket = new (url: string, options: { headers: Record<string, string> }) => WebSocket;
const rpc = new RpcClient();
let socket: WebSocket | undefined;
/** The owner's socket as the page opens it: the browser token becomes the session cookie, the socket carries it. */
async function connect(origin: string, token: string) {
  const unlocked = await fetch(`${origin}/api/session`, { method: "POST", headers: { "content-type": "application/json", origin }, body: JSON.stringify({ token }) });
  assert.ok(unlocked.ok, `the engine refused the browser token: ${unlocked.status}`);
  const cookie = unlocked.headers.get("set-cookie")!.split(";")[0]!;
  const opened = new (WebSocket as unknown as Socket)(`${origin.replace(/^http/, "ws")}/api/rpc`, { headers: { cookie, origin } });
  socket = opened;
  const transport: Transport = { open: async () => {}, send: text => opened.send(text), close: () => opened.close(), onMessage: null, onClose: null };
  opened.onmessage = event => transport.onMessage?.(String(event.data));
  await new Promise<void>((resolve, reject) => { opened.onopen = () => resolve(); opened.onerror = () => reject(new Error("the engine's socket did not open")); });
  rpc.attach(transport);
}

interface Who { expectedAccountId: string; expectedOrganizationId: string | null }
let who: Who;
/** A browser's saved rows and the drafts that came back, with every reply of the server as it arrived. */
function browser(workspaceId: string) {
  const saved = { rows: [] as Row[], drafts: [] as { row: Row; why: string }[], replies: [] as { call: string; sent: unknown; reply: Reply }[] };
  const of = (conversation: string) => ({ ...who, workspaceId, sessionId: conversation.slice(conversation.indexOf("/") + 1) });
  // The binding's own reading of the engine's answer (messages/index.ts).
  const answer = ({ receipt, refusal }: { receipt?: unknown; refusal?: unknown }): Reply => (receipt ? { status: 200, body: receipt } : { status: refusal ? 409 : 0, body: refusal });
  const seen = (call: string, sent: unknown, reply: Reply) => { saved.replies.push({ call, sent, reply }); show(`${call} ${JSON.stringify(sent)} ->`, reply); return reply; };
  const port: Port = {
    online: () => true,
    whenOnline: () => Promise.resolve(),
    submit: async (conversation, bytes) => seen("SubmitMessage", JSON.parse(bytes), answer(await rpc.call(MESSAGES.submit, { ...of(conversation), submit: JSON.parse(bytes) }))),
    act: async (conversation, messageId, bytes) => seen("ActOnMessage", JSON.parse(bytes), answer(await rpc.call(MESSAGES.act, { ...of(conversation), messageId, act: JSON.parse(bytes) }))),
    read: async (conversation, since) => seen("ReadMessages", { since }, { status: 200, body: await rpc.call(MESSAGES.read, { ...of(conversation), ...(since === null ? {} : { since }) }) }),
    upload: () => Promise.reject(new Error("no files here")),
    wait: sleep,
    load: () => structuredClone(saved.rows),
    save: rows => { saved.rows = structuredClone(rows); },
    here: () => true,
    back: (row, why) => { saved.drafts.push({ row: structuredClone(row), why }); },
    changed: () => {},
  };
  return { saved, box: new Outbox(port) };
}

before(async () => {
  if (!stack) return;
  const client = (JSON.parse(readFileSync(`${stack}/clients.json`, "utf8")) as Record<string, { origin: string; browserToken: string }>)[person]!;
  await connect(client.origin, client.browserToken);
  const account = await rpc.call<{ user?: { id?: string }; orgId?: string | null }>("CloudAccountStatus");
  assert.ok(account.user?.id, "the engine is not signed in");
  who = { expectedAccountId: account.user.id, expectedOrganizationId: account.orgId ?? null };
  show("account", who);
});
after(() => { socket?.close(); });

/** A new cloud chat, started the way the web starts one: its first message goes with the request. */
async function newChat(firstMessage: string) {
  const context = await rpc.call<{ projects?: { projectId: string }[]; agentCatalog?: { providers?: { id: string; defaultModel?: string; models?: { id: string }[] }[] }; computerCapabilities?: { defaultProvider?: string | null; providers?: { id: string }[] } | null }>("CloudContext", who);
  const agent = context.agentCatalog?.providers?.[0];
  show("context", { projects: context.projects?.length, agent: agent?.id, model: agent?.defaultModel, provider: context.computerCapabilities?.defaultProvider });
  const agents = await rpc.call<{ data?: { connections?: { connectionId?: string; agent?: string; state?: string }[] } }>("CloudAgentConnections", who);
  const paying = agents.data?.connections?.find(row => row.state === "connected");
  show("agent connection", { agent: paying?.agent, state: paying?.state, found: !!paying?.connectionId });
  const reply = await rpc.call<{ workspace?: Record<string, unknown> & { workspace?: Record<string, unknown> } }>("CloudCreate", {
    ...who, projectId: context.projects![0]!.projectId, providerId: context.computerCapabilities?.defaultProvider ?? context.computerCapabilities!.providers![0]!.id, baseRef: "main",
    initialMessageDelivery: "server-admitted-v2", agentConnectionId: paying?.connectionId ?? null, agent: agent!.id, model: agent!.defaultModel ?? agent!.models![0]!.id, runtimeMode: "persistent", idempotencyKey: crypto.randomUUID(), firstMessage,
  }, { timeoutMs: 60_000 });
  const workspace = (reply.workspace?.workspace ?? reply.workspace)!;
  show("workspace", workspace);
  return { workspaceId: String(workspace.workspaceId), sessionId: String(workspace.initialSessionId) };
}

const run = stack ? test : test.skip;
run("real stack: the web outbox sends, resends, queues, edits, moves, cancels and removes", { timeout: 540_000 }, async () => {
  const chat = await newChat("Reply with one short sentence. Use no tools.");
  const conversation = `${chat.workspaceId}/${chat.sessionId}`;
  const { saved, box } = browser(chat.workspaceId);
  const record = (messageId: string): MessageRecord | undefined => box.view(conversation).records.find(item => item.messageId === messageId);
  const read = async (messageId: string) => { await box.read(conversation); return record(messageId); };
  const send = (text: string, intent: Row["intent"], settings: RunSelection | null = null, attachments: Record<string, unknown>[] = []) => {
    const messageId = crypto.randomUUID();
    box.send({ messageId, conversation, createdAt: Date.now(), content: contentOf(text, [], attachments), settings, intent, draft: null, files: [] });
    return messageId;
  };
  const answerTo = (messageId: string) => saved.replies.filter(item => item.call === "SubmitMessage" && (item.sent as { messageId?: string }).messageId === messageId).at(-1)?.reply;
  const ended = (state?: string) => !!state && !["accepted", "delivered", "started", "held"].includes(state);

  // The chat's first message went with the request that made it: the conversation is read from nothing first.
  await box.read(conversation);
  show("first read", box.view(conversation));

  // One message, seen again through a read that names the revision of the read before it.
  const first = send("Reply with the single word one. Use no tools.", "run");
  await until("the first message is answered for", () => !saved.rows.length);
  assert.ok(record(first), "a receipt makes a record at once");
  await until("the first message's turn ends", async () => ended((await read(first))?.state), 240);
  show("first message", record(first));
  assert.ok(saved.replies.some(item => item.call === "ReadMessages" && typeof (item.sent as { since: number | null }).since === "number"), "a later read names the revision it has");

  // The same bytes twice are one record.
  const row = { messageId: crypto.randomUUID(), conversation, createdAt: Date.now(), content: contentOf("Reply with the single word two. Use no tools."), settings: null, intent: "run" as const, draft: null, files: [] };
  box.send(row);
  await until("the second message is answered for", () => !saved.rows.length);
  const again = browser(chat.workspaceId);
  again.box.send(row);
  await until("the resend is answered for", () => !again.saved.rows.length);
  await again.box.read(conversation);
  assert.equal(again.box.view(conversation).records.filter(item => item.messageId === row.messageId).length, 1);
  assert.deepEqual(again.saved.drafts, [], "a resend is no refusal");
  await until("the second message's turn ends", async () => ended((await read(row.messageId))?.state), 240);

  // A turn that runs for a while, and two messages queued behind it.
  const long = send("run the shell command `sleep 30`", "run");
  await until("the long turn starts", async () => (await read(long))?.state === "started", 120);
  const queued = send("Reply with the single word three. Use no tools.", "queue");
  const other = send("Reply with the single word four. Use no tools.", "queue");
  await until("both queued messages are answered for", () => !saved.rows.length);
  await box.read(conversation);
  show("queued", [record(queued), record(other)]);
  assert.equal(record(queued)?.state, "held");
  assert.equal(record(other)?.state, "held");

  // Edit with the record's revision.
  const before = record(queued)!.revision;
  await box.act(conversation, queued, { verb: "edit", content: contentOf("Reply with the single word five. Use no tools.") });
  show("edited", record(queued));
  assert.equal(record(queued)?.input.text, "Reply with the single word five. Use no tools.");
  // An edit that began from an older revision is refused, finally, with words to show.
  const refused = await box.act(conversation, queued, { verb: "edit", content: contentOf("never") }, before).then(() => null, (error: Error) => error.message);
  show("stale edit", refused);
  assert.match(refused ?? "", /message-changed/);
  assert.equal(record(queued)?.input.text, "Reply with the single word five. Use no tools.");

  // Move the second queued message first.
  await box.act(conversation, other, { verb: "move", toIndex: 0 });
  show("moved", [record(queued), record(other)]);
  assert.ok((record(other)?.position ?? Infinity) < (record(queued)?.position ?? -Infinity), "the moved message is ahead");

  // Cancel hands the draft back; Remove does not.
  await box.act(conversation, queued, { verb: "cancel" });
  show("cancelled", record(queued));
  assert.equal(record(queued)?.state, "cancelled");
  assert.deepEqual(saved.drafts.map(draft => [draft.row.messageId, draft.row.content.text, draft.why]), [[queued, "Reply with the single word five. Use no tools.", ""]]);
  await box.act(conversation, other, { verb: "cancel" }, undefined, true);
  show("removed", record(other));
  assert.equal(record(other)?.state, "cancelled");
  assert.equal(saved.drafts.length, 1, "a removed message is nobody's draft");

  // The receipt's reference is the one the web derives for the same id.
  assert.equal((answerTo(long)?.body as { reference?: string }).reference, await referenceOf(long));

  // A message that names what it runs with, as the composer's messages do: the conversation's settings follow it.
  const settings = box.view(conversation).settings!.settings as RunSelection;
  const other2 = settings.model === "claude-haiku-4-5" ? "claude-sonnet-5" : "claude-haiku-4-5";
  const chosen = send("Reply with the single word six. Use no tools.", "queue", { ...settings, model: other2 });
  await until("the message with settings is answered for", () => !saved.rows.length);
  await box.read(conversation);
  show("with settings", { record: record(chosen), settings: box.view(conversation).settings, drafts: saved.drafts.length });
  assert.equal(record(chosen)?.state, "held");
  assert.equal(box.view(conversation).settings?.settings?.model, other2);
  await box.act(conversation, chosen, { verb: "cancel" }, undefined, true);

  // A submit the server refuses is final: nothing is sent again, and the draft is back with the words.
  const submits = () => saved.replies.filter(item => item.call === "SubmitMessage").length;
  const sentBefore = submits();
  const unknown = send("No computer has this agent.", "queue", { ...settings, harness: "no-such-agent" });
  await until("the refused message is a draft again", () => saved.drafts.some(draft => draft.row.messageId === unknown));
  show("refused submit", { reply: answerTo(unknown), why: saved.drafts.find(draft => draft.row.messageId === unknown)?.why });
  assert.equal(submits(), sentBefore + 1, "a refusal is not sent again");
  assert.equal((answerTo(unknown)?.body as { reason?: string }).reason, "model-not-offered");
  assert.match(saved.drafts.find(draft => draft.row.messageId === unknown)!.why, /\(model-not-offered\)$/);
  assert.equal(await read(unknown), undefined, "a refused message has no record");

  // A message naming a file the server does not hold.
  const gone = send("This names a file nobody uploaded.", "queue", null, [{ assetId: `asset_${crypto.randomUUID().replace(/-/g, "")}`, mimeType: "text/plain", originalName: "gone.txt", sizeBytes: 3, sha256: "0".repeat(64) }]);
  await until("the message with a missing file is a draft again", () => saved.drafts.some(draft => draft.row.messageId === gone));
  show("file-missing", { reply: answerTo(gone), why: saved.drafts.find(draft => draft.row.messageId === gone)?.why });
  assert.equal((answerTo(gone)?.body as { reason?: string }).reason, "file-missing");

  const odd = send("This model is not on offer.", "queue", { ...settings, model: "no-such-model" });
  await until("the unknown model is answered for", () => !saved.rows.some(item => item.messageId === odd));
  show("unknown model", { reply: answerTo(odd), draft: saved.drafts.find(draft => draft.row.messageId === odd)?.why });

  // Cancelling a message that has started changes nothing: the receipt says where it is.
  await box.act(conversation, long, { verb: "cancel" });
  assert.equal(record(long)?.state, "started");
  assert.equal(saved.drafts.some(draft => draft.row.messageId === long), false);
  await until("the unknown model's message ends", async () => ended((await read(odd))?.state), 200);
  show("unknown model ended", { record: record(odd), settings: box.view(conversation).settings });
});
