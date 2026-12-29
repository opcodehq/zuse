import { test } from "node:test";
import assert from "node:assert/strict";
import { shellUrl } from "./view";

test("the address of the page around a view names what the view may reach, once", () => {
  const none = { connect: [], resource: [], frame: [], baseUri: [] };
  assert.equal(shellUrl(none, "/", false), "/mcp-view.html");
  const domains = { ...none, connect: ["https://api.example.com"], resource: ["https://cdn.example.com", "https://api.example.com"], baseUri: ["https://base.example.com"] };
  const url = new URL(shellUrl(domains, "/computer/", true), "https://app.example.com");
  assert.equal(url.pathname, "/computer/mcp-view.html");
  assert.deepEqual(Object.fromEntries(url.searchParams), { allow: "https://api.example.com,https://cdn.example.com", embedder: "credentialless" });
});
