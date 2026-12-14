# Slack → cloud Zappers

Implemented and committed locally on `swarajbachu/slack-cloud-zappers` in this worktree. Nothing pushed, no PR opened, no merge or deploy performed.

## Changes

- Durable channel bindings in migration 0105, with one channel per Zapper and one Zapper per channel, install/snapshot cascades, deploy manifest updates, startup schema guard and account-deletion inventory.
- Authenticated server link/read/unlink endpoints. Link creation requires confirmed Slack membership and matching install/computer scope; computer access is checked. Repeated identical link creation is idempotent.
- Bound-channel mentions and registered-thread replies reuse encrypted Slack jobs. The worker rechecks linked-member revision, organization membership and Zapper access, includes author display name plus team/channel/thread references, and uses the canonical Queue action with ExplicitResume. Desktop inboxes are not used. Unbound channels retain Slack tasks.
- Server outbound delivery uses saved completion receipts, stable Slack client message IDs, retry scheduling and Zapper name/mascot overrides. Worker-report responses create deduplicated Slack delivery jobs tied to the coordinator execution that created the worker. Runtime report request IDs remain unchanged for rolling upgrades. No token/tool streams are posted.
- Existing Zapper Slack submenu now forwards cloud binding requests through the local client connection to the server. It shows the channel and Unlink; cloud bindings do not expose desktop sync toggles.
- Regression coverage for scope mismatch, member authorization guidance, mention/reply routing, repeated ingress, absence of desktop inbox work, report correlation/dedup and completion receipts without a Slack source part. Brief Slack/Zapper docs updated.

Changed files:

- `crates/cloud/migrations/0105_slack_cloud_zappers.sql`
- `crates/cloud/src/account_deletion.rs`
- `crates/cloud/src/account_deletion/tests.rs`
- `crates/cloud/src/runtime/zapper_threads.rs`
- `crates/cloud/src/slack/http.rs`
- `crates/cloud/src/slack/links.rs`
- `crates/cloud/src/slack/mod.rs`
- `crates/cloud/src/slack/tests.rs`
- `crates/cloud/src/slack/worker.rs`
- `crates/cloud/src/slack/zappers.rs`
- `crates/engine/src/sessions.rs`
- `crates/engine/src/slack_links.rs`
- `crates/ui/src/shell/slack_link.rs`
- `infra/cloud/database.py`
- `infra/cloud/tests/database.py`
- `internal-docs/slack-app.md`
- `internal-docs/zappers.md`

## Verification

- `cargo check -p zuse-cloud --tests`: passed (compiles tests, does not execute them).
- Final `cargo check -p zuse-cloud -p zuse-engine --tests`: passed, including the final code and regression tests. Existing unrelated warnings remain.
- `cargo check -p zuse-ui`: blocked by the existing Linux browser build script: WebKitGTK 4.1 / JSON-GLib development packages are unavailable in this Amazon Linux environment. UI source was formatted, but UI type checking still needs CI/a supported desktop build environment.
- Python migration-manifest modules compile; `git diff --check origin/main` is clean.
- All cargo checks used `/run/vercel/share/slackzap-target`; disk checked before large builds. No test suites were run, as requested. Isolated PostgreSQL regression tests are marked for the existing CI harness.

## Releases required

1. **Server deploy:** apply `0105_slack_cloud_zappers.sql` via the updated manifest, then deploy `zuse-cloud`. This supplies bindings, authorization, ingress, explicit wake admission, correlation, retries and Slack posting. Existing Slack credentials/scopes are reused.
2. **Runtime/base release:** release the engine changes in a cloud runtime/base; update existing coordinator computers. New completion receipts recognize `cloud-slack-` queue messages and existing `zapper-report-` messages. Inbound queue/wake uses the existing wire protocol; outbound results require these new receipts.
3. **Desktop release:** ship the engine RPC forwarding and UI submenu changes for configuring cloud links. Desktops are unnecessary after configuration.

## Human / live verification

- CI must execute the isolated PostgreSQL regression tests and compile the UI on a supported environment. They have only been compiled locally.
- Use a real Slack installation with its existing public/private message event subscriptions, `users:read`, and `chat:write.customize`; verify avatar URLs are publicly reachable. No credentials were read or printed during implementation.
- With every desktop closed, test a mention against a sleeping coordinator, team-member follow-ups, worker creation and completion reports, coordinator sleep/restart, repeated webhook delivery, unlink, revoked membership/access, mismatched scope, and unbound-channel task behavior.
- Check the desktop submenu on macOS, including channel display, unlink and cloud account/workspace switching.

## Risks / limits

- One Zapper binds one channel. Existing Slack task threads are not converted; start a fresh Zapper thread.
- Worker reports correlate to the coordinator execution present at worker creation. Subsequent follow-up turns on that worker retain its originating Slack conversation. Candidate lookup is bounded to 128 Slack jobs, and completion receipts are bounded to 128 entries; very large delivery backlogs can time out instead of producing a result.
- Revoked access, unlinking or installation-generation changes stop delivery. Slack jobs retain the existing 24-hour polling / 48-hour expiry behavior.
- Live Slack delivery, actual compute wake/recovery, full PostgreSQL execution and UI compilation remain unverified here. The UI build dependency limitation is environmental, not a passing UI check.
