# Zuse-managed inference

Zuse credit models run on cloud computers under the Zuse agent as
`managed/<model-slug>`. Local chats use their local agents and model
connections, plus the Unlimited models when the account has the add-on (see
"Unlimited models on the user's own computer" below). They never offer or run
a credit model: if a retained local chat names one, the engine asks the user to
start a Cloud chat or choose a local model, and the server refuses it.

## Availability and billing

The billing owner is the computer's personal user ID or team workspace
`organization:<id>`. The owner needs a currently paid Cloud or Cloud Max
subscription in the native billing projection. A trial, unpaid invoice,
expired period, or subscription held by a member personally does not qualify
the team. Cancellation with remaining paid time keeps access through the paid
period. The normal managed-model reservation and settlement path charges the
owner's native prepaid balance, and a workspace computer is subject to its
creator's member limit. The workspace allowed-models policy applies to catalog
discovery and requests.

The Cloud picker includes the complete configured credit catalog for qualifying
owners on providers with a compatible managed base, subject to workspace model
policy. Vendor connections do not hide credit models. The models appear by maker
and are tagged Credits, with prices and available reasoning settings in their
model cards. Starting a Zuse credit chat requires an explicit model choice.
Credit models have no automatic default and require no vendor connection.

## Workload authorization

The sealed workload grant endpoint issues a five-minute inference credential
to the enrolled runtime's recipient key. The grant is scoped to the computer,
billing owner, creator, runtime generation, gateway epoch, and recipient key.
It is kept in the runtime broker's memory and refreshed on demand before
expiry. A computer's memory survives a sleep, so the grant can too: the same
computer goes on using it after a wake until it expires (INF-16 in
`reliability/inference-relay.md`). The API checks the current computer and
subscription before issuing a grant and before admitting or dispatching
inference. A stopped, sleeping, archived, deleted, re-enrolled, replaced, or
transferred computer cannot use its prior
grant. A grant has a dedicated signature audience and is accepted only by the
inference API.

Guest secrecy is not a security boundary. Agent code runs as the runtime user
and has sudo: it can read the identity, mint and decrypt grants, and inspect
memory. An exported inference grant is refused by every public HTTP endpoint
(`inference_gateway_required`). All hosted inference instead travels through
the existing authenticated runtime gateway connection. The API takes the
computer identity from that connection and refuses a grant belonging to any
other computer (`inference_gateway_computer_mismatch`). Providers therefore
need no stable egress address. The loopback HTTP adapter is transport only;
it does not authenticate a computer or select a billing owner. Reconnects do
not replay inference requests. The five-minute grant TTL and live revocation
checks still apply on the relay, admission, and dispatch paths.

On a capable hosted runtime, new cloud OpenAI/Grok chats also use Zuse with
sealed workspace credentials; older Codex/Grok chats retain their CLI path.
Claude stays on Claude Code. Credits inference is unchanged.

New chats no longer offer the separate Codex and Grok agents; their models run
inside the Zuse agent on the same sign-in. Chats already using those agents
continue unchanged, and sign-in stays under Settings → Providers.
Residual risk: code on the user's own computer can spend that computer's
credits within the ceilings, just as it can run any paid workload. It can also
proxy requests through that computer. The runtime identity is guest-accessible;
the gateway's existing authentication and single-runtime connection rules remain
part of the trust boundary. This change does not claim guest process isolation.


## Enable after live acceptance

Apply cloud migrations through the normal database bootstrap, including
`0096_cloud_inference_attribution.sql`. Release the guest runtime and publish
compatible managed bases whose runtime receipt declares managed inference support.
Existing bases without that receipt do not advertise credit models. Update the
desktop to remove its former local credit-model path and enable credit-only
Cloud launch catalogs.

Configure these environment variables through the deployment's secret manager.
On a single host they stand in the environment's `runtime.env`, the one file
every process reads, and in no other file:

