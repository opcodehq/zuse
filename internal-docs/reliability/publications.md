# Publications: a published link answers "Not found"

A publication is served by the `zuse-publications-<env>` Cloudflare Worker
(`infra/cloud/publications/worker.mjs`). It asks the cloud API which object
answers a path (`/v1/cloud/publications/resolve`), checks access for private
publications (`/authorize`), and streams the object from R2. Every hop that
failed used to end as the same bare "Not found".

## Symptom (what the user saw)

- A teammate opened a private publication of four images
  (`p-7ceea8a7….zuse-preview.app`, 2026-12-21, Legion). After the Access
  sign-in the page said only "Not found". The publication was active, its
  version committed, and the API resolved `/` to a file listing when asked
  directly from the host.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-21 | found on prod; live settings patched by hand; durable fix in #1203 | Two causes, both silent. (1) The Worker calls the API with `fetch(..., {redirect:'error'})`. On Cloudflare that throws ("Invalid redirect value… enable the fetch_redirect_error compatibility flag") unless the Worker has the `fetch_redirect_error` flag, and `wrangler.jsonc` did not set it. Every resolve and authorize threw, and `catch {return failure(404)}` turned it into "Not found". (2) The deployed production Worker's `ACCESS_TEAM_DOMAIN` named the wrong Access team (memoize instead of zusesh), so private reads could not pass the issuer check either | Flag added by hand to the live settings of `zuse-publications-production` and `-staging`, and the team domain corrected. #1203 puts `compatibility_flags: ["fetch_redirect_error"]` in `wrangler.jsonc`, with a test that fails without it. Failed control calls now answer 503 "Publication unavailable", and every caught failure is logged with `console.error` (message only). A version without index.html gets an index page with its images as a gallery |
