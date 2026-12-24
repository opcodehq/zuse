import { test } from "node:test";
import assert from "node:assert/strict";
import { auditActor, auditOrigin, auditQuery, connectionLabel, connectionStatus, isFiltered, requireBlocked, requireDetails, requireStatus, type AuditEntry, type Security } from "./security-model";

const settings = (change: Partial<Security> = {}): Security => ({ domains: [], connection: null, required: false, autoJoin: false, defaultRole: "member", revision: 0, ...change });
const domain = { id: "d", domain: "acme.example", state: "verified" };
const okta = { id: "c", name: "", type: "OktaSAML", state: "active" };

test("single sign-on can be required only once everything it needs works", () => {
  assert.match(requireBlocked(settings()) ?? "", new RegExp("verified domain"));
  assert.match(requireBlocked(settings({ domains: [{ ...domain, state: "pending" }] })) ?? "", new RegExp("verified domain"));
  assert.equal(requireBlocked(settings({ domains: [domain] })), "Needs an active identity provider.");
  assert.equal(requireBlocked(settings({ domains: [domain], connection: { ...okta, state: "draft" } })), "Needs an active identity provider.");
  assert.equal(requireBlocked(settings({ domains: [domain], connection: okta })), null);
  // Turning it off is always possible.
  assert.equal(requireBlocked(settings({ required: true })), null);
});

test("the identity provider reads as people know it", () => {
  assert.equal(connectionLabel(okta), "Okta (SAML)");
  assert.equal(connectionLabel({ id: "c", type: "AzureSAML" }), "Microsoft Entra ID (SAML)");
  assert.equal(connectionLabel({ id: "c", type: "ADFSSAML" }), "AD FS (SAML)");
  assert.equal(connectionLabel({ id: "c", type: "GenericOIDC" }), "Identity provider (OIDC)");
  assert.equal(connectionLabel({ id: "c", name: "Acme Okta", type: "OktaSAML" }), "Acme Okta (SAML)");
  assert.equal(connectionStatus(settings({ connection: { ...okta, state: "inactive" } })), "Okta (SAML) · Turned off");
});

test("filters become a request and leave out what is not chosen", () => {
  assert.deepEqual(auditQuery({ actor: "", action: "", days: 0 }), {});
  assert.deepEqual(auditQuery({ actor: "ada", action: "sso", days: 1 }, 100_000_000), { actor: "ada", action: "sso", from: 13_600_000 });
});

test("the first look at an empty log is not a filter's doing", () => {
  assert.equal(isFiltered({ actor: "", action: "", days: 30 }), false);
  assert.equal(isFiltered({ actor: "", action: "", days: 0 }), false);
  assert.equal(isFiltered({ actor: "", action: "", days: 7 }), true);
  assert.equal(isFiltered({ actor: "ada", action: "", days: 30 }), true);
});

test("the requirement says what it means for the person reading it", () => {
  const on = settings({ domains: [domain], connection: okta, required: true });
  assert.match(requireStatus(on, false), new RegExp("Owners can always open these settings"));
  assert.match(requireStatus(on, true), new RegExp("cloud chats stay closed for you"));
  assert.equal(requireStatus(settings(), false), "Needs a verified domain and an active identity provider.");
  assert.equal(requireDetails(on).length, 5);
  assert.equal(requireDetails({ ...on, signedInWithSso: true }).length, 4);
});

test("an entry names who and where", () => {
  const entry: AuditEntry = { id: 1, summary: "", action: "", createdAt: 0, actorId: "ada", actorName: "Ada", ip: "203.0.113.9", client: "Zuse 0.29.4" };
  assert.equal(auditActor(entry), "Ada");
  assert.equal(auditOrigin(entry), "203.0.113.9 · Zuse 0.29.4");
  assert.equal(auditActor({ ...entry, actorName: null, actorEmail: "ghost@acme.example" }), "ghost@acme.example");
  assert.equal(auditActor({ ...entry, actorName: null }), "Former member");
  assert.equal(auditActor({ ...entry, actorId: "", actorName: null }), "Automatic");
});
