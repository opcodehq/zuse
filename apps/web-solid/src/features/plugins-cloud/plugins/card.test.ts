import { test } from "node:test";
import assert from "node:assert/strict";
import type { PluginConnection, PluginSnapshot } from "./catalog";
import { cardConnection } from "./card";

const plugin = { id: "custom-reports", name: "Reports", description: "", domain: "example.com", custom: true };
const mine: PluginConnection = { id: "me", pluginId: plugin.id, owner: "user", label: "Reports", createdAt: 1, state: "connected" };
const shared = { ...mine, id: "team", owner: "organization" };
function snapshot(...connections: PluginConnection[]): PluginSnapshot {
  return { kind: "snapshot", canManage: false, tenants: [], tenantId: "organization:team", endpoint: "", catalog: [plugin], connections };
}

test("personal installations never claim workspace access and only suggest permitted sharing", () => {
  const privateOnly = cardConnection(snapshot(mine), plugin);
  assert.match(privateOnly.message, /account only/);
  assert.doesNotMatch(privateOnly.message, /Share with workspace/);
  const permitted = cardConnection(snapshot({ ...mine, canShare: true }), plugin);
  assert.equal(permitted.personalTarget, true);
  assert.match(permitted.message, /Share with workspace/);
  const personal = cardConnection({ ...snapshot(mine), tenantId: "personal:me" }, plugin);
  assert.match(personal.message, /Share it separately/);
});

test("only enabled, connected workspace rows establish workspace availability", () => {
  assert.equal(cardConnection(snapshot(), plugin).personalTarget, true);
  for (const unavailable of [{ ...shared, enabled: false }, { ...shared, state: "needs-auth" as const }]) {
    const result = cardConnection(snapshot(mine, unavailable), plugin);
    assert.equal(result.personalTarget, false);
    assert.equal(result.connected, false);
  }
  const result = cardConnection(snapshot(mine, shared), plugin);
  assert.equal(result.personalTarget, false);
  assert.equal(result.connected, true);
  assert.match(result.message, /Connected in the selected workspace/);
});
