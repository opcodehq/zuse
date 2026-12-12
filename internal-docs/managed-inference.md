# Zuse-managed inference

The Zuse agent can select `managed/<model-slug>`. Requests use the
signed-in Zuse account and go through the cloud's `/v1/inference/responses` to
Experiential Labs. Agent tools, permissions, files, process execution, sessions,
children and compaction remain owned by the existing agent runtime. The upstream key
never reaches an app, provider configuration, journal or model request body.
No personal CLI configuration or shell profile is changed by this integration.

## Shared credits

The $20 plan supplies one $20 balance for cloud compute and model usage.
It does not supply a second $20 allowance for inference. The full balance buys
33,600 machine minutes if spent only on compute. The default cloud computer
uses four machine minutes per elapsed minute, so that equals 140 hours.
Model charges reduce the balance available for compute. Show a shared balance
and separate compute and model spending in billing.

## Where it runs

Managed models appear in the Zuse agent's picker on an engine signed in to a
Zuse account, which today means the desktop app on the user's own computer.
The agent and its tools run locally; only model calls go through the Zuse
cloud. Cloud computers do not hold a Zuse account session (they receive sealed
workload grants), so they list no managed models until a grant for inference
exists. Signed-out engines and other agents never list these models.
The picker lists models by maker (Claude, OpenAI, Grok, DeepSeek, Kimi, GLM,
Qwen, MiniMax), each with its own mark; the Zuse agent never shows a mark or
group of its own. Other agents (Antigravity, Cursor, Gemini CLI and so on)
keep their own groups and run themselves. Routing follows the maker:

- Claude runs through Claude Code on the user's login. Without Claude Code,
  Claude is offered on Zuse credits.
- OpenAI (Codex) and Grok models run inside the Zuse agent on the user's
  Codex or Grok login. Without that login they are offered on credits.
- Signed in to a maker, its credit-billed copies are hidden.
- Credit-only makers (DeepSeek and others) always use credits.

The maker rules live in `zuse_protocol::model_maker` and are shared by the
picker and the engine. Credit models carry a "Credits" tag and show their
price and billing in the model card, with a hint to connect the matching
plan. Switching to a credit model shows a toast saying the chat now uses Zuse
cloud credits at API token rates. Credit models are never picked
automatically, by the picker or the engine; with nothing else available the
composer asks the user to choose a model.

New chats no longer offer the separate Codex and Grok agents; their models run
inside the Zuse agent on the same sign-in. Chats already using those agents
continue unchanged, and sign-in stays under Settings → Providers.

For cloud computers, native OpenAI/Grok execution requires a runtime capability
for the hosted Zuse harness and a resolver for the workspace's connected
Codex/Grok account grants. It does not require a desktop Zuse account session.
Provider account identity and execution harness are separate: the selected
connection remains Codex or Grok, while new capable chats execute
`HarnessId::Zuse`. Claude continues through Claude Code, and existing cloud
Codex/Grok chats retain their original CLI runtime and conversation state.
An older computer must receive and attest a compatible signed runtime update
before native execution is admitted. Live CLI model discovery alone does not
enable that execution capability.

Those connected-account model calls consume the connected provider plan or key;
they are separate from `managed/` models billed to Zuse credits. Hosted model
discovery and credential injection must preserve that separation. Subscription
tokens use the matching native Codex/Grok protocol routes, API-key restrictions
continue through the existing workspace inference proxy, and model-policy checks
remain enforced. See [cloud model catalogs](cloud-model-catalogs.md) for the
source paths, resolver seams and runtime capability requirements.

## Enable after live acceptance

Apply cloud migration `0095_managed_inference.sql` through the normal database
bootstrap. The existing native shared-credit billing backend must be enabled
for participating accounts. Merely setting an upstream key does not bypass
billing or enroll an account.

Supply these process environment variables through the deployment's secret
manager and environment settings; do not commit credentials:

