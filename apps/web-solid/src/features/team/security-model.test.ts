import { test } from "node:test";
import assert from "node:assert/strict";
import { auditActor, auditOrigin, auditQuery, browserName, connectionLabel, connectionStatus, requireBlocked, type AuditEntry, type Security } from "./security-model";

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
  assert.equal(connectionLabel({ id: "c", type: "GenericOIDC" }), "Identity provider (OIDC)");
  assert.equal(connectionLabel({ id: "c", name: "Acme Okta", type: "OktaSAML" }), "Acme Okta (SAML)");
  assert.equal(connectionStatus(settings({ connection: { ...okta, state: "inactive" } })), "Okta (SAML) · Turned off");
});

test("filters become a request and leave out what is not chosen", () => {
  assert.deepEqual(auditQuery({ actor: "", action: "", days: 0 }), {});
  assert.deepEqual(auditQuery({ actor: "ada", action: "sso", days: 1 }, 100_000_000), { actor: "ada", action: "sso", from: 13_600_000 });
});

test("an entry names who and where", () => {
  const entry: AuditEntry = { id: 1, summary: "", action: "", createdAt: 0, actorId: "ada", actorName: "Ada", ip: "203.0.113.9", client: "Zuse/0.29.4" };
  assert.equal(auditActor(entry), "Ada");
  assert.equal(auditOrigin(entry), "203.0.113.9 · Zuse 0.29.4");
  assert.equal(auditActor({ ...entry, actorName: null, actorEmail: "ghost@acme.example" }), "ghost@acme.example");
  assert.equal(auditActor({ ...entry, actorName: null }), "Former member");
  assert.equal(auditActor({ ...entry, actorId: "", actorName: null }), "Identity provider");
  assert.equal(browserName("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36"), "Chrome on macOS");
});
