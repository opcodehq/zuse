# Cloud model catalogs

Research date: 2026-12-12. The behavior below describes the checkout before this
change. A model release announcement alone does not establish availability to a
particular connected account; the provider's live discovery response does.

## Why new models disappear in cloud chats

The cloud picker is a list of model metadata captured when a managed base was
certified. The CLI and model service have separate release cycles, but the
application currently treats that certification snapshot as an installation
allowlist. Updating a CLI by itself therefore does not refresh the picker or
authorize a newly available model.

`crates/cloud/src/routes.rs::context` builds `agentCatalog` and
`providerAgentCatalogs` through `managed_launch_catalog_for` and
`provider_launch_catalogs_for`. The latter reads verified `cloud_managed_bases`
runtime manifests, newest first, validates them, filters by provider capability
and connected harness, and copies each harness's stored `catalog`. Owner staging
pins substitute the exact candidate catalog; an unusable pin does not fall back
to another base. See `crates/cloud/src/managed_bases.rs` and its `candidate/`
module. The engine forwards these fields in `crates/engine/src/cloud.rs`.

Each managed release contains an artifact ID, runtime compatibility manifest,
harness release/version/digest and `CloudAgentModels` for each harness. For a
concrete example, `crates/cloud/src/certification/fixtures/e2b-candidate.json`
contains a fixed Codex list with `gpt-6.1-sol` as default, and fixed Claude and
Grok lists. The artifact digest/certification report binds this metadata to a
particular release. Claude's curated base catalog also comes from
`crates/cloud/src/model_catalog.rs`, `crates/providers/src/claude/catalog.rs`,
and `infra/cloud/managed-base-claude-catalog.json`. None of those static lists
automatically acquires a provider's newly released model.

There are several independent enforcement points, so changing only the picker
cannot fix execution:

- Base selection checks model membership in `managed_bases.rs`,
  `managed_bases/admission_validation.rs`, `managed_bases/candidate.rs`, and
  `managed_bases/candidate/admission.rs`.
- `runtime/task_commands/initial.rs` seals a task policy from release catalogs
  and resolves the initial model against it. `task_commands/admission.rs`
  resolves later run models and validates reasoning/options against the policy.
- `crates/cloud/src/runtime.rs` supplies that policy as `managedAgentCatalogs`
  in authenticated bootstrap data. Guest
  `crates/cloud-runtime/src/engine/binding/agent.rs` checks installed agent and
  model membership again before execution.
- `apps/cloud-runtime/src/main.rs` and `early_start.rs` call registry
  `pin_models`. `crates/engine/src/registry.rs` and `model_catalogs.rs` return
  pinned models before attempting discovery in the managed catalog paths.

## What local discovery and the adapters already support

Local engine `crates/engine/src/model_catalogs.rs` persists successful discovery
under `model-catalogs/<harness>/<context-hash>.json`. Context includes binary
version and credential identity. It refreshes in the background when returning a
cached list, rejects a changed context, and does not revive stale catalogs after
authentication failures. Execution leases prevent discovery racing a CLI swap.

The Codex adapter (`crates/providers/src/codex/mod.rs::discover_models`) starts a
short-lived `codex app-server`, initializes it, authenticates with the selected
credential resolver, and paginates `model/list` with `includeHidden:false`.
It deduplicates model IDs and uses the reported default, reasoning levels and
options. The successful signed-in response is authoritative rather than the
static fallback. Claude's adapter uses its initialized runtime response and
appends discovered concrete IDs to the curated catalog while retaining curated
labels/options; see `claude/mod.rs` and `claude/catalog.rs`.

The cloud API already has selected-account discovery machinery in
`crates/cloud/src/connections/discovery.rs` (and `discovery/grok.rs`), using a
private temporary home and production harness credentials. However, the Codex
entry point explicitly requires staging and the `zuse_staging` schema. It is an
operator discovery tool, not a production picker refresh path today.

The execution adapters do not require a model to be compiled into the adapter.
Codex puts the requested string into `thread/start` and `turn/start` JSON.
Claude passes it via `--model` and `set_model`; an explicit long-context option
can add the CLI's `[1m]` suffix. See `crates/providers/src/codex/mod.rs` and
`crates/providers/src/claude/mod.rs::model_arg`. The earlier application checks,
not these string transports, cause rejection against old base catalogs.