- `EXPLABS_API_KEY`: upstream secret. Missing or empty disables inference.
- `ZUSE_INFERENCE_ACCOUNTS`: comma-separated billing accounts explicitly enrolled
  in the pilot: a user ID for personal credits, `organization:<id>` for a team
  workspace's pooled credits. Empty admits nobody, independently of the cloud
  access policy.
- `ZUSE_INFERENCE_MODELS`: JSON array of approved model capabilities and prices.

Example catalog entry. Replace these limits and rates before enabling:

```json
[{
  "id": "YOUR_MODEL_SLUG",
  "label": "Managed coding model",
  "contextWindowTokens": 128000,
  "maxOutputTokens": 8192,
  "inputMicrosPerMillion": 1000000,
  "outputMicrosPerMillion": 5000000,
  "priceVersion": "pilot-v1",
  "reasoning": ["max"]
}]
```

Only publish slugs verified by `GET https://api.experientiallabs.ai/v1/models`
with the real key. Declare reasoning efforts only after checking their support.
Rates above are customer prices in USD micros per million tokens: `1000000`
means $1 per million. Cached input is billed at the configured input rate.
The picker displays these prices and only the configured reasoning choices.
Prices are not discovered or silently changed from upstream marketing pages.
A new rate must use a new price version. Upstream invoice cost remains separate
from these customer charges; invoice reconciliation is an operational task.

## API and application behavior

- `GET /v1/inference/models`: authenticated catalog; disabled or unenrolled
  accounts receive an empty list. Entries include prices and capabilities.
- `POST /v1/inference/responses`: authenticated streaming Responses requests.
  Accepts text, instructions, function tools, tool results and configured
  reasoning. Rejects stored-response references, hosted execution tools, images,
  files, audio, background requests and unknown top-level options.
- Optional `x-zuse-request-id` supplies an account-scoped execution identity.
  Reusing it returns 409 and never generates again. A caller needing to retry
  a transport failure must preserve this ID until it determines the outcome.
- Optional `x-zuse-chat-id` supplies attribution. The Zuse agent supplies its
  durable root/session ID. It does not assert that this is a chat-row ID.
- The existing `/v1/billing/models/usage` shows funded request charges and states.
  Billing request IDs use `inference:<request-id>`.

The picker discovers models using the account token, caching successful catalogs
for 60 seconds per user and workspace. Explicit refresh bypasses the cache.
Sign-out prevents reuse of cached catalogs and cancels active managed transport
calls.

## Who pays

Credits inference is billed to the chat's execution workspace. In a team
workspace the app calls `/v1/workspaces/{organization}/inference/models` and
`/responses`; the cloud verifies membership and charges the organization's
pooled credits, and the workspace's allowed-models policy applies to credit
models as to any other. In the personal workspace it calls `/v1/inference/...`
and charges the user's own credits. A user's own Claude Code, Codex and Grok
logins stay personal in either workspace. Retained turns keep their original
billing workspace, including personal scope, when the foreground workspace changes.

## Execution and accounting

A unique PostgreSQL row fences execution before a credit reservation is made.
Four in-flight requests per account (reserving, dispatching or streaming), 60
admissions per minute and 32 active requests per process bound work. Requests
waiting on reconciliation do not hold an account's slots. Capacity refusals do
not dispatch.
The request ID is sent upstream as a client tracing header, and an upstream
`x-request-id` is retained when supplied to help reconcile the two ledgers.
Request bodies and individual SSE events are capped at 2 MiB. Redirects are
refused. Upstream requests have a 10-second connection timeout, fail after 120
seconds without a byte, and stop after 15 minutes of streaming. No gateway-level
automatic generation retry or failover occurs.

Funding conservatively bounds text input tokens using serialized request bytes,
including all tool schemas, capped by the configured context window minus the
requested output-token cap. The upstream enforces its actual context window.
The reservation can exceed the final charge. The server charges rounded-up
integer micros from upstream terminal usage. It never accepts client-reported
usage or charges above the reservation without reconciliation.

