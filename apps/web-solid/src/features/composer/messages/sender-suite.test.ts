// The web's driver of the sender suite every sender of messages passes (crates/protocol/fixtures/messages/sender-suite).
// It runs the real outbox against `fake-messages` over HTTP: ZUSE_FAKE_MESSAGES names the built binary
// (cargo build -p zuse-protocol --bin fake-messages). Without it the suite fails: it never passes unrun.
import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import test, { after, before } from "node:test";
import { contentOf, type Reply } from "./contract";
import { Outbox, type Port, type Row } from "./outbox";

interface Step { step: string; label?: string; text?: string; workspace?: string; session?: string; files?: { name: string; bytes: number }[]; intent?: Row["intent"]; verb?: string; toIndex?: number; stale?: boolean; discard?: boolean; of?: string; route?: string; count?: number; state?: string; server?: unknown[] }
interface Scenario {
  name: string; killAtEachStep: boolean; timing: { attemptMs: number; backoffMs: number[] }; server: unknown[]; client: Step[];
  expect: { accepted?: string[]; cancelledUnseen?: string[]; states?: Record<string, string>; client?: Record<string, "record" | "draft" | "discarded" | "sending">; uploads?: Record<string, number>; uploadsAtMost?: Record<string, number>; requestsExactly?: Record<string, number>; requestsAtLeast?: Record<string, number> };
}
interface Log { accepted: { workspace: string; session: string; messageId: string; state: string }[]; cancelledUnseen: string[]; requests: { route: string }[]; uploads: Record<string, number>; violations: string[] }

const folder = new URL("../../../../../../crates/protocol/fixtures/messages/sender-suite/", import.meta.url);
const scenarios = readdirSync(folder).filter(name => name.endsWith(".json")).sort().map(name => JSON.parse(readFileSync(new URL(name, folder), "utf8")) as Scenario);
const binary = process.env.ZUSE_FAKE_MESSAGES;
let fake: ChildProcess | undefined;
let base = "";
const HANG = new Promise<never>(() => {});
const sleep = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
const post = (path: string, body: unknown = {}) => fetch(`${base}${path}`, { method: "POST", body: JSON.stringify(body) }).then(reply => { assert.equal(reply.status, 200, path); });
const fakeLog = async () => (await (await fetch(`${base}/__fake/log`)).json()) as Log;
async function until<T>(what: string, check: () => Promise<T | false> | T | false): Promise<T> {
  for (const stop = Date.now() + 10_000; ; await sleep(15)) {
    const found = await check();
    if (found !== false) return found;
    if (Date.now() > stop) throw new Error(`timed out: ${what}`);
  }
}

before(async () => {
  if (!binary) return;
  fake = spawn(binary, ["--port", "0"], { stdio: ["ignore", "pipe", "inherit"] });
  base = await new Promise<string>((resolve, reject) => {
    fake!.once("error", reject);
    fake!.stdout!.on("data", (chunk: Buffer) => { const found = /listening (http:\S+)/.exec(String(chunk)); if (found) resolve(found[1]!); });
  });
});
after(() => { fake?.kill(); });

