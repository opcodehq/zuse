# Zuse Review integration

## Product flow

Review belongs to the existing pull request pane, including PRs opened from a
linked chat. The PR overview has a compact, collapsible **Zuse Review** section
with Run review/Review again, subscription account selection and local rounds.
The PR supplies the URL and execution device; there is no standalone Reviews
route, sidebar entry, URL form or separate runner picker.

A run moves through queued, fetching, investigation and verification. It continues
after closing the pane. History is device-owned and filtered to the current PR;
interrupted runs become incomplete. Cancel stops the process group on Unix.

Completed reports expose findings, source evidence, verification and coverage.
The web pane annotates the existing Files view for the exact reviewed head;
clicking an annotation returns to its finding. New commits show a stale-review
notice and suppress annotations on the newer diff. Local triage does not claim a
fix was verified or carry dismissals across commits. **Add to chat** uses the PR
pane's existing chat handoff and stages a prompt without sending it.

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

Implemented here: embedded PR section, manual trigger, subscription account
selection, inherited PR device, progress and PR-scoped rounds, cancellation,
finding evidence, local triage, rerun and linked-chat handoff.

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
- `bun e2e/reviews.mjs`: the real PR pane with fixture RPC; linked chat, selected
  account, findings in the existing Files view, triage, reconnect, rerun, chat
  draft, cancellation, stale-head handling and PR isolation. `ZUSE_SHOTS=/path` saves light/dark screenshots.
- `cargo check -p zuse-ui --locked` covers native routing and rendering. Native
  interactive acceptance and a live review through a packaged app remain distinct.