Wire tool schemas and streamed response bytes are forwarded unchanged. On client
disconnect or sustained backpressure, the gateway continues reading the bounded
upstream request to collect terminal usage. Generation can therefore continue
and remain billable after Stop; it does not execute another agent tool.
Immediate upstream cancellation with authoritative final usage needs upstream
support and live acceptance before it can replace this policy.

Known charges and releases are durable before settlement. A 60-second maintenance
pass retries outcomes once a request can no longer be streaming (16 minutes)
without replaying generation. Each replica claims distinct rows.
Maintenance fences retired admissions before releasing late credit reservations;
a late billing response cannot authorize generation. A retired admission whose
reservation never arrived closes after two hours, when no hold can exist.
Requests with uncertain dispatch or missing usage enter reconciliation. Once
the client has received a finished response, billing problems go only to
reconciliation and are never reported as a failed turn.

States and allowed moves live in `crates/cloud/src/inference/lifecycle.rs`.
Storage applies a move only from a listed predecessor, so a closed request
cannot reopen and a retired admission cannot dispatch. Examine
`zuse_inference_requests` for outstanding records; it contains no prompts, tool
arguments, response text or credentials. Billing rows and these content-free
accounting records are retained through account deletion.

New hosted-model reservations use release-on-expiry with a one-hour billing
window. The wallet releases unverified holds independently of gateway maintenance;
estimates never become automatic charges. The gateway retries settlement only
for persisted, upstream-reported usage at the request's original configured price.
If a request's usage cannot be verified and settled before the window closes,
Zuse absorbs that inference cost. Late usage cannot debit newly available credits.
An already committed verified debit may be replayed idempotently after the deadline
to recover its acknowledgement, without creating another charge.

Closed request records cannot be reopened by a delayed stream or settlement retry.
Unknown usage remains pending during the window and releases afterward. Do not
manually convert estimates into usage. There is no assumed upstream usage lookup
API: automated reconciliation with external records still needs a documented,
authenticated source. Missing evidence always favors releasing the customer hold.
Previously charged historical reservations are not automatically refunded by this
change; inspect and correct any such records separately before rollout.

## Validation and remaining live gates

Offline tests cover schema forwarding, function-call streams, byte fragmentation,
CRLF framing, price bounds, unsupported capabilities, auth rollout gates, credit
refusal, duplicate execution, rejection releases, missing usage, disconnect
accounting, account-token discovery and sign-out. The isolated PostgreSQL test
covers the migration, durable request fence, admission limits and recovery.

Run with the repository Cargo launcher:

```sh
python3 scripts/cargo_dev.py test -p zuse-cloud --lib inference::
python3 scripts/cargo_dev.py test -p zuse-engine --lib harness_managed
python3 scripts/cargo_dev.py test -p zuse-harness --all-targets
python3 scripts/cargo_dev.py check -p zuse-cloud-api -p zuse-engine
```

The ignored `inference::tests::postgres_execution_fence_limits_and_unadmitted_recovery`
test requires `ZUSE_CLOUD_TEST_DATABASE_URL` pointing at isolated localhost
PostgreSQL. Run it explicitly with `--ignored`. Database bootstrap tests are
`python3 infra/cloud/tests/database.py` with PostgreSQL tools on PATH.

Before enabling accounts, validate the real key, choose entitled slugs and verify
streaming Responses compatibility with all configured function schemas.
Run an actual file-read/tool-result continuation and a tiny final response through
the managed model. Compare terminal token usage, the Zuse ledger and upstream
records at `https://platform.experientiallabs.ai/observability/requests`.
A mock pass does not establish upstream compatibility or production readiness.

Disable new managed traffic by removing account enrollment first. Retain the
deployment key and keep the service running while admitted work drains and
pending inference records reconcile. Remove the key and stop the service only
after reconciliation has finished.
