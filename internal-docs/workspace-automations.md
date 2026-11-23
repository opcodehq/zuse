# Project automations and intake

Automations persist project-scoped definitions and durable occurrence receipts.
They invoke `RuntimeControl.create_workspace` with the existing mailbox delivery,
repository/credential admission, resource limits, shared wallet and recovery.
They do not introduce another execution engine. Each admitted occurrence creates
its own creator-private task; receipt reporting exposes state and opaque IDs,
not that task's prompt/transcript.

Install the optional schema with the managed ledger installer:

```sh
python3 infra/cloud/database.py --environment staging apply-workspace-automations
```

This installs the workspace/billing foundations and `0071_workspace_automations.sql`.
Ordinary bootstrap does not apply it. Enable API reconciliation explicitly with
`ZUSE_WORKSPACE_AUTOMATIONS=1` and the configured workspace writer, WorkOS directory,
connection encryption authority and canonical runtime. Disabled reconciliation is
reported as `workerEnabled:false`; enabled definitions and event admissions reject
with `automation_worker_disabled`, rather than accepting work that has no worker.

The API supports workspace-admin definition list/save and content-member event
submission. Save uses an expected revision. Project, actor and creator membership
are immutable for an existing definition. Every definition runs as its configuring
human; other administrators cannot silently adopt that human's credentials by
editing it. Every occurrence revalidates membership, content role, project ownership
and the current definition revision before admission. Removal/reinvitation or
loss of the content role blocks pending work.

`definition.task` is the existing `CloudWorkspaceCreateRequest`, using real
project/provider/catalog model and connection IDs. `projectId`, `providerId`,
`baseRef`, `agent`, `model`, and `idempotencyKey` are required by that contract;
the configured authority also requires an eligible `agentConnectionId`. The
worker replaces the idempotency key with its durable occurrence ID and requests
mailbox delivery. External input is appended as explicitly untrusted event data,
not as credential, permission, owner or pricing authority. Fork sources and
pre-staged attachment assets are rejected in automation templates.

Supported triggers are on-demand, authenticated events, numeric five-field UTC
cron, Slack events and Linear issue events. Cron supports wildcards, lists,
ranges and steps; restricted day-of-month/day-of-week use OR semantics. Due
occurrences catch up from the saved due time, using the same receipt when a worker
restarts. At most 256 pending/leased occurrences are retained per definition.
Duplicate event IDs with different payload fingerprints are rejected. Intake
payloads are encrypted with the existing credential encryption authority.
Canonical runtime idempotency prevents a crash after admission from creating a
second billable task. Provider/transient errors retry; ineligible/revised/disabled
work is durably blocked and visible in content-free run reports.

## Slack and Linear

These are inbound adapters; this code sends no Slack/Linear messages and does not
claim external app installation or live webhook qualification.

Operator-configured verified installation bindings map external organizations to
one Zuse organization:

- `ZUSE_SLACK_SIGNING_SECRET` and `ZUSE_SLACK_WORKSPACE_BINDINGS`, for example
  `{"T_EXTERNAL":"org_WORKOS"}`.
- `ZUSE_LINEAR_WEBHOOK_SECRET` and `ZUSE_LINEAR_WORKSPACE_BINDINGS`, for example
  `{"external-organization-id":"org_WORKOS"}`.

The secret must be at least 16 bytes. Operators must establish these bindings from
the actual authorized installation; a workspace administrator cannot choose
another installation merely by submitting its identifier. Automation Slack
triggers additionally match the configured team/channel, ignore bot/subtype
messages, and deduplicate `event_id`. Linear triggers match the configured external
organization/team and deduplicate `Linear-Delivery`.

The endpoints are `POST /v1/workspace-intake/slack` and
`POST /v1/workspace-intake/linear`. Slack validates the raw-body `v0` signature and
five-minute request timestamp, including signed URL verification. Linear validates
the raw-body SHA-256 HMAC and signed payload timestamp within sixty seconds.
These follow [Slack's verification contract](https://docs.slack.dev/authentication/verifying-requests-from-slack/)
and [Linear's webhook contract](https://linear.app/developers/webhooks).

Focused tests cover cron matching, signature tampering, removed/reinvited/billing
principals, disabled admission, and an isolated PostgreSQL receipt fixture proving
encryption, replay identity, fingerprint conflict and revocation before execution.
Real signed public webhook delivery, WorkOS human membership and provider task
creation still require staging qualification; no mocked success certifies them.
