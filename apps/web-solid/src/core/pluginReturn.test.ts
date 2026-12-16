import assert from "node:assert/strict";
import { test } from "node:test";
import { takePluginReturn } from "./auth";

const at = (href: string) => {
  const url = new URL(href), shown: string[] = [];
  Object.assign(globalThis, { history: { replaceState: (_: unknown, __: string, next: string) => shown.push(next) } });
  return { location: url as unknown as Location, shown };
};
test("a finished plugin sign-in yields its ticket once and leaves the address", () => {
  const { location, shown } = at("https://code.example/app/?plugin_ticket=t1&plugin_tenant=organization%3Aorg_1&plugin=Linear&keep=1#x");
  assert.deepEqual(takePluginReturn(location), { plugin: "Linear", done: { tenantId: "organization:org_1", ticket: "t1" } });
  assert.deepEqual(shown, ["/app/?keep=1#x"]);
});
test("a canceled sign-in has nothing to finish", () => {
  const { location, shown } = at("https://code.example/?plugin_error=cancelled&plugin=Linear");
  assert.deepEqual(takePluginReturn(location), { plugin: "Linear", done: null });
  assert.deepEqual(shown, ["/"]);
});
test("other addresses are left alone", () => {
  const { location, shown } = at("https://code.example/?code=a&state=b");
  assert.equal(takePluginReturn(location), null);
  assert.deepEqual(shown, []);
});