- `BOUNDLESS_INFERENCE_KEY` is the confidential upstream key (the team's own,
  `sk-…`, on prepaid credits). Missing or empty disables inference. Requests go
  to `BOUNDLESS_INFERENCE_URL`, for credits and for the Unlimited add-on alike.
- `ZUSE_INFERENCE_MODELS` is the JSON array of approved model capabilities and prices.
- `ZUSE_INFERENCE_CACHE_PRICES` says what kept text costs, by model id:
  `{"claude-opus-5.6": {"readMicrosPerMillion": 200000, "writeMicrosPerMillion": 5000000}}`.
  Without a model's entry its kept text is charged as new text, and the server
  warns at start. See [What kept text costs](#what-kept-text-costs).
- `ZUSE_INFERENCE_ACCOUNTS` is an optional operator restriction. Unset allows
  all otherwise eligible paid owners. A comma-separated value restricts access
  to those owner IDs, and an explicitly empty value disables new traffic.
  This setting never grants access to an unpaid owner.

Example catalog entry. Replace these limits and rates before enabling:

```json
[{
  "id": "claude-opus-5.6",
  "upstream": "anthropic/claude-opus-5.6",
  "label": "Managed coding model",
  "contextWindowTokens": 128000,
  "maxOutputTokens": 8192,
  "inputMicrosPerMillion": 1000000,
  "outputMicrosPerMillion": 5000000,
  "priceVersion": "pilot-v1",
  "reasoning": ["max"]
}]
```

`upstream` is the provider's name, sent in place of `id`; without it `id` is
sent. A server from before 2026-12-26 refuses to start with it, so deploy the
server first, and put the old list back before going back to an older server.
Write the list with `infra/cloud/credit_models.py`, which takes only models
the real key can use. It marks the models that see pictures (`images`);
a model without the mark gets a note in place of each picture. Mark models only
once the server takes requests of 8 MB and the computers run software that
shrinks pictures: with either one older, a photo fails every later message of
its chat. A chat on a model that is no longer listed is refused
with `inference_model_unavailable`; it never runs on another one. Declare reasoning efforts only after checking their support.
Rates above are customer prices in USD micros per million tokens: `1000000`
means $1 per million.
The picker displays these prices and only the configured reasoning choices.
Prices are not discovered or silently changed from upstream marketing pages.
A new rate must use a new price version. Upstream invoice cost remains separate
from these customer charges; invoice reconciliation is an operational task.

### What kept text costs

Every request of a chat repeats the whole chat. The provider keeps that text by
itself and reads it again for a tenth to a fiftieth of the price; nothing needs
to be asked for. A usage names three parts of `input_tokens`: `cached_tokens`
were read, `cache_write_tokens` are kept from now on, and the rest is new.
`Model::cost` prices each. Write the prices with
`infra/cloud/credit_models.py rates.json models.json cache`. The price for
text that is kept from now on is not in the provider's list and differs by key
(2026-12-30: a quarter more than new text for GPT models on the production key,
the same as new text on the staging key), so check it against the log below.

The hold assumes that nothing was kept, as nobody can know before the reply. A
stopped reply has no usage: what the chat's last request to the model sent
within five minutes counts as kept.

To check a day, compare `actual_micros` with the provider's own log
(`GET /v1/requests`), which names `cached_tokens` and the cost of each request.

### Moving the model settings

Any process that takes a message decides whether it may run on a credit model:
the API, the worker and the automation worker. Until 2026-12-24 the settings
stood in `api.env`. The worker did not have them, and refused every waiting
message on a credit model that it was the first to look at. All processes now
read them in one place (`inference::Models::from_env`, which
`RuntimeControl::open` asks for).

For an environment that still has them in `api.env`, in this order. A container
keeps the environment it was created with, also when it restarts, so nothing
stops between moving the lines and deploying:

1. Keep a private copy of `runtime.env` and `api.env`.
2. Move the lines with these names, unchanged, from `api.env` to the end of
   `runtime.env`: `ZUSE_INFERENCE_MODELS`, `ZUSE_INFERENCE_CACHE_PRICES`,
   `ZUSE_INFERENCE_ACCOUNTS`, `BOUNDLESS_PROVISIONING_KEY`,
   `BOUNDLESS_INFERENCE_KEY`, `BOUNDLESS_API_URL`, `BOUNDLESS_INFERENCE_URL`,
   `BOUNDLESS_UNLIMITED_MODELS`, `ZUSE_BOUNDLESS_PLAN_MAP`. Leave out a name
   that is not there: an empty `ZUSE_INFERENCE_ACCOUNTS` or
   `BOUNDLESS_UNLIMITED_MODELS` turns models off. `STRIPE_PRICE_*` stays in
   `api.env`.
3. `deploy.py check <environment>` with the new release. It names every setting
   that still stands in the wrong file, never its value.
4. `deploy.py up <environment>`.
5. Every process must show the same names and the same hash. This prints no
   value:

   ```sh
   environment=staging
   names='BOUNDLESS_[A-Z_]+|ZUSE_INFERENCE_[A-Z_]+|ZUSE_BOUNDLESS_PLAN_MAP'
   for service in api worker automation-worker; do
     id=$(docker ps -q --filter "label=com.docker.compose.project=zuse-$environment" \
       --filter "label=com.docker.compose.service=$service")
     [ -n "$id" ] || { echo "$service does not run"; continue; }
     settings=$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$id" \
       | grep -E "^($names)=" | sort)
     echo "$service $(cut -d= -f1 <<<"$settings" | xargs) $(sha256sum <<<"$settings" | cut -c1-16)"
   done
   ```

The way back needs no change to the files. The release before this one gives
`runtime.env` to its API as well, so it starts with the same settings as before.

## API and application behavior

- `GET /v1/inference/models` returns the workload's available catalog with prices
  and capabilities.
- `POST /v1/inference/responses` accepts streaming Responses requests with text,
  instructions, function tools, tool results, and configured reasoning.
  Stored-response references, hosted execution tools, images, files, audio,
  background requests, and unknown top-level options are refused.
- Both HTTP endpoints refuse inference workload grants; their hosted equivalents
  run over the runtime gateway relay. Workspace-scoped aliases
  require the named workspace to match the grant's owner. A valid workload
  whose paid time has elapsed receives `managed_inference_subscription_required`.
- Optional `x-zuse-request-id` supplies an account-scoped execution identity.
  Reusing it returns 409 and never generates again. A caller retrying a transport
  failure must preserve this ID until it determines the outcome.
- Optional `x-zuse-chat-id` supplies the Zuse root/session ID for attribution.
  The ledger also records the authenticated computer ID independently of that header.
- The existing `/v1/billing/models/usage` shows funded request charges and states.
  Billing request IDs use `inference:<request-id>`.

## Execution and accounting

A unique PostgreSQL row fences execution before a credit reservation is made.
Four in-flight requests per account (reserving, dispatching or streaming), 60
owner admissions per minute, 20 admissions per computer per minute and $50 per
owner in a rolling 24-hour window and 32 active requests per process bound work. Requests
waiting on reconciliation do not hold an account's slots. Capacity refusals do
not dispatch. Computer rate refusals use `inference_computer_rate_limit`, owner
rate/concurrency refusals use `inference_owner_rate_limit` / `inference_owner_active_limit`, and spend refusals use
`inference_owner_spend_limit` (HTTP 429). Servers before 2027-01 also had a
$10 limit per computer (`inference_computer_spend_limit`); computers still know
its code, for a server that is rolled back.
Settled requests count their verified charge; released requests count zero;
all other requests count their full reservation, including older unresolved
requests. The owner advisory lock serializes admission across all computers.
After reservation returns, dispatch rechecks the persisted model against the
current policy under the same lock as policy updates (including a missing
policy row). Rejection releases the reservation without upstream generation.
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

Wire tool schemas and streamed response bytes are forwarded unchanged, with
backpressure: upstream is read only as fast as the consumer takes chunks, so a
slow consumer (a computer busy starting up, a busy runtime socket) still gets
the whole reply. Nothing on the path drops a reply for being slow: the gateway
waits on the runtime socket and the relay waits on its consumer for up to two
minutes (`CONSUMER_IDLE`), and the computer buffers about 8 MiB of reply frames
per request. A consumer that disconnects, or takes nothing for `CONSUMER_IDLE`,
is gone: the gateway cancels upstream at once, charges nothing and releases the
hold. A reply the consumer never received is never charged.

A Stop is different. The computer's one connection stays up, so it names the
request that lost its reader (`inference.cancel`), and the gateway cuts that
one. The provider bills us for what was written up to there, and so do we: the
request settles at once for its input and the thinking, words and calls passed
on so far. The provider reports usage only at a reply's end, so both are counted
here, at four bytes a token, which is lower than what the provider counts, and
never above the reservation. Nothing is charged when nothing was written yet.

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
a reservation never becomes a charge. The gateway retries settlement only
for persisted usage (upstream-reported, or a stopped reply's) at the request's original configured price.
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
accounting, full hosted catalog discovery, and the retained local-chat error.
Isolated PostgreSQL tests cover paid-plan discovery, workload scope and expiry,
computer revocation, attribution, the durable request fence, admission limits,
and recovery.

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
records (`GET $BOUNDLESS_API_URL/v1/requests`; `/v1/credits` has the balance).
A mock pass does not establish upstream compatibility or production readiness.

Disable new managed traffic by setting `ZUSE_INFERENCE_ACCOUNTS` to an explicitly empty value. Retain the
deployment key and keep the service running while admitted work drains and
pending inference records reconcile. Remove the key and stop the service only
after reconciliation has finished.


## Unlimited models (Boundless add-on)

Accounts that buy the unlimited add-on (`boundless-max-v1`, $209/mo) run the
open models Boundless's plans cover without spending credits. Every other
model, and every model for every other account, stays on credits exactly as
above.

```
request(owner, model) ── Inference::route ──┬─ covered model AND live add-on ─▶ Boundless (plan key), plan_covered=true, charge 0
                                            └─ anything else ─────────────────▶ credits (BOUNDLESS_INFERENCE_KEY), held + charged
```

- One resolver: `Inference::route` (`crates/cloud/src/inference/route.rs`)
  asks the `PlanUpstream` (`BoundlessControl`) for a credential. The picker's
  "Unlimited" marks come from the same `PlanUpstream::covered`, so they use
  the same coverage and add-on checks.
- Coverage (`crates/cloud/src/boundless/coverage.rs`): Boundless's
  `/v1/models` lists closed models too, with no plan-coverage field, so the
  source of truth is the allow-list `BOUNDLESS_UNLIMITED_MODELS` (default
  `qwen/qwen4-35b-a3b,z-ai/glm-5.3-flash`). Closed families (anthropic/,
  openai/, google/, x-ai/, claude*, gpt*, gemini*, grok*) are dropped even if
  listed. Once the live list has been read (team inference key, or the
  account's key, cached 10 min), an allow-listed model missing from it is not
  covered. Unknown models are never covered.
- Live add-on: an `api_entitlements` row of kind `boundless-inference` that is
  active for now (Stripe, or `provider='manual'` for comps and staging), an
  offer mapped to a Boundless plan, and no billing hold (`suspended`).
- Billing: plan requests keep their `zuse_inference_requests` row (fence,
  rate limits, token counts) with `plan_covered=true`. They take no credit
  hold, settle at 0, and are left out of the credit spend limits.
- Failure: when the plan cannot serve a covered model right now (key cannot
  be provisioned, Boundless's API down), that request runs on credits and the
  server logs `Plan unavailable, running this request on credits`. A paying
  account is never left without a reply (owner decision 2026-12-18).
- Picker: credit models carry `unlimited: true` in the launch catalog
  (`zuse_protocol::Model`, omitted when false). The desktop shows "Unlimited"
  on those rows and "Credits" on the other credit models. Older desktops
  ignore the field and keep showing Credits.
- Plan-only models: a covered model the credits upstream cannot serve (not
  listed there, no tool support, or no price) is a catalog entry with
  `"planOnly": true`, one more input to `model_offer::offered`. It is
  listed (cloud picker, local list, runtime model list) only for an account
  whose plan covers it, always as Unlimited. A request for it that would run on credits (no add-on, or the
  plan is down) is refused before admission (`inference_model_unavailable`,
  or `managed_inference_plan_unavailable` while the plan is down), so it is never sent to credits and never charged. Its prices are
  informational (the plan's list price). Older servers reject `planOnly`
  (`deny_unknown_fields`), so deploy the server before adding such an entry.

### Unlimited models on the user's own computer

Owner decision 2026-12-20: chats on the user's own computer show no credit
models, and show the Unlimited models to accounts with the live add-on. Cloud
chats keep the full credit list with the Unlimited marks.

- One rule: `zuse_protocol::model_offer::offered(placement, model, unlimited)`.
  Both pickers narrow their lists with it (`pickers::offered_rows`), the
  composer's model resolution drops a draft credit pick it refuses
  (`run_selection::Catalog::offers`), the engine's local list applies it, and
  `Inference::route` enforces it on the server. Closed models
  (`model_offer::closed_model`) are never plan-eligible anywhere.
- Server: `GET /v1/inference/local/models` and `POST
  /v1/inference/local/responses` (and `/v1/workspaces/{organization}/…`
  aliases) take the member's session (`AccessKind::Content`). The list holds
  only the models the add-on covers, after the workspace model policy. A
  request runs only on the plan: a credit model is refused with
  `managed_inference_cloud_only` before anything is held, and a covered model
  whose plan is down fails with `managed_inference_plan_unavailable` instead
  of falling back to credits.
- The Boundless key stays on the server, exactly as for cloud computers: the
  device sends its session to our server, which routes to Boundless with the
  account's key.
- Engine: `ManagedModels::local` (`crates/engine/src/harness_managed.rs`) reads
  the local list with the member's session and marks its rows `unlimited`.
  Against a server without the local routes (404) it lists nothing and asks
  again a minute later, so a newer app on an older server shows no Unlimited
  models locally. Older apps drop every `managed/` row from local lists and
  their engines refuse `managed/` turns locally, so they never reach credits
  from a device; the cloud computer route refuses member sessions.

Configuration:

- `BOUNDLESS_PROVISIONING_KEY` (`sk-prov-…`): per-account virtual users and keys.
- `BOUNDLESS_INFERENCE_KEY` (team `sk-…`): runs the credit models and reads the
  live model list. Without
  a provisioning key it also serves subscribed accounts' covered models
  ("team key mode", `user` set to the billing owner). Per-account keys take
  over once a provisioning key is configured.
- `BOUNDLESS_API_URL`: console base. The provisioning API is
  `$BOUNDLESS_API_URL/v1/provisioning` (staging
  `https://staging.inference.boundless.network`, prod
  `https://api.inference.boundless.network`, the default).
- `BOUNDLESS_INFERENCE_URL`: responses endpoint (staging
  `https://api.staging.inference.boundless.network/v1/responses`, prod
  `https://api.inference.boundless.network/v1/responses`).
  Open models are asked at `/v1/chat/completions` beside it, because the
  provider's `/responses` drops the first words of their replies (INF-23 in
  `reliability/inference-relay.md`).
- `BOUNDLESS_UNLIMITED_MODELS`: comma-separated covered model ids, with the
  maker (`moonshotai/kimi-k3.1-pro`). A catalog entry matches by the name
  after the maker (`kimi-k3.1-pro`), so an entry under another name (`ergo-1.0`
  for `amazon/ergo`) is not covered. Each must also be in
  `ZUSE_INFERENCE_MODELS` to be offered at all.
- `STRIPE_PRICE_BOUNDLESS_MAX_V1`: the add-on's Stripe price. The add-on is
  sold only while one of the Boundless keys is set.
