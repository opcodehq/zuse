# Hosted plugins and agent workspaces

The engine connects native and browser settings plus every agent's shared MCP tools to the hosted plugin API. The [Rust API with Executor v2](cloud-native-plugins.md) uses the actual pinned SDK with PostgreSQL persistence behind the management and tool contracts. Provider adapters do not receive cloud access tokens or plugin credentials. Session policy permits discovery in read-only chats but rejects external tool calls before sending a request. Plugin calls are not automatically replayed after an uncertain response.

## Owners: Personal and Workspace

Every plugin and MCP server has an owner. Personal plugins (`owner: "user"`) live in the account's `personal:<account>` tenant; workspace plugins (`owner: "organization"`) live in the `organization:<id>` tenant and serve every member with content access. Local command (stdio) servers are always personal and never reach the hosted API.

A workspace snapshot (`Plugins` `{action:"list", tenantId:"organization:…"}`) lists the workspace's plugins and the caller's personal plugins. Personal rows carry their own `tenantId`, so management requests for them (turn off, disconnect, add) go to Personal; `PluginState` reconciles them by re-reading the workspace snapshot. New connections started from a workspace view are created in Personal, so every member can add one and then share it. Workspace rows carry `sharedBy` (`{membershipId, name}`), `signIn` (`shared` or `member`) and permission flags (`canShare`, `canUnshare`, `canRemove`); `shadowed` marks a workspace plugin that a personal plugin with the same name overrides. Owners and admins (`canManage`) add, rename, turn off and remove workspace plugins; other members list them, share, make their own shares personal and sign in for them.

### Sharing

`{action:"share", tenantId:<workspace>, connectionId:<personal connection>, label, signIn}` moves a connected personal plugin into the workspace. The name must be non-empty, at most 80 characters, not generic ("MCP", "Plugin", "Tools", …) and unique in the workspace ignoring case and spacing (`validate_workspace_plugin_name`; codes `plugin_name_required|too_long|generic|taken`). The share dialog validates before sending and shows the service's code as a rename prompt. A custom server definition is copied (resealed) into the workspace.

The connection row moves with its sign-in: its sealed Executor reference stays bound to the sharer's personal tenant (`credential_tenant`), which is also the SDK owner used for every call, so nothing is re-encrypted and no member ever receives the credential. Sign-in modes, chosen at share time:

- **Shared account**: the sharer's sign-in serves everyone.
- **Each member signs in**: the workspace row becomes a credential-less entry; the sharer's sign-in becomes their own member sign-in (`parent_id` names the entry). Other members see "Needs connection" until they `connect` with `workspacePluginId`, which creates their own sign-in in the workspace tenant. Plugins without sign-in are always shared.

`{action:"unshare"}` (shown as "Make personal") moves the plugin back to the sharer's Personal. The sharer or an admin may do it while the sharer's own sign-in still serves it; other members' sign-ins of an "each member" plugin are revoked. Admins remove any workspace plugin with `disconnect`, which also revokes every member sign-in for it. Members disconnect only their own sign-in.

### When a sharer leaves

`zuse_cloud::plugins::member_departed(conn, owner, membership_id, user_id, at)` runs in the membership change's transaction (removal, or a role change to billing). Plugins they shared stay. A shared-account plugin that used their sign-in (shared from Personal, or connected/reconnected by them in the workspace) becomes `needs-auth` ("Needs connection") and can no longer be made personal; any member reconnects it with `connect` + `workspacePluginId`, and the new sign-in replaces the old one (which is revoked) while keeping the name and sharer. Their own sign-ins for "each member" plugins stop serving and are revoked by the plugin sweep. The function changes nothing when the plugin tables are not migrated.

### Which plugins a chat uses

A chat uses the workspace's plugins plus its creator's personal plugins; on a name clash the personal plugin wins. The API merges hosted personal and workspace plugins for organization identities (`PluginIdentity::personal`: the caller on desktop routes, the chat creator `sharingPolicy.creatorSubject` for cloud runtimes). Discovery entries name their `owner` and `plugin`. The engine adds the user's local servers and drops workspace discovery entries whose plugin name a local server uses.

A workspace profile binds new chats to its workspace; a personal profile binds new chats to Personal. `SelectPluginWorkspace` still saves which workspace Settings shows, but no longer decides a chat's plugins. Existing bindings are kept: chats bound to an organization keep it (and now also see the creator's personal plugins), historical Personal bindings stay Personal, including the legacy receipts recorded when a workspace profile first used them. Switching accounts cannot reuse a chat's binding.

Management, OAuth ticket completion, discovery, schema lookup and execution all retain their explicit workspace. Personal requests use `x-zuse-workspace: personal`. Organization requests use both the organization header and the versioned organization-workspace API route. An API deployment that does not understand that route rejects the request instead of executing it against Personal. The API authorizes membership and roles for each operation.

The membership lookup is optional metadata. An unavailable lookup preserves the authorized snapshot; it never changes an existing session's workspace or retries a tool in Personal. Account cancellation, sign-out and identity changes still abort or reject the request. Plugin responses are bounded, redirect forwarding is disabled, and another workspace's snapshot cannot replace the requested one.

The sharing columns are added by `plugin-migrate` (`0009_plugins.sql`); run it before deploying this version.

## Local stdio servers

Settings → Plugins → Add MCP server offers Remote and Local; new servers are created in Personal. Local ("Local command") takes a name and one "MCP configuration (JSON)" field, prefilled with `{"command":"","args":[]}`. It accepts a bare stdio server (`{command,args,env}`, optional `"type":"stdio"`) or `{mcpServers:{<exactly one entry>}}`; the name is always taken from the Name field. `LocalServerDraft` requires a non-empty command, `args` as an array of strings and `env` as string values, and reports any other shape with one "Enter a valid stdio MCP configuration…" message. Enter in the JSON field inserts a line break. Local servers cannot be shared.

`addLocalServer` never reaches the hosted API. The engine validates the request, starts the command with a cleared environment (a small allowlist plus the user's login-shell `PATH`, then the configured variables), and saves it only after MCP initialization and `tools/list` succeed. Servers are stored per account at `<data>/local-plugins/<sha256(subject)>.json` (directory 0700, file 0600, atomic replacement). A malformed file fails closed: nothing is listed, launched or overwritten. Replayed requests are deduplicated by `requestId`, writes are serialized and each account may keep 50 servers. Snapshots carry the command line but never environment values.

Local rows use `local-` identifiers. Removing, disconnecting or turning off such a row is handled by the engine and stops its process. Each enabled server runs lazily as one process group that is killed when it is turned off, removed, the account changes or the engine exits. Every chat on this computer sees its user's local tools through the same `plugins_list/search/schema/call` gateway tools: discovery merges hosted and local results and stays available if one source fails, while schema and call requests for `tools.local-…` addresses go to the local process. The read-only session refusal applies before any local call, uncertain call outcomes retire the process without retrying, and hosted runtimes never launch local servers.

## Verification and remaining acceptance

Three trusted-TLS contract scenarios exercise six simultaneous cross-workspace calls, scoped management/OAuth routes, membership choices, read-only policy, invalid scopes, mismatched responses, account switching during a request and cancellation without replay. Two SQLite scenarios cover migration, restart, stable workspace bindings and account isolation. Shared protocol and viewport regressions cover uncertain selection receipts and read reconciliation.

These are local contract and state scenarios. The current preview is signed out of the hosted account, so live account/organization authorization, actual Executor plugin execution across installed providers, OAuth renewal/revocation and physical Mac/Linux workflows remain acceptance requirements. Source/build checks do not establish those live results.
