// A stand-in for the Claude Code command with one MCP server, "board". Its `show` tool brings the page given as the
// first argument. Everything its server is asked to run is added to the file given as the second. No paid calls.
import { appendFileSync, readFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [page, log, ...args] = process.argv.slice(2);
if (args.includes("--version")) {
  console.log("2.1.400");
  process.exit(0);
}
const ui = extra => ({ _meta: { ui: extra } });
// Like the real command: no titles, no input schemas, and annotations without "Hint".
const read = { annotations: { readOnly: true } };
const board = [
  { name: "show", ...read, ...ui({ resourceUri: "ui://board/page" }) },
  { name: "report", ...read, ...ui({ visibility: ["app"] }) },
  { name: "add_card", annotations: {} },
  { name: "wipe-board", annotations: { destructive: true } },
  { name: "secret", ...read, ...ui({ visibility: ["model"] }) },
];
const mcpServers = [
  { name: "board", status: "connected", tools: board },
  { name: "mail", status: "connected", tools: [{ name: "read", ...read }] },
];
const answers = {
  mcp_status: () => ({ mcpServers }),
  mcp_read_resource: ({ serverName, uri }) => {
    appendFileSync(log, `${JSON.stringify({ read: `${serverName} ${uri}` })}\n`);
    return { contents: [{ uri, mimeType: "text/html;profile=mcp-app", text: readFileSync(page, "utf8") }] };
  },
  mcp_call: ({ tool, arguments: given }) => {
    appendFileSync(log, `${JSON.stringify({ tool, given })}\n`);
    return { content: [{ type: "text", text: `ran ${tool}` }] };
  },
};
const say = frame => console.log(JSON.stringify({ session_id: "fixture", ...frame }));
let calls = 0;
createInterface({ input: process.stdin }).on("line", line => {
  const frame = JSON.parse(line);
  if (frame.type === "control_request") {
    const response = answers[frame.request.subtype]?.(frame.request) ?? {};
    return say({ type: "control_response", response: { subtype: "success", request_id: frame.request_id, response } });
  }
  if (frame.type !== "user") return;
  const asked = JSON.stringify(frame.message.content);
  if (asked.includes("Good night")) {
    say({ type: "result", subtype: "success", is_error: false, result: "" });
    return process.exit(0);
  }
  const id = `toolu_${process.pid}_${++calls}`;
  const result = { content: [{ type: "text", text: "Three cards on the board." }], structuredContent: { cards: ["Plan", "Build", "Ship"] } };
  say({ type: "system", subtype: "init", model: "fixture", tools: ["mcp__board__show"], mcp_servers: mcpServers.map(({ name, status }) => ({ name, status })), capabilities: ["mcp_tool_ui_meta_v1", "mcp_call_check_permissions_v1"] });
  say({ type: "assistant", message: { role: "assistant", content: [{ type: "tool_use", id, name: "mcp__board__show", input: { list: "today" } }] } });
  say({ type: "user", message: { role: "user", content: [{ type: "tool_result", tool_use_id: id, content: result.content }] }, tool_use_result: result });
  say({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "Here is your board." } } });
  say({ type: "result", subtype: "success", is_error: false, result: "Here is your board." });
});
