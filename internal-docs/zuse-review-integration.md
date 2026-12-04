# Zuse Review integration

## Product flow

Review lives beside Pull requests in the native desktop and DOM sidebar. The PR
page's **Run Zuse Review** action opens the review form with its URL and execution
device selected. A person can also paste a GitHub URL or `owner/repo#number`.
Choose a connected runner, Codex/Claude subscription and account, then run.

A run moves through queued, fetching, investigating and verification states. It
continues after the view closes. History is device-owned and survives reconnects
and engine restarts. An interrupted run becomes incomplete, never a clean result.
Rerun explicitly reviews the latest PR head; it keeps the original account choice.
Cancellation kills the runner process group on Unix during normal engine operation.
No reviewed source is executed by this adapter.

Completed reports expose findings, exact source evidence, hypothesis verdicts and
coverage. The DOM view also shows the pinned unified diff with inline findings.
Triage is local to that round: open, resolved manually, or irrelevant. It does not
claim a fix was verified or carry a dismissal across unrelated commits. **Add to
chat** stages a verification/fix prompt; it does not send a message or modify code.

## Process and account boundary

The AGPL Zuse application does not link the proprietary review crates. The engine
executes the separately distributed `zuse-review` binary and reads its versioned
JSON artifact. Supported installation lookup: operator `ZUSE_REVIEW_EXECUTABLE`,
then `$HOME/.cargo/bin/zuse-review`, then PATH. Runner version 0.2.0 or newer is
required for model-process credential isolation. The setup probe reports availability
before enabling the web Run action. Package a tested, signed private runner before
shipping this capability broadly; current installation is a private-pilot prerequisite.

Saved accounts resolve through Zuse's existing account authority into the same
isolated provider homes used by chats. Requests carry account IDs, never caller
profile paths or credentials. Reviews accept only subscription backends; the
runtime still validates subscription authentication and has no API billing fallback.
A person deliberately choosing Device login uses that provider's configured home.
The outer CLI receives a minimal environment for GitHub access; model-runtime
children strip GitHub tokens and ambient provider auth overrides. Manual PR
fetching currently uses the runner's `gh` identity, not the hosted App publisher.

Device-addressed RPC: GetCodeReviewSetup, StartCodeReview, ListCodeReviews,
GetCodeReview, CancelCodeReview, TriageCodeReview, DeleteCodeReview. Start requires
a client UUID. Identical admission retries return the same run; changed input with
the same UUID is rejected. One run executes per engine, with at most eight active
or queued requests and 100 history entries. Completed artifacts can be removed.

Private artifacts live below the engine's `code-reviews` directory: run metadata,
report JSON and a repository cache. Directories are owner-only, metadata writes
are atomic, and reports are bounded to 4 MB. The history feed contains metadata
only; reports load on selection/change. Raw provider stderr is not retained.

## Capy mapping and remaining release gates

References inspected: [Reviews](https://docs.capy.ai/review),
[Pull requests](https://docs.capy.ai/pull-requests), and
[GitHub integration](https://docs.capy.ai/integrations/github).

Implemented here: sidebar destination, PR entry point, manual trigger, subscription
account/device selection, run progress/history, cancellation, finding evidence,
local triage, explicit rerun and chat handoff.

Still required for a hosted release: existing-App webhook fan-out, durable hosted
jobs, App-authenticated comments/checks, permissions/onboarding acceptance, automatic
Off/Once/Every-push repository settings, comment mentions, incremental semantic
finding reconciliation and cross-round suppression, and behavioral PR guides.
The UI does not pretend those controls are active. Automatic fixing, merge actions
and execution receipts are separate capabilities. A complete model run is not a
claim that the PR is safe to merge or that its findings are proven correct.

## Verification

- Engine tests: URL/argument admission, explicit profile routing, idempotency,
  report contract/exit consistency, cancellation and restart recovery.
- Existing selected-account tests also check the review profile adapter.
- `bun run typecheck`, `bun test src`, and the Vite production build.
- `bun e2e/reviews.mjs`: real DOM components with fixture RPC; sidebar, selected
  account, findings, inline diff, triage, reconnect, rerun, chat draft, cancellation
  and runner isolation. `ZUSE_SHOTS=/path` saves light/dark screenshots.
- `cargo check -p zuse-ui --locked` covers native routing and rendering. Native
  interactive acceptance and a live review through a packaged app remain distinct.
