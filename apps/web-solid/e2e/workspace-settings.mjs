// Settings → Workspace against e2e/web-parity/workspace.tsx: every change sends what the account service accepts.
// Set ZUSE_SHOTS to a directory to keep screenshots.
import assert from "node:assert/strict";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { createServer } from "vite";
import { CHROME } from "./harness.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const server = await createServer({ root, configFile: join(root, "vite.config.ts"), logLevel: "error", server: { port: 0, host: "127.0.0.1", hmr: false, watch: null } });
await server.listen();
const base = `http://127.0.0.1:${server.httpServer.address().port}`;
const browser = await chromium.launch({ executablePath: CHROME, headless: true });
const errors = [];
const open = async (change = {}, size = { width: 1000, height: 1000 }) => {
  const page = await browser.newPage({ viewport: size });
  page.setDefaultTimeout(8000);
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", message => { if (message.type() === "error" && !/Failed to load resource/.test(message.text())) errors.push(message.text()); });
  await page.goto(`${base}/e2e/web-parity/workspace.html`);
  await page.waitForFunction(() => window.fixture);
  await page.evaluate(value => { window.fixture.start(value); window.fixture.theme("dark"); }, change);
  return page;
};
const sent = (page, method) => page.evaluate(name => window.fixture.requests.filter(row => row.method === name).map(row => { const { expectedAccountId, expectedOrganizationId, ...params } = row.params; return params; }), method);
const shot = async (page, name) => { if (process.env.ZUSE_SHOTS) { await page.waitForTimeout(250); await page.screenshot({ path: join(process.env.ZUSE_SHOTS, `${name}.png`) }); } };
const button = (page, name, scope = page) => scope.getByRole("button", { name, exact: true });
const dialog = page => page.getByRole("dialog");
const section = (page, name) => page.getByRole("region", { name, exact: true });

