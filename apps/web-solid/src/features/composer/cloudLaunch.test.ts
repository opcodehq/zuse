import assert from "node:assert/strict";
import test from "node:test";
import type { Model } from "./catalog";
import { accountGroups, attachmentLimit, chooseLaunch, FILE_TOO_LARGE, filesRefusal, launchFields, launchSize, offersIn, pickerCatalog, preferenceFor, refusalMessage, selectProvider, serverAdmits, serverRefusal, SIZE_UNAVAILABLE, sizeName, sizeResources, sizeUpgrade, type LaunchContext, type Offer } from "./cloudLaunch";

const model = (id: string, extra: Partial<Model> = {}): Model => ({ id, label: id, ...extra });
const codex = (connectionId: string, label: string): Offer => ({ id: `codex:${connectionId}`, agent: "codex", name: "Codex", payer: { kind: "connection", connectionId, owner: "personal", label }, models: [model("gpt", { reasoningLevels: ["low", "high"], options: [{ id: "tier", label: "Tier", defaultChoice: "a", choices: [{ id: "a", label: "A" }] }] }), model("chatgpt/gpt")], defaultModel: "gpt" });
const credits: Offer = { id: "zuse:credits", agent: "zuse", name: "Zuse", payer: { kind: "credits" }, models: [model("managed/glm")] };
const offers = [codex("c1", "Work"), codex("c2", "Home"), credits];
const row = { configured: true, managedBaseReady: true, preservesDisk: true, commandAdmissionVersion: 2, sizes: [{ id: "default" }] };
const context: LaunchContext = {
  commandAdmissionVersion: 2,
  providerOffers: { e2b: { offers } },
  computerCapabilities: { defaultProvider: "e2b", providers: [{ id: "boxd", ...row }, { id: "e2b", ...row }], computerSizes: [
    { id: "default", label: "Standard · 4 vCPU · 16 GB", vcpus: 4, memoryMib: 16384, available: true },
    { id: "large", label: "Large · 8 vCPU · 32 GB", vcpus: 8, memoryMib: 32768, available: false, requiresPlan: "cloud-max" },
  ] },
};
const choose = (...args: Parameters<typeof preferenceFor>) => chooseLaunch(offers, preferenceFor(...args));
const reason = (result: ReturnType<typeof chooseLaunch>) => ("refusal" in result ? refusalMessage(result.refusal) : null);

test("the picked account pays, and the model's default reasoning travels", () => {
  const result = choose("codex", "gpt", "c2");
  assert.ok("choice" in result);
  assert.deepEqual(launchFields(result.choice), { agent: "codex", model: "gpt", reasoning: "high", agentConnectionId: "c2" });
});

test("a native subscription model is paid by its agent, a credit model by credits", () => {
  const native = choose("zuse", "chatgpt/gpt", undefined);
  assert.ok("choice" in native);
  assert.equal(native.choice.agent, "codex");
  assert.equal(launchFields(native.choice).agentConnectionId, "c1");
  const credit = choose("zuse", "managed/glm", "c1");
  assert.ok("choice" in credit);
  assert.deepEqual(launchFields(credit.choice), { agent: "zuse", model: "managed/glm", reasoning: null, agentConnectionId: null });
});

test("credits are never spent on a model nobody picked", () => {
  assert.equal(reason(chooseLaunch([credits], {})), "Choose a credit model to start this chat.");
  assert.equal(pickerCatalog([credits]).defaults.zuse, "");
  assert.equal(reason(chooseLaunch([], {})), "Connect Claude or Codex for this workspace, or pick a credit model, to start this chat.");
});

test("refusals use desktop's words", () => {
  assert.equal(reason(choose("grok", "grok-4", undefined)), "Connect Grok for this workspace to start this chat.");
  assert.equal(reason(choose("codex", "gone", undefined)), "That model isn't available here. Choose another model to start this chat.");
  assert.equal(reason(choose("codex", "gpt", undefined, "max")), "That reasoning level isn't available for this model. Choose another to start this chat.");
  assert.equal(reason(choose("codex", "gpt", undefined, undefined, { speed: "fast" })), "The model setting “speed” isn't available. Reset it to start this chat.");
  assert.equal(serverRefusal("409 launch_credits_need_pick"), "Choose a credit model to start this chat.");
  assert.equal(serverRefusal("other"), null);
});