| 2026-12-21 | ZUSE "Let Interns make a preview public or private themselves"; this branch (on #1203) | Not a failure but a reversed decision: #1203 left agents no way to change visibility, so an Intern posting a preview link to Slack for people outside the team handed them a sign-in wall, and only an admin could fix it by hand | The agent's `publish_output` takes `visibility`, and a new `set_output_visibility` tool calls `/runtime/publications/{id}/visibility` with the computer's credential. It goes through the same `apply_change` as the admin route (Access bypass on and off in one place) and records the Intern as the actor (PUB-7 to PUB-9) |

## Root causes

1. **Errors were swallowed into the most misleading answer.** The Worker
   mapped every failed resolve to 404 and logged nothing, so a platform
   error, an outage and a missing file all looked like "this page doesn't
   exist", and `wrangler tail` showed nothing.
2. **Runtime behaviour depended on config the tests never read.**
   `worker.test.mjs` runs the Worker in Node, where `redirect:'error'` just
   works. The compatibility flag that makes it work on Cloudflare lived only
   in the live settings, so a redeploy from the repo could drop it.
3. **Deploy variables are not checked against the API.** The Access team
   domain comes from a GitHub environment variable at deploy time, and a
   wrong value only shows up as a failed read.

## Fixes that worked / fixes that didn't

Worked (#1203):

- The flag is in `wrangler.jsonc` at the top level, where every environment
  inherits it, and the test reads the config.
- Only the API's own 404 is a 404. Everything else is a 503 that says the
  publication is unavailable, and it is logged with the stage (configuration,
  resolve, access, storage) and the error's message.

Didn't:

- Patching the live Worker settings alone. It fixed production at once, but
  the next `wrangler deploy` from the repo would have removed the flag again.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| PUB-1 | If `worker.mjs` fetches with `redirect:'error'`, `wrangler.jsonc` enables `fetch_redirect_error` at the top level, and no environment overrides the flags without it | `infra/cloud/publications/worker.test.mjs` `the deployed config enables the compatibility flag the fetches need` (CI "Publications Worker") | ADDED |
| PUB-2 | A failed control call (thrown fetch or non-404 answer) answers 503 "Publication unavailable" and is logged without secrets; only the API's 404 answers "Not found"; access failures are logged too | `worker.test.mjs` `a failed control call is an outage that is logged, never a silent Not found` | ADDED |
| PUB-3 | A version without index.html answers `/` with an index page: images as a gallery, other files as links, names escaped, served under the same access as the files, with `img-src 'self'` only | `worker.test.mjs` `a version without index.html shows its images as a gallery and other files as links`; server side `crates/cloud/src/runtime/publications.rs` `requests_resolve_to_files_listings_and_application_routes` | ADDED |
| PUB-4 | Making a publication public puts a bypass policy on its own Access application, and making it private puts the sign-in policy back, keeping the hostname routed to the Worker | `crates/cloud/src/tunnels/previews.rs` `a_public_publication_bypasses_access_and_going_private_restores_sign_in` | ADDED |
| PUB-5 | Among people, only one with administration access (a personal account's owner, a team's owner or admin) is offered the private/public switch, matching the visibility route. The only other caller is the agent on the computer that published it (PUB-7) | `crates/cloud/src/runtime/publications.rs` `only_owners_and_team_admins_may_switch_a_publication_public` | ADDED |
| PUB-7 | A computer switches only its own publications, with its current runtime credential: a forged or replaced credential is fenced, and another computer's publication is refused before Access is touched. The admin route and the runtime route both go through `apply_change`, so going public puts the bypass on and going private takes it off in one place; a retry replays its receipt without touching Access again | `crates/cloud/src/runtime/admission_batch/tests/publications.rs` `publication_uploads_verify_bytes_before_activation_and_outlive_computers` (PostgreSQL, CI cloud job); runtime side `crates/cloud-runtime/src/publications.rs` `an_intern_makes_its_own_publication_public_and_private` | ADDED |
| PUB-8 | Every visibility change records who made it (a person's account, or the computer plus the Intern it named) on its receipt, reads return it as `visibilityChangedBy`, and other changes (unpublish, rollback) keep it. The app shows "Made public by <Intern>" | the PostgreSQL test above; `apps/web-solid/src/features/workspace/cloud-outputs.test.ts` `a publication says who made it public or private` | ADDED |
| PUB-9 | `publish_output` is private unless the agent passes `visibility: public`; the version is still committed private and made public by a second receipted change whose request ID follows from the publish request's | `crates/cloud-runtime/src/publications.rs` `an_intern_makes_its_own_publication_public_and_private`; tool dispatch `crates/mcp/src/tools.rs` `publication_tools_dispatch_real_rpc_and_preserve_structured_urls` | ADDED |
| PUB-6 | The deployed Worker's `ACCESS_TEAM_DOMAIN` matches the API's preview Access team | MISSING. Spec: in `.github/workflows/publications-worker.yml` deploy job, before `wrangler deploy`, fetch `$ACCESS_TEAM_DOMAIN/cdn-cgi/access/certs` and fail unless it returns signing keys, and compare it with the API's `accessTeamDomain` from one resolve of a canary publication | MISSING |

## Before you touch the publications Worker, read this

1. Never catch an error into a 404. Log the stage and the message
   (`logFailure`), and answer 503 unless the API said the thing is missing.
2. A fetch option or platform API that needs a compatibility flag needs the
   flag in `wrangler.jsonc` and an assertion in `worker.test.mjs`. Node runs
   the tests and does not enforce Cloudflare's flags.
3. After a deploy, open a private publication and a public one in a browser
   that is signed in to Access, and check `wrangler tail` while you do.
4. Visibility has one implementation, `apply_change` in
   `crates/cloud/src/runtime/publications.rs`. A new caller (another route,
   another kind of agent) calls it; it never talks to the Access provider
   itself. A runtime caller checks `runtime_owner` first.

## Related

- [hosted-features-off.md](hosted-features-off.md): config that only the
  hosted environment has, and nothing says when it is wrong.
- [verification-gaps.md](verification-gaps.md)