/** A browser: what it saved outlives its pages. A page is the web app open on one workspace. */
async function run(scenario: Scenario, killAfter: number | null) {
  await post("/__fake/reset");
  await post("/__fake/script", { rules: scenario.server });
  const saved = { rows: [] as Row[], drafts: new Map<string, Row>(), files: new Map<string, { name: string; bytes: number }[]>() };
  const ids = new Map<string, { id: string; conversation: string }>();
  const slow = [...scenario.server, ...scenario.client.flatMap(step => step.server ?? [])].some(rule => (rule as { do: string }).do === "delay");
  let online = true;
  let back: (() => void)[] = [];
  let page = open("ws-1");
  /** What the server saw of this run. A request of an earlier run's dead page can still arrive after the reset. */
  const log = async () => { const seen = await fakeLog(); const mine = new Set([...ids.values()].map(value => value.id)); return { ...seen, accepted: seen.accepted.filter(item => mine.has(item.messageId)), cancelledUnseen: seen.cancelledUnseen.filter(id => mine.has(id)) }; };

  function open(workspace: string) {
    const here = { workspace, alive: true, stop: new AbortController(), box: null as unknown as Outbox };
    const ask = async (method: string, conversation: string, rest: string, body?: string): Promise<Reply> => {
      if (!here.alive) return HANG;
      if (!online) throw new Error("offline");
      // A page killed in the turn it asked in never got the request out.
      await sleep(0);
      if (!here.alive) return HANG;
      const [ws, session] = conversation.split("/");
      const reply = await fetch(`${base}/v1/cloud/workspaces/${ws}/conversations/${session}/messages${rest}`, { method, body, signal: here.stop.signal });
      return { status: reply.status, body: await reply.json().catch(() => null) };
    };
    const port: Port = {
      online: () => here.alive && online,
      whenOnline: () => (here.alive ? new Promise(resolve => back.push(resolve)) : HANG),
      submit: (conversation, bytes) => ask("POST", conversation, "", bytes),
      act: (conversation, messageId, bytes) => ask("POST", conversation, `/${messageId}/act`, bytes),
      read: (conversation, since) => ask("GET", conversation, since === null ? "" : `?since=${since}`),
      upload: async row => {
        if (!online) throw new Error("offline");
        await sleep(0);
        if (!here.alive) return HANG;
        return Promise.all(saved.files.get(row.messageId)!.map(async file => {
          const reply = await fetch(`${base}/uploads/${file.name}`, { method: "PUT", body: new Uint8Array(file.bytes), signal: here.stop.signal });
          if (reply.status !== 200) throw new Error(`upload ${reply.status}`);
          return (await reply.json()) as Record<string, unknown>;
        }));
      },
      // Only a script that makes the server slow lets an attempt run out. Anywhere else the server answers every
      // request, and a clock would take a machine that stands still for a lost answer.
      wait: ms => (here.alive && (slow || ms !== scenario.timing.attemptMs) ? sleep(ms).then(() => (here.alive ? undefined : HANG)) : HANG),
      load: () => structuredClone(saved.rows),
      save: rows => { if (here.alive) saved.rows = structuredClone(rows); },
      here: row => row.conversation.startsWith(`${workspace}/`),
      back: row => { if (here.alive) saved.drafts.set(row.messageId, structuredClone(row)); },
      changed: () => {},
    };
    here.box = new Outbox(port, scenario.timing);
    // A page reads its chats as it opens them (messages/index.ts).
    for (const { conversation } of ids.values()) if (conversation.startsWith(`${workspace}/`)) void here.box.read(conversation);
    return here;
  }
  /** No shutdown code runs: what was not saved is gone, and a request that had not left never does. */
  const kill = () => { page.alive = false; page.stop.abort(); };
  const sending = () => saved.rows.filter(row => row.back === undefined).map(row => row.messageId);

  const steps = scenario.client.flatMap((step, index) => (index === killAfter ? [step, { step: "kill" }, { step: "restart" }] : [step]));
  for (const step of steps) {
    const named = step.label ? ids.get(step.label) : undefined;
    switch (step.step) {
      case "send": {
        const conversation = `${step.workspace ?? "ws-1"}/${step.session ?? "session-1"}`;
        const messageId = crypto.randomUUID();
        ids.set(step.label!, { id: messageId, conversation });
        if (step.files) saved.files.set(messageId, step.files);
        page.box.send({ messageId, conversation, createdAt: Date.now(), content: contentOf(step.text!), settings: null, intent: step.intent ?? "run", draft: null, files: (step.files ?? []).map(file => file.name) });
        break;
      }
      case "act": {
        const { id, conversation } = named!;
        await page.box.read(conversation);
        const revision = page.box.view(conversation).records.find(record => record.messageId === id)?.revision;
        const verb = step.verb === "edit" ? { verb: "edit" as const, content: contentOf(step.text!) } : step.verb === "move" ? { verb: "move" as const, toIndex: step.toIndex! } : { verb: step.verb as "cancel" };
        // A refusal is shown to the person; the scenario's `expect` says what must be true after it.
        await page.box.act(conversation, id, verb, step.stale ? revision! - 1 : revision, step.discard).catch(() => {});
        break;
      }
      case "send-draft": {
        // The draft a cancelled or refused message became, sent as the composer would: a new message with its files.
        const from = ids.get(step.of!)!;
        const draft = await until(`${step.of} is a draft`, () => saved.drafts.get(from.id) ?? false);
        const messageId = crypto.randomUUID();
        ids.set(step.label!, { id: messageId, conversation: from.conversation });
        if (draft.files.length) saved.files.set(messageId, saved.files.get(from.id)!);
        page.box.send({ messageId, conversation: from.conversation, createdAt: Date.now(), content: { ...draft.content, text: step.text! }, settings: null, intent: "run", draft: null, files: draft.files });
        break;
      }
      case "kill": kill(); break;
      // The machine stands still, as a busy host makes a virtual one do.
      case "freeze": fake!.kill("SIGSTOP"); setTimeout(() => fake!.kill("SIGCONT"), step.count); break;
      case "restart": page = open(page.workspace); break;
      case "open-workspace": kill(); page = open(step.workspace!); break;
      case "offline": online = false; break;
      case "online": { online = true; const go = back; back = []; for (const resolve of go) resolve(); break; }
      case "settle": await until("settle", () => sending().length === 0); break;
      case "wait-requests": await until(`${step.count} ${step.route} requests`, async () => (await log()).requests.filter(request => request.route === step.route).length >= step.count!); break;
      case "advance": { const [workspace, session] = named!.conversation.split("/"); await post("/__fake/advance", { workspace, session, messageId: named!.id, state: step.state }); break; }
      case "script": await post("/__fake/script", { rules: step.server }); break;
      default: throw new Error(`unknown step ${step.step}`);
    }
  }

  const { expect } = scenario;
  const label = (messageId: string) => [...ids].find(([, value]) => value.id === messageId)?.[0] ?? messageId;
  /** Nothing of it is this browser's any more: the server's record is all there is. `discarded` also says that record is no live message. */
  const client = (name: string, expected: string) => {
    const { id, conversation } = ids.get(name)!;
    if (sending().includes(id)) return "sending";
    if (saved.drafts.has(id)) return "draft";
    if (saved.rows.some(row => row.messageId === id)) return "handing back";
    if (expected !== "discarded") return "record";
    return page.box.view(conversation).records.some(record => record.messageId === id && record.state !== "cancelled") ? "record" : "discarded";
  };
  const count = (seen: Log, route: string) => seen.requests.filter(request => request.route === route).length;
  // Order is the contract's within a conversation (I5). Across conversations the lanes are independent, so which of
  // two is accepted first is not the sender's to decide: there the same set is asked for.
  const lane = (name: string) => ids.get(name)?.conversation ?? "";
  const lanes = (labels: string[]) => [...labels].sort((a, b) => lane(a).localeCompare(lane(b))).join();
  const wrong = (seen: Log): string[] => [
    ...(expect.accepted && lanes(seen.accepted.map(item => label(item.messageId))) !== lanes(expect.accepted) ? [`accepted ${seen.accepted.map(item => label(item.messageId))}`] : []),
    ...(expect.cancelledUnseen && JSON.stringify(seen.cancelledUnseen.map(label)) !== JSON.stringify(expect.cancelledUnseen) ? [`cancelledUnseen ${seen.cancelledUnseen.map(label)}`] : []),
    ...Object.entries(expect.states ?? {}).flatMap(([name, state]) => { const now = seen.accepted.find(item => item.messageId === ids.get(name)!.id)?.state; return now === state ? [] : [`${name} is ${now}`]; }),
    ...Object.entries(expect.client ?? {}).flatMap(([name, state]) => (client(name, state) === state ? [] : [`${name} is ${client(name, state)} here`])),
    ...Object.entries(expect.uploads ?? {}).flatMap(([name, times]) => ((seen.uploads[name] ?? 0) === times ? [] : [`${name} uploaded ${seen.uploads[name] ?? 0} times`])),
    ...Object.entries(expect.uploadsAtMost ?? {}).flatMap(([name, times]) => ((seen.uploads[name] ?? 0) <= times ? [] : [`${name} uploaded ${seen.uploads[name]} times`])),
    ...Object.entries(expect.requestsExactly ?? {}).flatMap(([route, times]) => (count(seen, route) === times ? [] : [`${count(seen, route)} ${route} requests`])),
    ...Object.entries(expect.requestsAtLeast ?? {}).flatMap(([route, times]) => (count(seen, route) >= times ? [] : [`${count(seen, route)} ${route} requests`])),
  ];
  let last: string[] = [];
  try {
    await until("expect", async () => (last = wrong(await log())).length === 0);
    // I2: a message is a record or a draft, never both.
    for (const [name, { id }] of ids) assert.ok(!(saved.drafts.has(id) && (await log()).accepted.some(item => item.messageId === id && item.state !== "cancelled")), `${name} is both a draft and a record`);
    assert.deepEqual((await log()).violations, []);
  } catch (error) {
    throw new Error(`${scenario.name}${killAfter === null ? "" : ` (killed after step ${killAfter + 1})`}: ${last.join("; ") || (error as Error).message}`);
  } finally { kill(); }
}

// Without the fake server nothing here is proven, and that must not look like a pass.
if (!binary) test("sender suite: ZUSE_FAKE_MESSAGES names the built fake-messages binary", () => assert.fail("ZUSE_FAKE_MESSAGES is not set: the sender suite did not run (cargo build -p zuse-protocol --bin fake-messages)"));
else for (const scenario of scenarios) {
  test(`sender suite: ${scenario.name}`, { timeout: 120_000 }, async () => {
    await run(scenario, null);
    if (scenario.killAtEachStep) for (let index = 0; index < scenario.client.length; index++) await run(scenario, index);
  });
}
if (binary) test("a machine that stands still for a moment is no lost answer, so the suite's exact counts hold", async () => {
  await run({ name: "standstill", killAtEachStep: false, timing: { attemptMs: 400, backoffMs: [20, 40, 80] }, server: [], client: [{ step: "freeze", count: 1300 }, { step: "send", label: "a", text: "Message a" }, { step: "settle" }], expect: { accepted: ["a"], client: { a: "record" }, requestsExactly: { submit: 1 } } }, null);
});
