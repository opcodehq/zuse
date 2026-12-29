import { test } from "node:test";
import assert from "node:assert/strict";
import { parsePhoneWidget } from "./phone-widget";

const spec = (widget: unknown) => `root = PhoneWidget(${JSON.stringify(JSON.stringify(widget))})`;

test("reads a widget as the engine saved it", () => {
  const widget = parsePhoneWidget(spec({ id: "widget-1", title: 'The "big" list', chatId: "chat", updatedAt: 1, items: [
    { type: "row", items: [{ type: "number", value: "3", label: "Open", tone: "bad" }] },
    { type: "gauge", label: "Tests", value: 0.756 },
    { type: "list", items: [{ text: "Fix the login page", done: false, link: "https://example.com/1" }] },
    { type: "button", label: "Ask" },
  ] }));
  assert.equal(widget?.title, 'The "big" list');
  assert.deepEqual(widget?.items.map(item => item.type), ["row", "gauge", "list", "button"]);
  assert.equal(widget?.items[1]?.type === "gauge" && widget.items[1].text, "76%");
});

test("leaves out what it does not know and links a browser should not open", () => {
  const widget = parsePhoneWidget(spec({ title: "Newer", items: [
    { type: "map" }, { type: "text", text: "Known", tone: "sparkling" },
    { type: "button", label: "Go", link: "javascript:alert(1)" },
  ] }));
  assert.deepEqual(widget?.items, [
    { type: "text", text: "Known", style: undefined, tone: undefined },
    { type: "button", label: "Go", link: undefined },
  ]);
});

test("ignores other blocks and broken widgets", () => {
  for (const other of ['root = Connect("tools")', 'root = PhoneWidget("{")', 'root = PhoneWidget("{}")', spec({ title: "x" }) + "; alert(1)"]) assert.equal(parsePhoneWidget(other), null);
});
