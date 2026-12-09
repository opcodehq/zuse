import assert from "node:assert/strict";
import { test } from "node:test";
import { outputPath, pollPreviewWake, privatePublicationAccess, previewServiceMutation, previewSleeping, publicationRequest, publicationUrl } from "./publication-model";

import type { CloudPreviewList } from "./types";

const alice = { accountId: "alice", organizationId: "team" };

test("publication replies cannot cross an account or organization switch", async () => {
  let selected = alice;
  let reply!: (value: unknown) => void;
  const response = publicationRequest(() => new Promise(resolve => { reply = resolve; }), () => selected, alice, "CloudListPublications", {});
  selected = { accountId: "alice", organizationId: "other" };
  reply({ accountId: "alice", organizationId: "team", data: { publications: [{ id: "secret" }] } });
  assert.equal(await response, null);
  await assert.rejects(publicationRequest(async () => ({ accountId: "someone-else", organizationId: "team", data: {} }), () => alice, alice, "CloudListPublications", {}), /did not match/);
});

test("publication actions bind the selected account before sending a mutation", async () => {
  let sent: unknown;
  const result = await publicationRequest(async (_method, params) => {
    sent = params;
    return { ...alice, data: { visibility: "public" } };
  }, () => alice, alice, "CloudSetPublicationVisibility", { publicationId: "output", visibility: "public", expectedRevision: 7 });
  assert.deepEqual(sent, { publicationId: "output", visibility: "public", expectedRevision: 7, expectedAccountId: "alice", expectedOrganizationId: "team" });
  assert.deepEqual(result, { visibility: "public" });
  await assert.rejects(publicationRequest(async () => alice, () => alice, alice, "CloudSetPublicationVisibility", {}), /incomplete/);
});

test("publishing requires an explicit output path and safe published HTTPS links", () => {
  for (const path of ["", ".", "/etc/passwd", "../secret", "dist/../secret", "dist//index.html", "dist\\secret"]) assert.throws(() => outputPath(path));
  assert.equal(outputPath(" reports/quarter one.pdf "), "reports/quarter one.pdf");
  for (const url of ["javascript:alert(1)", "http://site.example", "https://user:password@site.example"]) assert.throws(() => publicationUrl(url));
  assert.equal(publicationUrl("https://site.example/report.pdf"), "https://site.example/report.pdf");
});


test("sleeping workspace metadata overrides its last running preview snapshot", () => {
  assert.equal(previewSleeping("paused", "ready"), true);
  assert.equal(previewSleeping("running", "sleeping"), true);
  assert.equal(previewSleeping("running", "ready"), false);
});


test("preview changes compare the registry revision when the service snapshot is older", async () => {
  const registry = { revision: 9, services: [{ id: "preview", revision: 2 }] };
  let sent: unknown;
  await publicationRequest(async (_method, params) => {
    sent = params;
    return { ...alice, data: { state: "stopped" } };
  }, () => alice, alice, "CloudStopPreview", previewServiceMutation(registry, registry.services[0]!));
  assert.deepEqual(sent, { serviceId: "preview", expectedRevision: 9, expectedAccountId: "alice", expectedOrganizationId: "team" });
});

test("private recipient edits never widen visibility and retain account and revision guards", async () => {
  const publication = { id: "output", revision: 7, visibility: "public" };
  let sent: unknown;
  await publicationRequest(async (_method, params) => {
    sent = params;
    return { ...alice, data: { ...publication, visibility: "private" } };
  }, () => alice, alice, "CloudSetPublicationVisibility", privatePublicationAccess(publication, "bob, carol, bob"));
  assert.deepEqual(sent, { publicationId: "output", expectedRevision: 7, visibility: "private", recipients: ["bob", "carol"], expectedAccountId: "alice", expectedOrganizationId: "team" });
  assert.deepEqual(privatePublicationAccess(publication, "").recipients, []);
  assert.throws(() => privatePublicationAccess(publication, "account@example.com"), /account IDs/);
});

test("wake refresh waits for an awake workspace and stops at readiness, cancellation or its limit", async () => {
  const metadata = (state: string): CloudPreviewList => ({ workspaceId: "workspace", state, revision: 1, recipients: [], services: [{ id: "preview", name: "App", url: "https://preview.example.com", port: 3000, state: "ready", revision: 1, visibility: "private" }] });
  const snapshots = [metadata("paused"), metadata("running")];
  const pauses: number[] = [];
  assert.equal(await pollPreviewWake(async () => snapshots.shift()!, "preview", () => true, async delay => { pauses.push(delay); }), "ready");
  assert.deepEqual(pauses, [2000]);
  assert.equal(snapshots.length, 0);
  let reads = 0;
  assert.equal(await pollPreviewWake(async () => { reads++; return metadata("paused"); }, "preview", () => true, async () => {}, 2), "timeout");
  assert.equal(reads, 2);
  let active = true;
  reads = 0;
  assert.equal(await pollPreviewWake(async () => { reads++; return metadata("paused"); }, "preview", () => active, async () => { active = false; }), "cancelled");
  assert.equal(reads, 1);
});