try {
  let page = await open({}, { width: 1000, height: 2900 });
  await section(page, "Member limits").waitFor();
  await shot(page, "owner-dark");
  await page.evaluate(() => window.fixture.theme("light"));
  await shot(page, "owner-light");
  await page.evaluate(() => window.fixture.theme("dark"));

  // Rename
  await page.getByRole("textbox", { name: "Workspace name" }).fill("Acme Labs");
  await button(page, "Save", section(page, "General")).click();
  await page.getByText("Workspace renamed.").waitFor();
  const [rename] = await sent(page, "CloudWorkspaceNameUpdate");
  assert.match(rename.idempotencyKey, /^workspace-rename:[0-9a-f-]{36}$/);
  assert.deepEqual([rename.name, rename.expectedName, rename.reason], ["Acme Labs", "Acme", "Renamed in workspace settings"]);

  // Role change: the price moves between the preview and the confirmation.
  await page.getByRole("button", { name: /^Role of Ada Lovelace/ }).click();
  await shot(page, "role-menu");
  await page.getByRole("menuitem", { name: /^Admin/ }).click();
  await dialog(page).getByText("Due now: $12.50 USD").waitFor();
  await page.evaluate(() => { window.fixture.server.price = 2000; });
  await button(page, "Change role", dialog(page)).click();
  await dialog(page).getByText("The price changed. Review the new terms before confirming.").waitFor();
  await dialog(page).getByText("Due now: $20.00 USD").waitFor();
  await shot(page, "price-changed");
  await button(page, "Change role", dialog(page)).click();
  await page.getByText("Ada Lovelace is now an Admin.").waitFor();
  assert.deepEqual(await sent(page, "CloudWorkspaceMemberUpdate"), [
    { membershipId: "om_ada", role: "admin", previewOnly: true }, { membershipId: "om_ada", role: "admin", expectedPreview: "print-1250" },
    { membershipId: "om_ada", role: "admin", previewOnly: true }, { membershipId: "om_ada", role: "admin", expectedPreview: "print-2000" },
  ]);

  // Invitations
  await page.getByRole("button", { name: /^Invitation actions/ }).click();
  await page.getByRole("menuitem", { name: "Cancel invitation" }).click();
  await page.getByText("Cancelled the invitation to alan@example.invalid.").waitFor();
  assert.deepEqual(await sent(page, "CloudWorkspaceInviteRevoke"), [{ invitationId: "inv_1" }]);
  await button(page, "Invite people").click();
  await page.getByRole("textbox", { name: "Email addresses" }).fill("a@example.invalid, ada@example.invalid, b@example.invalid");
  await shot(page, "invite");
  await button(page, "Send 3 invitations", dialog(page)).click();
  await dialog(page).getByText("Already a member of this workspace").waitFor();
  await button(page, "Done", dialog(page)).click();
  assert.deepEqual(await sent(page, "CloudWorkspaceInvite"), [{ email: "a@example.invalid" }, { email: "b@example.invalid" }]);

  // Defaults
  await page.getByRole("tab", { name: "Workspace can read" }).click();
  await page.getByText(/^Everyone who can run chats can read new chats/).waitFor();
  assert.deepEqual(await sent(page, "CloudWorkspaceDefaultsUpdate"), [{ newChatSharing: "workspace-view", expectedRevision: 0 }]);

  // Policy: a credit model the saved policy leaves out is still offered.
  await page.getByRole("button", { name: /^Allowed models:/ }).click();
  await button(page, "Managed B").click();
  await button(page, "Opus 5").click();
  await shot(page, "models");
  await page.keyboard.press("Escape");
  await page.getByRole("switch", { name: "Members can use their own API keys" }).click();
  await button(page, "Save", section(page, "Workspace policy")).click();
  await page.waitForFunction(() => window.fixture.server.policy.revision === 3);
  assert.deepEqual(await sent(page, "CloudModelPolicyUpdate"), [{ expectedRevision: 2, allowPersonalKeys: false, allowedModels: ["managed/a", "managed/b"] }]);
  await button(page, "Save", section(page, "Workspace policy")).waitFor({ state: "detached" });
  // Someone else saves first: their policy is shown instead of being overwritten.
  await page.evaluate(() => { window.fixture.server.policy = { revision: 9, allowPersonalKeys: false, allowedModels: ["gpt-5.5"] }; });
  await page.getByRole("switch", { name: "Members can use their own API keys" }).click();
  await button(page, "Save", section(page, "Workspace policy")).click();
  await page.getByText(/changed elsewhere/).waitFor();
  await page.getByRole("button", { name: "Allowed models: GPT-5.5" }).waitFor();

  // Keys
  const shared = section(page, "Shared with workspace");
  await button(page, "More for OpenAI key", shared).click();
  await page.getByRole("menuitem", { name: "Move up" }).click();
  await page.waitForFunction(() => window.fixture.requests.filter(row => row.method === "CloudModelPreferencesUpdate").length === 2);
  assert.deepEqual((await sent(page, "CloudModelPreferencesUpdate"))[0], { connectionId: "w2", scope: "workspace", priority: 0, allowedModels: ["gpt-5.5"], endpoint: "https://gateway.example/v1", protocol: "responses" });
  await button(page, "More for Team key", shared).click();
  await page.getByRole("menuitem", { name: "Models and gateway" }).click();
  await shared.getByRole("textbox", { name: "Gateway" }).fill("https://gw.example/v1");
  await button(page, "Save", shared).click();
  await shared.getByText("Choose the protocol your gateway speaks.").waitFor();
  await shot(page, "routing");
  await shared.getByRole("combobox").selectOption("messages");
  await button(page, "Save", shared).click();
  await shared.getByText("Anthropic via gw.example · Every model").waitFor();

  // Limits
  const limits = section(page, "Member limits");
  await button(page, "Limit options for Grace Hopper", limits).click();
  await page.getByRole("menuitem", { name: "Set limit…" }).click();
  await limits.getByRole("textbox", { name: "Machine minutes for Grace Hopper" }).fill("lots");
  await button(page, "Save", limits).click();
  await limits.getByText(/^Enter a whole number/).waitFor();
  await limits.getByRole("textbox", { name: "Machine minutes for Grace Hopper" }).fill("8,000");
  await limits.getByRole("textbox", { name: "Default machine minutes per member" }).fill("");
  await button(page, "Save", limits).click();
  await limits.getByText("Member limits saved.").waitFor();
  assert.deepEqual(await sent(page, "CloudBillingMemberLimitsUpdate"), [{ expectedRevision: 1, defaultMachineMinutes: null, overrides: [{ membershipId: "om_ada", machineMinutes: 2000 }, { membershipId: "om_me", machineMinutes: 8000 }] }]);

  // Delete: opens immediately, requires workspace name, keeps idempotency key across retry, and switches out on success.
  await button(page, "Delete…").click();
  const remove = button(page, "Delete workspace", dialog(page));
  assert.equal(await remove.isDisabled(), true);
  await dialog(page).getByRole("textbox").fill("Acme Labs");
  await page.evaluate(() => { window.fixture.server.failNext.CloudWorkspaceDeletionRequest = "Cloud service is unavailable"; });
  await remove.click();
  await dialog(page).getByText("Zuse Cloud didn't answer. Try again in a moment.").waitFor();
  await shot(page, "delete");
  await remove.click();
  await page.getByText("Acme Labs is being deleted.").waitFor();
  const [look, first, second] = await sent(page, "CloudWorkspaceDeletionRequest");
  assert.equal(look.previewOnly, true);
  assert.deepEqual(first, second);
  assert.deepEqual([first.confirmWorkspaceId, first.reason], ["org_acme", "Requested from workspace settings"]);
  await page.close();

  // Security: a domain is verified, single sign-on is required after a warning, and the audit log opens.
  page = await open();
  const security = section(page, "Security");
  await security.scrollIntoViewIfNeeded();
  assert.equal(await page.getByRole("switch", { name: "Require single sign-on" }).isDisabled(), true);
  await shot(page, "security-empty");
  await button(page, "Add domain", security).click();
  await dialog(page).getByRole("textbox").fill("acme.example");
  await button(page, "Add domain", dialog(page)).click();
  await security.getByText("workos-verification=").waitFor();
  await shot(page, "security-record");
  await button(page, "Verify", security).click();
  await security.getByText("Verified", { exact: true }).waitFor();
  // Finished in the identity provider's pages, in another tab.
  await page.evaluate(() => { window.fixture.server.security.connection = { id: "c", name: "Okta", type: "OktaSAML", state: "active" }; window.dispatchEvent(new Event("focus")); });
  await security.getByText("Okta (SAML) · Active").waitFor();
  await page.getByRole("switch", { name: "Require single sign-on" }).click({ force: true });
  await dialog(page).getByText(/^Everyone with an address on acme.example must sign in/).waitFor();
  await shot(page, "security-require");
  await button(page, "Require single sign-on", dialog(page)).click();
  await security.getByText(/Owners can always open these settings/).waitFor();
  assert.deepEqual(await sent(page, "CloudWorkspaceSecurityUpdate"), [{ required: true, autoJoin: false, defaultRole: "member", expectedRevision: 0 }]);
  await shot(page, "security-required");
  await button(page, "View", security).click();
  await page.getByText("Changed Ada Lovelace from member to developer").waitFor();
  await shot(page, "audit-log");
  await page.getByRole("button", { name: /^Activity/ }).click();
  await page.getByRole("menuitem", { name: "Single sign-on" }).click();
  await page.waitForFunction(() => window.fixture.requests.at(-1).params.action === "sso");
  await page.close();

  // Leaving opens the next workspace.
  page = await open();
  await button(page, "Leave…").click();
  await button(page, "Leave workspace", dialog(page)).click();
  await page.getByRole("heading", { name: "Side Project" }).waitFor();
  await page.getByText("You left Acme.").waitFor();
  assert.deepEqual(await sent(page, "SelectOrg"), [{ organizationId: "org_side" }]);
  // A plain member reads the rules but changes nothing.
  await section(page, "Workspace policy").waitFor();
  assert.equal(await page.getByRole("switch").count(), 0);
  for (const name of ["General", "Pending invitations", "Member limits"]) assert.equal(await section(page, name).count(), 0, name);
  assert.equal((await sent(page, "CloudBillingMemberLimits")).length <= 1, true);
  await page.close();

  // Billing members see limits and no model settings, which the server would refuse them.
  page = await open({ role: "billing" });
  await section(page, "Member limits").waitFor();
  assert.equal((await sent(page, "CloudModelPolicy")).length, 0);
  assert.equal(await section(page, "Workspace policy").count(), 0);
  await shot(page, "billing");
  await page.close();

  // The legacy personal workspace, and an account with nothing yet.
  page = await open({ org: null, rows: [{ id: "personal", legacy: true, role: "owner" }] });
  await page.getByText("Your personal space on this account").waitFor();
  assert.equal((await sent(page, "CloudWorkspaceTeam")).length, 0);
  await shot(page, "personal");
  await page.close();
  page = await open({ org: null, rows: [], received: [] });
  await page.getByText("Create your first workspace").waitFor();
  await button(page, "Create a workspace").click();
  await shot(page, "create");
  await page.close();

  page = await open({}, { width: 390, height: 2900 });
  await section(page, "Member limits").waitFor();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
  await shot(page, "narrow");
  assert.deepEqual([...new Set(errors)], []);
  console.log("workspace-settings: ok");
} finally {
  if (errors.length) console.error([...new Set(errors)].join("\n"));
  await browser.close();
  await server.close();
}
