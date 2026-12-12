# Agent-built MCP integrations

Status: partial implementation in `zuse/agent-built-mcp`. The implemented
foundation is generated HTTP API adapters hosted by Zuse and usable from desktop,
browser, cloud chats and automations. The requested product is a conversational
plugin builder with executable MCP servers, supporting skills, tested packaging
and secure connection. The adapter foundation alone does not complete that scope.

## Required completion criteria

The person describes the service and the jobs they want done in a normal chat.
The agent checks for an existing integration first. If none fits, it researches
the API, determines the necessary data and operations, and builds a private plugin
draft without asking the person to write configuration or arrange hosting.

A complete draft contains:

- A versioned plugin manifest and runnable MCP server implementation.
- Supporting skills explaining when and how to use the tools, including limits.
- Declared authentication requirements and network/tool permissions, with secret
  placeholders instead of credentials in source or chat.
- Reproducible build and test instructions, dependency pins, and test results for
  the exact artifact proposed for installation.

The builder must prove MCP initialization, discovery, schema validation and tool
execution against fixtures. Request-mapping fixtures are useful but insufficient
on their own. Authenticated acceptance then uses a secure connection flow and
non-mutating provider health checks; a failed check must remain visibly incomplete.

The chat presents the proposed capabilities, permissions and test status. The
person chooses **Connect**, completes any provider sign-in, and the tested version
becomes available to their desktop chats, cloud chats and automations. Installation
and authentication are separate persisted states. Server execution and plugin
files survive closure of the creation chat. No temporary worktree or agent session
may be required to keep an installed integration alive.

API-key and configured provider OAuth flows are part of this product scope.
Missing provider client registration is shown as a specific setup requirement;
the builder cannot manufacture credentials or claim the service is connected.
Existing remote MCP servers should use the established connection path. Generated
code needs managed execution isolated from the shared plugin backend. A local-only
server must state its device dependency instead of claiming cloud availability.

Personal installation is the default. Team distribution and public publication
are distinct actions, with an explicit user decision before publication. A draft
or successful test is never permission to publish publicly. Version updates retain
an active working installation until the replacement is tested and accepted.

Still missing from the current implementation: runnable plugin artifacts and
supporting skills, generated-code execution, provider OAuth configuration for
created integrations, and the package review/export/publication lifecycle. Existing
adapter validation, credential forms, persistent installation, ownership checks
and both clients' Connect cards remain the foundation for this work.

## Implemented flow

The agent's `plugins_create` tool accepts a name and an HTTP adapter definition.
It validates every tool and runs request-construction fixtures without network
access or credentials. Every tool needs a passing fixture. A passing definition
is saved as an immutable encrypted personal custom plugin and the calling chat
receives a Connect card. Changed definitions produce distinct revisions and never
replace a live connection. Repeating an identical creation returns the same draft.

Connect uses the existing secure key form, performs a bounded read-only GET
health check against the approved API origin, and installs the SDK-backed tools.
Definitions, grants and installation state persist independently of the creation
chat. Connecting a personal plugin does not make it available to workspace
chats or automations. Share it in the workspace's Plugins settings first.
`connected` reports installation status. `availableToChat` reports whether the
originating chat can use it. Existing disable, disconnect and removal flows apply. No database migration is added: definitions use `zuse_plugin_servers` and
connections use the existing encrypted Executor vault.

The browser now renders single `Connect` cards, including generated cards. New cards preserve any credential form or sign-in already in progress. Other
interactive specifications retain the existing source fallback. Newly published
native cards refresh the plugin catalog so a newly created draft is discoverable.

Supported adapters have a fixed public HTTPS origin, a fixed GET health path,
GET/POST/DELETE tools, typed path/query/body parameters and JSON results. Connection
authentication is either none or a key in a named header. Header values are never
part of the definition or fixtures. Existing DNS, redirect, response-size,
permission, tenant, revocation and definition-pinning boundaries still apply.

OAuth-only providers, including one-button Google sign-in, require separate
provider client configuration and are **not supported by this first version**.
Arbitrary generated source, local filesystem adapters, automatic replacement of
an installed revision, and cloud-to-computer routing are future work.

Example `plugins_create` arguments:

```json
{
  "name": "Reports",
  "adapter": {
    "origin": "https://api.example.com",
    "healthPath": "/me",
    "apiKeyHeader": "Authorization",
    "tools": [{
      "name": "read_report",
      "description": "Read a report by ID",
      "method": "GET",
      "path": "/reports/{id}",
      "readOnly": true,
      "parameters": { "id": { "kind": "string", "location": "path" } }
    }],
    "fixtures": [{
      "tool": "read_report",
      "arguments": { "id": "quarterly" },
      "expected": { "url": "https://api.example.com/reports/quarterly", "method": "GET" }
    }]
  }
}
```

Validation commands:

```sh
# Private SDK build uses its pinned Bun, independent of the browser's pin.
npx --yes bun@1.3.10 packages/executor-v2/build.mjs --check
npx --yes bun@1.3.10 test packages/executor-v2/src/adapter.test.ts
cargo test --locked --profile ci -p zuse-mcp generated_integrations_are_origin_bound_and_publish_a_connect_card
ZUSE_CLOUD_TEST_DATABASE_URL=postgres://...@127.0.0.1:5432/test \
  cargo test --locked --profile ci -p zuse-cloud --test postgres \
  native_plugins_generated_adapters_build_connect_restart_and_remove -- --ignored
# In apps/web-solid, with Bun 1.4.4:
bun run typecheck
bun run lint
bun run test
# With a Vite dev server running:
ZUSE_WEB_TEST_URL=http://127.0.0.1:5173 node e2e/plugin-connect.mjs
```

The remaining sections record the broader design and acceptance requirements;
items beyond the implementation scope above remain planned.

## Product behavior

A person asks in an ordinary Zuse chat: “Build me a Search Console integration.”
The agent researches the API, builds the integration, runs contract tests, and
presents a persistent card with the integration's name, tools, permissions and a
**Connect** button. The person signs in using a secure browser flow. Zuse installs
the tested version, and tools become available through the existing plugin
gateway in desktop chats, cloud chats and automations.

The person does not copy JSON, run a terminal command, find a hosting provider,
or keep the creation chat running. Installing an existing MCP endpoint remains
the existing Add MCP server flow; this feature creates an implementation when
there is no endpoint to connect.

Support both desktop and cloud from the first complete release. A managed cloud
integration is the default on both clients: desktop callers use the same hosted
plugin gateway as cloud callers, so closing the desktop app does not take it
offline. For an integration that needs local files, commands, or a private
network, offer a separate **This computer** installation. That instance is
available while that computer is online; cloud callers must receive an explicit
unavailable result if it is offline. A local installation must never silently
become a cloud installation or upload its data.

## Existing foundations and missing work

- `crates/mcp/src/tools.rs`: `plugins_connect` publishes a `Connect` card for a
  catalog entry. It does not create an integration or deploy code.
- `crates/ui-block` and `crates/viewport/src/ui_block/connect.rs`: live connection
  cards can reuse the existing account sign-in and plugin status behavior.
- `crates/protocol/src/plugins.rs`: custom remote endpoints and local commands
  already have management contracts. Neither represents a source artifact or a
  deployment owned by Zuse.
- `crates/plugins/src/local.rs`: account-bound local MCP processes already have
  launch, discovery and cleanup behavior.
- `crates/cloud/src/plugins.rs`: hosted connections already have tenant binding,
  encrypted credentials, definition pinning and sharing.
- `crates/cloud-runtime/src/plugins.rs`: cloud callers use renewable runtime
  credentials. Generated integrations must go through this authority too.
- `packages/executor-v2/src/bridge.ts`: the current bridge executes declarations
  for remote MCP endpoints. Its private Bun worker has access to shared backend
  services; it is not an isolation boundary for agent-authored source.

Do not add user-source evaluation to that shared worker. A generated server
requires its own isolated execution environment or a bounded declarative adapter
interpreter. Merely extending `plugins_connect` with a URL would leave the main
user request unsolved.

## Creation and installation

1. The agent receives `create_mcp_integration` with the requested capabilities,
   target (`managed` or `computer`), source files, tool schemas, outbound domains,
   authentication requirements, and fixture tests. The authenticated engine
   supplies account, workspace and originating chat; the agent cannot choose
   another owner.
2. Creation stores an immutable draft revision and starts a build. Dependencies
   are pinned. No connection credentials are available during build or fixture
   tests. The result records artifact digest, tool schemas and a test report.
3. The agent can inspect build status and replace the draft. A failed build
   returns bounded diagnostics and never produces an installable revision.
4. A successful revision publishes a live card. It shows capabilities, read and
   write access, execution location, requested domains, and whether authentication
   or external provider setup is still required. The button is enabled only for
   the exact revision that passed validation and tests.
5. Clicking Connect starts authentication using the existing trusted account UI.
   Keys are entered there; OAuth completes in the browser. Neither credentials
   nor credential-bearing callback URLs appear in the transcript or source.
6. Zuse performs authenticated discovery and a non-mutating health check before
   activating the installation. Activation atomically pins the connection to the
   tested digest and records the installation result. Failed authentication or
   health checks retain the draft with a retryable state.
7. After activation, the existing `plugins_list/search/schema/call` gateway
   exposes the tools. The creation chat can close. Repeated clicks reconcile the
   same installation attempt rather than creating duplicate connections.

An agent may create and revise drafts; activation belongs to the user-facing
button. Persist the draft separately from its chat card so a refreshed page,
another device, or a restarted application can reconcile its state.