test("the picker lists subscription and credit models with their accounts", () => {
  const catalog = pickerCatalog([...offers, { ...credits, id: "x", agent: "grok", payer: { kind: "connectRequired" } }]);
  assert.deepEqual(catalog.harnesses.map(row => row.id), ["codex", "zuse"]);
  assert.deepEqual(catalog.models.zuse!.map(row => row.id), ["chatgpt/gpt", "managed/glm"]);
  assert.equal(catalog.defaults.zuse, "chatgpt/gpt");
  assert.deepEqual(catalog.accounts.map(row => [row.id, row.displayName, row.active]), [["c1", "Work", true], ["c2", "Home", false]]);
});

test("an agent with several accounts lists its models once per account, also under Zuse", () => {
  const { accounts, models } = pickerCatalog(offers);
  const listed = (harness: string, rows = accounts) => accountGroups(harness, models[harness]!, rows).map(group => [group.account?.id, models[harness]!.filter(row => group.holds(row.id)).map(row => row.id)]);
  assert.deepEqual(listed("zuse"), [[undefined, ["managed/glm"]], ["c1", ["chatgpt/gpt"]], ["c2", ["chatgpt/gpt"]]]);
  assert.deepEqual(listed("zuse", accounts.slice(0, 1)), [[undefined, ["chatgpt/gpt", "managed/glm"]]], "one account is no choice");
  assert.deepEqual(listed("codex"), [["c1", ["gpt"]], ["c2", ["gpt"]]]);
  const second = choose("zuse", "chatgpt/gpt", "c2");
  assert.ok("choice" in second);
  assert.equal(launchFields(second.choice).agentConnectionId, "c2");
});

test("servers without offers still launch from the agent catalog", () => {
  const legacy = offersIn({ agentCatalog: { providers: [{ id: "claude-code", name: "Claude", defaultModel: "claude-opus-5", models: [model("claude-opus-5")] }] }, agentConnections: [{ connectionId: "k", agent: "claude", state: "connected" }] }, null);
  const result = chooseLaunch(legacy, preferenceFor("claude-code", "opus", undefined));
  assert.ok("choice" in result);
  assert.deepEqual(launchFields(result.choice), { agent: "claude-code", model: "claude-opus-5", reasoning: null, agentConnectionId: "k" });
});

test("new computers run where the server says and the plan allows", () => {
  assert.deepEqual(selectProvider(context), { provider: "e2b" });
  assert.match((selectProvider({}) as { reason: string }).reason, /not ready for this account/);
  assert.deepEqual(launchSize(context, "e2b", null), { sizeId: "default" });
  assert.deepEqual(launchSize(context, "e2b", "large"), { reason: SIZE_UNAVAILABLE });
  const large = context.computerCapabilities!.computerSizes![1]!;
  assert.deepEqual([sizeName(large), sizeResources(large), sizeUpgrade(large)], ["Large", "8 vCPU · 32 GB", "Upgrade to Cloud Max"]);
  assert.equal(serverAdmits(context, "e2b"), true);
  assert.equal(serverAdmits({ ...context, commandAdmissionVersion: 1 }, "e2b"), false);
});

test("file limits follow the server", () => {
  assert.equal(attachmentLimit(undefined), 8);
  assert.equal(attachmentLimit(50), 20);
  assert.equal(filesRefusal([1, 1], 1), "A cloud message takes up to 1 files. Remove some and send again.");
  assert.equal(filesRefusal([21 * 1024 * 1024], 8), FILE_TOO_LARGE);
  assert.equal(filesRefusal(Array(11).fill(20 * 1024 * 1024), 20), "A cloud message's files can total 200 MB. Remove some and send again.");
  assert.equal(filesRefusal([], 8), null);
});
