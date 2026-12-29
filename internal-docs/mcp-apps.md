# Views from MCP servers

A tool of an MCP server can bring an interactive page. Zuse shows it in the chat, under the tool call, on desktop and web. It follows the open MCP Apps standard, version `2026-01-26` (<https://github.com/modelcontextprotocol/ext-apps>).

## What happens

1. The agent calls a tool. The driver passes the call on, and the tool's whole reply as `AgentEvent::McpToolReply`. That event never leaves the engine.
2. `Captures` (`crates/engine/src/mcp_apps.rs`) asks the agent for the tool's definition. If it links a `ui://` page, it reads the page through the agent too.
3. The engine keeps a `Snapshot` in a folder of the chat, next to the attachments: page, domains, definition, arguments and result, under a random id. A chat's document only gets a small `mcpApp` part after the tool part. The phone apps leave it out, and older clients don't know it: both show the plain tool call.
4. A client opens the part with `OpenMcpApp`. It gets the snapshot in pieces and then whether the server can be reached. `CallMcpApp` runs a tool or reads a resource.

A view is live while the agent that made it still runs, because the agent holds the connection to the server. An idle agent is closed after 45 seconds, or five minutes after someone last opened a view of its or used one. After that, the page still starts with its last result and is marked "Not live".

## Which agents

| Agent | How | Needs |
| --- | --- | --- |
| Claude Code | `mcp_status`, `mcp_read_resource` and `mcp_call` on its control channel | The capabilities `mcp_tool_ui_meta_v1` and `mcp_call_check_permissions_v1` (checked with 2.1.358) |
| Codex | `mcpServerStatus/list`, `mcpServer/resource/read` and `mcpServer/tool/call` | The extension `io.modelcontextprotocol/ui`, which Zuse announces (checked with 0.179.0) |

The others don't pass on a tool's page. Their tools show the normal result.

## Where the page runs

There are three layers, and only the innermost holds the server's code:

- **The client** (`apps/web-solid/src/features/mcp-app`, `crates/ui/src/mcp_app`) decides when a view runs, frames it and carries out what the person agreed to.
- **The shell** (`crates/mcp-apps/src/shell.html`) is Zuse's own page in a sandboxed frame without an origin. It speaks the standard with the page and asks the person.
- **The page** is a frame inside the shell, again without an origin.

The page and the shell can't read each other, and neither can read the app. On the web the shell is its own file, `/mcp-view.html`, because a frame made from a string would inherit the app's stricter policy. On desktop, a server on `127.0.0.1` serves one view to its own browser surface, at an address the shell doesn't learn.

### What the page can reach

`Domains` turns the resource's `_meta.ui.csp` into rules. Only public `https` and `wss` addresses count; local names and private addresses are dropped. The rules apply twice:

- a content security policy in the shell, which every frame below it inherits
- a `Connection-Allowlist` header on the shell, which Chromium also applies to navigation, prerendering and similar ways out

A page that loads a second time has gone somewhere else, so it is removed. Camera, microphone, location and clipboard are never granted, whatever the resource asks for.

Known gap: in Chromium, a frame the page puts inside itself can still create a peer connection and send a STUN packet. It can't read anything of the app's, and other traffic stays blocked. Blocking it with the header crashes the tab in Chromium 153.

### What the shell adds to a page

- Chromium starts no module worker from a `blob:` address in a page without an origin. The shell starts it from a `data:` address instead, which keeps the page's rules.
- Browsers put white behind a page that doesn't say it can be dark. The shell says it, unless the page decides itself.
- Agents don't always report a tool the way the standard has it, and a page's SDK refuses to start over one wrong field. `tool::standard` and `result::standard` put that right.

Known gap: a page can't see a web address of its own, only `about:srcdoc`. Libraries that compare addresses with it can fail. The globe in the standard's `map` example stays empty for that reason. Giving the page an address would mean it no longer inherits the shell's policy.

### What the page can do

The engine takes only the part's id, so a caller can't name a server. `act` then decides:

- Tools the server keeps for the model, and tools that aren't the server's, are refused.
- In plan mode only tools marked `readOnlyHint` run.
- Any other tool needs a yes, at every access level. "Always allow here" lasts until the page is unloaded. It isn't offered for tools marked `destructiveHint`. The standard says to assume that mark when a tool has none, but Claude Code reports "not destructive" the same way as no mark, so the choice would then be gone for every tool there. The first call always asks.
- The person's own rules for the agent apply on top. A tool they always want to be asked about asks each time, whatever they allowed here. Claude Code applies its rules itself; for Codex, the driver reads `approval_mode` from its settings.

Links, messages, files and full screen need a recent click on the page. The first three also need a yes, which shows exactly what will happen. After a no, nothing is asked for six seconds, and then only after a new click.

The page decides when a question comes up, so it could try to put "Allow" under a pointer that is already clicking. The shell prevents that:

- While a question is open, it stays where it is. The page's height, full screen, Escape and the wheel wait for the answer.
- Its buttons work after one second without a click on it. A click that comes earlier starts that second again. When the pointer enters the question, or the question scrolls under it, the buttons wait again.
- A message is shown whole, without characters nobody can see. One longer than 4,000 characters is refused. In a tool's arguments, such characters are written out.

`ui/update-model-context` isn't supported and isn't announced.

A page could also take the keyboard while someone types in the composer, and read the rest. On the web, `focus.ts` gives it back unless they clicked in the page or went there with Tab. On desktop a page is its own surface and never gets the keyboard by itself.

Known gap: on the web, a page can scroll the chat to itself.

## Long chats

A view runs only near the visible part of the chat: one screen above and below on the web, the list's own margin on desktop. Beyond that the page gets a second to finish and is dropped. Its height is remembered, so the chat doesn't move when it comes back. It starts again from its last result, so what someone typed into it is gone. A view in full screen keeps running.

Views are deleted with their chat. A copy of a chat gets its own copy of each view.

A page may be 5 MB, a snapshot 9 MB. A tool whose page is too large or arrives too late shows its normal result.

## Testing

- `cargo nextest run -p zuse-mcp-apps`, and `-p zuse-engine mcp_apps`
- `bun e2e/mcp-app.mjs` in `apps/web-solid`: a real engine, a stand-in agent and `fixtures/mcp-hostile.html`, a page that tries each way out
