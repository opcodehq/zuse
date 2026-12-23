# Workspace automations

A workspace automation belongs to its creator's membership. Its chats follow the
workspace's new-chat sharing default, and the first message names the creator and
the automation. Runs use that membership's credentials and member limit, drawing
machine time from the workspace plan. A workspace owner or admin can disable a
teammate's automation from Settings. The creator can edit the definition and read
its run history.

A run starts a cloud turn, so the workspace's and its creator's budgets
(`workspace-billing.md`) apply to it. An automation's own spend limit covers runs on a
computer only.

Install the optional definitions table with the managed schema installer.

```sh
python3 infra/cloud/database.py --environment staging apply-workspace-automations
```

Run the cloud automation worker with `ZUSE_AUTOMATIONS_ENABLED=true` and
`ZUSE_WORKSPACE_AUTOMATIONS=1`. The API also needs both settings to accept enabled
definitions and incoming events. The worker uses the normal automation scheduler,
event receipts, retry deadlines and retention. A scheduled occurrence and its next
deadline commit together. The occurrence ID is also the chat launch's idempotency
key. This lets the worker resume after a lost launch acknowledgement.

The worker rechecks the definition revision and the creator's active membership
before launching. It blocks pending runs after removal, replacement of the
membership, a move to billing, or a change to the definition. Templates use the
normal project and agent connection identifiers. The worker passes external event
data to the agent as untrusted input.

## Triggers

On-demand, authenticated events, UTC cron, and Linear events are supported.
Numeric five-field cron accepts lists, ranges and steps. When both day fields are
restricted, either match triggers the schedule. Workspace Slack automations are
disabled.

Configure Linear intake with `ZUSE_LINEAR_WEBHOOK_SECRET` and
`ZUSE_LINEAR_WORKSPACE_BINDINGS`. Each binding maps an authorized external
organization to its Zuse workspace. Send deliveries to
`POST /v1/workspace-intake/linear`. Intake verifies the raw-body HMAC and signed
timestamp, matches the configured team, and deduplicates the delivery ID. The
event receipt stores an encrypted payload and rejects duplicate IDs with a
different payload while the receipt is retained.
