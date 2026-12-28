# Teams locked out of their own workspace by a static allow-list

A person creates a team in the app, or belongs to one in WorkOS, and some
surfaces treat it as a workspace while others answer
`organization_workspaces_disabled`. The team looks set up, yet Slack settings,
previews or pull request updates refuse it.

## Symptom (what the user saw)

- 2026-12-20, production: the owner opened Slack settings for a team created
  through the app's team setup and got `organization_workspaces_disabled`.
  The team's chats worked, so it looked like a Slack bug.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-20 | config change on the prod host | Every surface except the signed-in HTTP routes, the GitHub browser route and the runtime's `scope_actor` still checked only `ZUSE_CLOUD_ORGANIZATION_IDS`: `access::authorize` as called by `Slack::access`, `access::for_member` (Slack and Discord members), the Slack workspace list, cloud previews, the pull request worker, GitHub joining, the hosted browser and plugin discovery. Teams created through setup were admitted only by the routes that also read `zuse_workspace_provisioning`. | All 9 current WorkOS organization ids were put into `ZUSE_CLOUD_ORGANIZATION_IDS`. Any team created after that is still locked out. |
| 2026-12-21 | `swarajbachu/every-team-gets-workspaces` | Same class, fixed at the root. | The allow-list is gone. One resolver, `access::organization_member` (deployment enabled and an active WorkOS membership), is what every single-team check calls; `access::runnable_organizations` (the actor's WorkOS memberships) is what every list calls. `ZUSE_CLOUD_ORGANIZATION_IDS` is no longer read. |
| 2026-12-28 | `swarajbachu/team-first-week-trial` | Billing sold a team the $1 first week (`plan_catalog`), and checkout refused it with `workspace_scope_not_supported`; `billing_required` would also have refused the team's computers during that week. A team had no other way to buy the $20 plan. | Both rules gone: a team's first week is a plan like the others, still once per workspace and per card. |

## Root causes

1. **Two answers to one question.** "May this team use workspaces?" had a
   static list in `Config`, a provisioning-row fallback added later in three
   places, and copies of the list in the runtime's scope authority, GitHub
   joining and the hosted browser. The fallback was patched into the surfaces
   someone happened to test.
2. **Lists built from configuration instead of from the person.** The Slack
   workspace picker and plugin discovery walked the static list and asked
   WorkOS about each id, so a new team could never appear.

## Fixes that worked / fixes that didn't

Worked (this PR; not yet deployed or verified in the real app):
- Deleting the list. WorkOS membership was already checked right after the
  list on every path, so it becomes the real gate, followed by each caller's
  role check. Billing (`workspace_plan::require_plan`: an organization owner
  needs its own plan, the $1 first week included, before any computer, wake,
  Intern call or automation) and seats (`require_workspace_seat`) never depended on the list.

Didn't:
- The `zuse_workspace_provisioning` fallback. It fixed only the surfaces it
  was added to, and still refused teams that exist only in WorkOS.
- Adding ids to the environment. Each new team needs a deploy-time edit.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| TEAM-1 | Every team the actor actively belongs to gets org workspaces; no static allow-list. Signed-in routes, Slack settings, linked Slack/Discord members, the pull request worker, the Slack and plugin workspace lists, runtime commands and previews admit a team created through setup and one that exists only in WorkOS; a non-member, a departed member or a billing-only member running work is refused; with `ORGANIZATION_WORKSPACES_ENABLED` off every team is refused. | `crates/cloud/src/access/team_gate_tests.rs` (`every_team_the_actor_belongs_to_gets_org_workspaces_without_an_allow_list`, `non_members_and_departed_members_are_refused`, `organization_workspaces_off_refuses_every_team`); `crates/cloud/src/runtime/team_access_tests.rs` (`runtime_gates_admit_every_team_the_member_belongs_to`, `runtime_gates_refuse_every_team_while_organization_workspaces_are_off`, PostgreSQL, CI `cloud.yml`) | ADDED |
| TEAM-2 | A plan the server offers a workspace can be bought by that workspace, and a workspace on any active plan, the first week included, may run computers. | `crates/cloud/src/billing/payments/checkout/tests.rs` `checkout_reuses_identities_recovers_customers_and_activates_subscription`; `crates/cloud/src/billing/workspace_plan.rs` tests (PostgreSQL) | ADDED |

## Before you add a team-scoped surface, read this

- [ ] Single team: call `access::organization_member` (or `authorize`,
      `for_member`, `member_access`, which call it), then check the role you
      need. Never compare the organization id with configuration or a table.
- [ ] A list of teams: start from `access::runnable_organizations`, the
      actor's own WorkOS memberships. Never walk configuration.
- [ ] A feature rollout (GitHub App, fast start) is a separate gate on the
      owner id (`access_policy::Accounts`), not a list of which teams exist.
- [ ] Cost: a new team has no free cloud. Confirm the surface goes through
      `require_workspace_plan` before it allocates or wakes a computer
      ([machine-cost.md](machine-cost.md)).

## Related

- [hosted-features-off.md](hosted-features-off.md): configuration that silently disables a shipped feature.
- [version-skew.md](version-skew.md): older desktops still receive the same error codes.