## Execution model

For the first release, support generated HTTP API adapters using a validated
declaration: input/output schemas, method, fixed origin, path parameters, query
parameters, JSON body mapping and credential references. This covers many API
integrations without executing arbitrary source in a shared service. Expose the
adapter through the existing MCP gateway. Make its supported operations explicit;
do not claim every MCP server can be generated by this interpreter.

For integrations requiring custom code, build a versioned artifact and run it in
an isolated runtime with CPU, memory, output and wall-clock limits. No cloud API
environment, database connection, filesystem mount, or unrelated tenant secret is
inherited. Network requests pass through the existing public-destination egress
policy, narrowed to the approved domains. Redirects cannot expand that policy.
Use a credential broker to apply the approved connection's credentials to
approved provider requests rather than exposing a general vault to generated
code. Credential resolution and tool execution both use the pinned revision.

Local installations use a managed artifact directory and the existing local
process lifecycle. Build output must not refer to the creation chat's temporary
worktree. Local access and the command being installed are visible on the card.
Cloud-to-computer invocation, when supported, must bind the installation to a
specific authorized device and use the existing device task authority; it cannot
reuse a local plugin identifier as a hosted endpoint.

## Authentication and the one-button promise

The normal successful path is **Connect → provider sign-in → ready**. User
consent at the provider remains part of that path. A generated server does not
automatically provide OAuth client registration, provider verification, API
enablement, or access to the person's account.

Search Console is the acceptance example: list accessible properties, query
search analytics by date/query/page/device/country, and inspect sitemaps using a
read-only connection. Establish Zuse-managed provider OAuth configuration before
advertising one-button Google setup. If that configuration is unavailable, show
**Provider setup required** with the actual unmet requirement; do not present a
successful connection or redirect the person to an unrelated integration.

Provider-specific behavior and current scopes must be checked against official
documentation during implementation. They are not established by this proposal.

## Persisted records and lifecycle

- Definition: owner, identity, name, target and creation chat.
- Revision: immutable manifest/source digest, build state, artifact, tool schemas,
  network permissions, authentication requirements and test report.
- Installation: definition and pinned revision, account/workspace, execution
  location, connection reference, state and last health result.
- Attempt: idempotency key, exact revision, current build/auth/activation state
  and expiry. Authentication cancellation or expiry never activates a revision.

Build states: `draft → building → testing → ready`, with `failed` and `cancelled`
terminal states for each attempt. Installation states: `needs-setup`,
`needs-auth`, `activating`, `connected`, `needs-attention`, `disabled`, `removed`.
Keep build and installation states separate: tested code can still need sign-in.

Updates create another revision; they never overwrite an active artifact. Scope,
domain, or tool permission expansion requires another explicit installation
decision. Failed updates leave the active revision usable. Rollback selects a
previous tested revision without silently reusing incompatible credentials.
Removal fences new calls, stops execution and revokes the installation's grants;
it does not delete a shared definition another installation uses.

## Delivery and verification

Implement as one feature across the following boundaries, and keep it unavailable
until the complete path works:

1. Shared revision/installation contracts, declaration validation and persistence.
2. Adapter execution through the existing permission and credential authority,
   with isolated builds for any supported custom-code execution.
3. Agent draft/build/status tools; fixture execution and reproducible reports.
4. Persistent installation card and authentication on desktop and browser.
5. Activation, gateway discovery, updates, disable/remove and automation access.
6. Search Console acceptance with actual provider configuration and consent.

Required behavior tests:

- A generated fixture integration is created from a desktop chat and a cloud
  chat, then called from desktop, cloud and an automation after the creation chat
  closes. Account and organization ownership follow the existing plugin rules.
- No external mutation is invoked by fixture tests, discovery or health checks.
  Read-only chat policy is still enforced for real calls.
- Connection failure, cancelled sign-in, expired callback, duplicate clicks,
  restart during activation, stale cards and superseded revisions reconcile
  without duplicate connections or activating a different artifact.
- Another tenant cannot inspect artifacts, activate drafts, borrow credentials,
  invoke a deployment or read test reports. Revocation fences in-flight work.
- Build and execution limits terminate CPU loops, oversized responses and stalled
  requests. Private destinations, redirects and unapproved domains are rejected.
- An update expanding scopes or domains cannot activate with an old approval.
  A failed update preserves the active installation; rollback is reproducible.
- A local installation survives removal of the creation worktree. Offline device
  behavior is explicit, and disabling/removing it stops the process.
- Windows, macOS and Linux desktop clients and the browser show the same managed
  installation state. Record platform-specific local process verification
  separately from hosted adapter verification.

Do not call the feature complete based only on a protocol test, a rendered
Connect card, generated source files or a locally running fixture server. The
release criterion is an authenticated tool call from both desktop and cloud,
including an automation, against the same installed tested revision.