Upstream Codex's [model manager](https://github.com/openai/codex/blob/main/codex-rs/models-manager/src/manager.rs)
uses a remote models endpoint, bundled fallback and a `models_cache.json` file
under Codex home (normally `~/.codex`), with a 300-second default cache lifetime.
Its explicit model-selection path preserves a supplied model string; listing
and selecting are separate operations. The [cache implementation](https://github.com/openai/codex/blob/main/codex-rs/models-manager/src/cache.rs)
also binds entries to client version and identity. The [CLI reference](https://learn.chatgpt.com/docs/cli/reference)
documents `--model`/`-m` as a string override of configuration. Backend support
and account permissions still determine
whether inference succeeds.

The official [Claude Code model configuration documentation](https://code.claude.com/docs/en/model-config)
documents aliases and full model IDs through `--model`, settings and environment
variables. It also documents minimum CLI versions for some models. Therefore
passing through a new ID is necessary, but an incompatible old CLI may still
need an application-managed update.

## In-place CLI and runtime updates already exist

The runtime and agent CLIs are independently updatable. They do not need a new
base image for each version. This is implemented, rather than merely a plan:

- `crates/cloud-runtime/src/updates/agent.rs` polls for signed runtime updates
  every ten minutes, supports immediate poll requests, stages verified artifacts
  and waits for safe activity boundaries. Root-owned installations use the
  supervisor/helper swap path in `infra/cloud/runtime-update.py`; other supported
  layouts have their own verified adoption path. See
  `infra/cloud/RUNTIME_RELEASES.md`.
- `crates/cloud-runtime/src/harness_updates/agent.rs` polls for signed CLI
  bundles every ten minutes. It waits until a turn completes, or two minutes of
  idle time after start/wake, before downloading. It checks staged adoption
  boundaries every two seconds. `store.rs` installs versions side by side and
  supplies an executable source resolved by adapters at spawn time.
- Server `crates/cloud/src/runtime/harness_updates.rs` selects offered bundles by release
  channel, architecture, adapter/state-format compatibility and failure history.
  Operator signing, registration and promotion remain required. The hourly
  `.github/workflows/harness-releases.yml` only discovers upstream candidates;
  it does not install/promote them. See `infra/cloud/HARNESS_BUNDLES.md`.

An old runtime lacking the update capability does not run these pollers. An
operator must publish a compatible signed runtime/CLI release before a computer
can receive it; source changes alone do not update deployed computers.

The message that a managed installation cannot self-update refers to the agent
process's installation ownership and autonomous updater, not a lack of platform
updates. The immutable harness release is operator-owned; bundle-launched Claude
gets `DISABLE_AUTOUPDATER=1 DISABLE_UPDATES=1`, Grok uses `--no-auto-update`, and
the Codex app server does not self-update. See `infra/cloud/HARNESS_RELEASES.md`
and `HARNESS_BUNDLES.md`. Updates belong to the signed platform updater, not a
shell command suggested or executed by the model.

## Smallest robust separation

Keep the certified base's installed-harness and runtime capability guarantees.
Merge live, account-scoped discovery into its catalog without changing the base
artifact. Retain certified defaults/metadata, deduplicate IDs, and identify
additional rows subtly as new. Model IDs are remote service identifiers, not
files installed in the machine image. A sealed task policy may authorize a live
model without claiming that the base certification tested that model.

Discovery must use the same connected account as execution. Do not merge across
tenant/connection/credential epochs, leak credentials into reports, or let a
workspace report expand another workspace's permissions. Cached fallback must
remain bounded to that account. Workspace model restrictions and installed-agent
checks remain authoritative; credits models have a separate billing/catalog
contract and must stay outside this merge. See
`crates/cloud/src/routes/workspace_model_controls.rs`,
`crates/cloud/src/connections/model_controls.rs`, and runtime grant policy checks.

Tools can offer new models on old machines by fetching model metadata at runtime,
passing the selected ID to an already compatible CLI, and independently
delivering a newer CLI when its protocol/model support requires it. This is an
architectural inference from the provider and platform mechanisms above; no
claim about another tool's undocumented internals is needed.

## Live CLI catalog change and deployment

The launch-context API uses the first member-visible connected account for each
provider, in the same personal/member-first ordering as the picker. When a
capable native runtime is published for the base architecture, OpenAI and Grok
inventories come directly from the shared native discovery implementation; their
new chats execute under Zuse. Claude uses live authority-CLI discovery. Without
the native capability, the legacy Codex CLI path remains available. It merges
additional IDs into each eligible certified provider catalog. Certified labels,
defaults and option metadata remain unchanged; added rows have a `New`
description. Other CLI harnesses retain their static fallback catalogs.

Successful API discovery is cached for sixty seconds by owner, connection, agent
and credential authority epoch. A probe checks that epoch again before caching.
One probe per key can run at a time. Context requests wait at most two seconds
per probe; a slow probe completes in the background for the next refresh.
Failure preserves the certified fallback. Each probe uses a private temporary
home and selected credentials; database connection variables are cleared from
its child environment.

Base selection now verifies installed harness support independently of model
membership. API admission accepts a well-formed new ID, and the authenticated
guest binding passes it through unchanged while retaining installed-agent and
sealed-command checks. Certified model reasoning/options remain validated;
unknown-model reasoning is delegated to the CLI, while options are restricted
to the installed harness catalog's known option keys and choices. The guest no
longer pins discovery to the base snapshot, so its connected picker can also
discover through the installed CLI.

Workspace restrictions remain in the existing execution paths. Organization
API keys use the inference proxy (`crates/cloud/src/runtime/grants.rs`), which
calls model-policy checks for each inference request. Non-proxied raw keys still
pass `require_raw_grant_policy`; restricted raw keys require the proxy instead.
The change does not modify credits catalog or billing selection.

Deploy a signed runtime release containing the guest binding/discovery changes
first, so existing computers can adopt it through the runtime updater before
new model IDs are admitted. Then deploy the API changes with the authority CLI
binaries configured (`ZUSE_AUTH_CODEX_BINARY`, `ZUSE_AUTH_CLAUDE_BINARY`) and the
existing auth driver. An API deployment alone leaves older running guests with
their previous static-list rejection. If an authority or guest CLI is too old
for a model, separately release a newer authority CLI or a compatible signed CLI
bundle through the existing update pipeline. This change does not automatically
promote upstream releases, bypass signed-bundle compatibility checks, or ask an
agent to update itself. No new base image is required.

## Native cloud execution: separate provider login from agent execution

The cloud catalog repair above also serves legacy chats. The new-chat routing
contract is narrower: OpenAI and Grok models run through `HarnessId::Zuse` on a
capable hosted engine, using the workspace's existing connected Codex/Grok
accounts. Claude continues through Claude Code. Existing cloud Codex/Grok
conversations retain their original CLI execution and state; discovering a newer
model must not silently migrate their conversation runtime. Credits inference
remains a separate catalog and billing route.

The local implementation reused is `crates/engine/src/harness_local.rs`,
integrated by `harness_models.rs` and `native_harness/mod.rs`. It discovers model
metadata through `HarnessRegistry::discover_models_force` and obtains active CLI
tokens through `AgentAccounts`. Hosted engines use the same native model loop
with an injected `HostedModels` implementation, `NativeModels` in
`crates/cloud-runtime/src/native_models.rs`. Its inventory is discovered directly
from the provider account endpoints; its credentials come from sealed workload
grants. It creates no desktop Zuse account session or local OAuth vault.

Implementation paths:

- `EngineCore` creates `HarnessModels` and registers the native harness in
  `crates/engine/src/lib.rs`. `HarnessModels` owns a shared `Arc<Transport>`;
  `install_hosted` installs the resolver once before execution, retaining the
  native harness's existing clone. `apps/cloud-runtime/src/main.rs` installs
  `NativeModels` when the sealed bootstrap has a `zuse` catalog. The registry
  already contains the native harness on hosted engines.
- `harness_local.rs` supplies the correct CLI OAuth native routes: Codex uses
  `chatgpt.com/backend-api/codex/responses` with `Authentication::CodexOauth`;
  Grok uses `cli-chat-proxy.grok.com/v1/chat/completions` with `GrokOauth`.
  The generic `ModelConnections`/`ModelAccounts` route is a distinct registered
  direct-token-sharing flow (`api.openai.com` / `api.x.ai`), and cannot safely be
  substituted for those CLI tokens. See `crates/harness/src/transport/mod.rs`.
- The hosted resolver uses `ProviderBroker` in
  `crates/cloud-runtime/src/grants.rs`. It opens sealed workload credentials,
  renews them through the existing authority and retains workspace/account/key/
  generation binding and secret redaction. Subscription, API-key and proxy
  grants require their matching native routes; provider token kinds cannot be
  treated interchangeably.
- `cloud_computers::AgentId` currently describes provider connections, with
  `Codex` and `Grok` identities used throughout connection/grant selection.
  Execution `HarnessId::Zuse` is a different choice. The sealed launch/task policy
  preserves the provider agent and adds a native execution catalog. In particular,
  `runtime/grants/agents.rs::bind_task_agent_tx`, task `Policy::catalog_for`,
  and guest `engine/binding/agent.rs` must agree on it.
- `native_harness/mod.rs::options` requires the selected qualified ID in the
  live native inventory. The picker, API policy and hosted resolver must use
  the same ID prefix: `cloud/codex/<model>` or `cloud/grok/<model>`. A bare legacy
  CLI ID does not select a native model. `cloud_catalog::native_provider` resolves
  the credential provider without conflating it with the execution harness.

The runtime advertises `rust-native-models-v1` from
`cloud-runtime/src/identity.rs::bootstrap_capabilities`.
`cloud/src/model_catalog.rs::native_models_available` checks for a published
capable release in the deployment's channel before exposing native launch rows.
`runtime/task_commands/admission.rs` checks the serving computer's capability,
and `runtime/mailbox.rs` also holds the initially admitted native command until
the runtime is capable. `runtime/runtime_updates.rs::demand_runtime_update`
requests the existing signed update path when needed.
A fresh computer initially boots its base runtime, even when a newer release is
available: hold native execution until the capable runtime is attested rather
than assuming that registering a release upgraded the base. An unsupported
runtime must not receive an executable Zuse command. These are deployment and
acceptance requirements for native cloud routing, separate from live CLI catalog
refresh.

### Direct inventory endpoints for hosted CLI-account tokens

Native hosted discovery fetches the provider account catalog directly,
without starting its CLI. Token provenance determines the endpoint:

| Connected credential | Catalog endpoint | Authentication |
| --- | --- | --- |
| Codex ChatGPT OAuth | `https://chatgpt.com/backend-api/codex/models?client_version=<compatible-version>` | Bearer token; `ChatGPT-Account-Id` from the grant when present; explicit catalog originator |
| Grok CLI session OAuth | `https://cli-chat-proxy.grok.com/v1/models` | Bearer token; `X-XAI-Token-Auth: xai-grok-cli`; user ID from the provider account binding |
| Grok API key | `https://api.x.ai/v1/models` | Bearer API key |

These URLs come from primary upstream implementation, not inferred endpoint
compatibility. Codex's [provider configuration](https://github.com/openai/codex/blob/main/codex-rs/model-provider-info/src/lib.rs)
selects its backend for ChatGPT auth. Its [models client](https://github.com/openai/codex/blob/main/codex-rs/codex-api/src/endpoint/models.rs)
adds `client_version`; [bearer authentication](https://github.com/openai/codex/blob/main/codex-rs/model-provider/src/bearer_auth_provider.rs)
adds the account header. Its [models endpoint](https://github.com/openai/codex/blob/main/codex-rs/model-provider/src/models_endpoint.rs)
explicitly distinguishes Codex metadata from the public API catalog. The supplied
version must reflect supported compatibility; do not fabricate a future version
to obtain models whose protocol the native engine cannot run. Account visibility
still applies regardless of version.

Catalog compatibility and inference acceptance can differ: upstream's current
[bundled catalog](https://github.com/openai/codex/blob/main/codex-rs/models-manager/models.json)
records `minimal_client_version: 0.177.0` for `gpt-6.3-astra`, while the
[official help page](https://help.openai.com/en/articles/11165333-chatgpt-enterprise-and-edu-models-and-limits)
recommends CLI 0.177.1 or later. An older CLI accepting an explicitly supplied ID
does not establish that its version receives that ID in discovery. The native
catalog request's compatibility version must therefore stay current independently
of the base image and installed CLI.

Grok's [model source](https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-shell/src/remote/model_source/oai.rs)
separates session and API-key inventory endpoints in code and tests. Session
requests also supply `x-grok-client-version`, a client-mode header and optional
email. Its response has a `data` array; Codex returns a `models` array with slug,
visibility and context metadata. Preserve provider visibility/picker filtering,
bound response sizes and account-scoped cache invalidation. API-key or workspace
proxy connections must retain their selected endpoint/policy contract rather
than sending a proxy ticket to either provider's public endpoint.

## Concrete comparison with an observed tools-bundle design

The owner supplied sandbox evidence of another tool's implementation: binaries
live in `/<infra>/<git-sha>/bin/{codex,claude,gh,rg,...}`, alongside a
`manifest.json` with `codexUrl`, `claudeUrl`, `githubCliUrl`, URL hashes, bundle
version and `createdAt`. A stable `/<tool-root>/bin` symlink selects the current
verified bundle. Downloading another directory and atomically flipping the
symlink updates an old computer at its next start or on demand without changing
its disk image. These are supplied observations, not an independently inspected
claim about that tool's entire architecture.

The owner also observed Codex CLI 0.172.0 from a December 8 bundle accepting
`gpt-6.3-astra` supplied by the platform server. This demonstrates the separation:
a new model can work through an older compatible CLI because model IDs identify
a remote service. It does not prove availability for every connected account.

Our existing equivalent is implemented per agent, rather than as one aggregate
tools directory:

| Mechanism | Existing implementation / this PR |
| --- | --- |
| Control-plane manifest | `SignedHarnessBundle` covers agent, version, architecture, executable, SHA-256, adapter and state-format compatibility; `HarnessDirective` adds a presigned download URL and expiry. Registry: `crates/cloud/src/harness_bundles.rs`; offers: `runtime/harness_updates.rs`. |
| Content-addressed storage | `<data>/harnesses/bundles/<sha256>/` plus `<sha256>.json`; the digest covers the uncompressed tar, with a domain-separated signature. Download, decompress, hash-check, safely extract and version-probe before staging (`harness_updates/agent.rs`, `store.rs`). |
| Atomic activation | `store.rs::update` writes a temporary `state.json` then renames it before publishing the in-memory active map. `Harnesses::executable` selects the active executable path for each new CLI process, retaining the previous bundle. No global symlink is required for these launches. |
| Boot / periodic fetch | `agent.rs::Updater::run` calls `cycle` before waiting, then polls every ten minutes. Download/adoption retain first-turn and quiescent-boundary safeguards. Wake uses renewed credentials. |
| Selection-triggered fetch | Added here: after authentication and binding checks, a CLI-backed run with a model absent from the certified snapshot wakes the existing updater to check signed offers immediately. Notifications coalesce during an existing poll/download. |
| Scope / remaining differences | Bundles contain agent CLIs, not an aggregate `gh`/`rg` toolchain. The image CLI remains a fallback. We do not add a second manifest format or global symlink updater. |

An early refresh cannot invent a compatible CLI release: operators must publish
its signed bundle. It also does not delay an admitted turn or replace the binary
of a running process; an incompatible first attempt may need retrying after
safe adoption. This preserves the existing session and first-turn guarantees.
The agent never downloads or activates its own replacement.

The native catalog compatibility default is `0.177.1`; the API's
`ZUSE_CODEX_CATALOG_VERSION` overrides it and supplies `nativeCatalogVersion` in
authenticated bootstrap data. Both API discovery and hosted discovery use that
value. Advancing tested provider catalog metadata therefore does not require
replacing a guest CLI, rebuilding a base, or replacing the guest runtime. This
version describes the provider catalog protocol, not a claim that a CLI process
is running. Explicit inference uses the requested model ID unchanged.

Native discovery rechecks the selected grant authority at every inventory/turn
boundary, even while caching successful inventory for sixty seconds. Within a
turn the broker retains its checked credential, so synthetic proxy-ticket renewal
does not break account affinity between account selection and request dispatch.
Usage-resume and retained-turn wake paths map native model metadata back to the
Codex/Grok broker for the same authority revalidation as legacy adapters.

Native creation and subsequent message admission also apply workspace and
connection model allowlists to the bare provider model ID, including subscription
models. API-key inference continues through the existing per-request policy proxy.
Child creation keeps the inherited provider connection and falls back to that
provider's original model when the source thread switched providers. Existing
unqualified Codex/Grok task policies are not rewritten.

Launch context includes `legacyProviderAgentCatalogs` alongside the native
new-chat catalogs. Existing tasks select the full legacy catalogs using their
persistent execution mode, preserving CLI-specific model options rather than
reconstructing legacy choices from native rows. New native tasks continue to
hide separate Codex/Grok agents, including after selecting Claude.
