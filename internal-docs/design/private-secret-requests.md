# Private secret requests

Status: private HTTPS operations and explicitly approved private commands implemented. See verification notes below.

## T3 source review

Inspected cached pingdotgg/t3code revision 572cf74275bc0fc4dcdaee754db64fb3d5b575c1.
See apps/server/src/secrets/SecretRequests.ts and
apps/server/src/mcp/toolkits/orchestrator/tools.ts in that repository.

T3 records request metadata and status separately from values. Its backend stores
values behind references, validates project ownership and a 24-hour lifetime,
and serializes consumption so a reference is used once. Failed deletion prevents
delivery. Answer handling checks that the request is pending and its run active.

Its optional file delivery writes through an exclusive temporary file (0600)
in a private directory (0700), renames it, and removes the stored copy. Cleanup
runs at startup and hourly. File cleanup uses modification time; this is not a
hard access deadline, and commands running as the owner can read the file.
The UI must not describe this mode as preventing agent access to the value.

## Zuse boundary

The existing viewport question UI submits answers through the durable
respondInput command. Native harness callbacks return those answers as tool text.
Neither route is suitable for secret values.

## Implemented flow

Both the desktop composer and web viewport render a dedicated password input.
It never borrows ordinary composer input, draft state, or durable answers.
Native tools and the MCP catalog expose `request_secret` with label, reason,
an operation mode. HTTPS mode accepts URL, method (GET/POST/PUT/PATCH/DELETE), and optional JSON body. Command mode accepts an absolute executable, argument array, absolute working directory, stdin or environment delivery, and a bounded timeout.
The card presents that exact operation for approval or decline. It expires
in ten minutes. Command mode discloses the weaker process/file boundary before approval.

`SubmitPrivateSecret` is a transient, device-routed RPC. It validates the
request's chat/request binding and active turn before resolving the input with
only a saved/declined marker. Ordinary QueueCommand submissions targeting a
private question are rejected before persistence. MCP requests use their origin
chat and one-shot RPC delivery rather than automatic replay.

The process-local broker uses random IDs, scoped ownership, bounded entries and
values, atomic one-use consumption, and zeroizing stored strings. RAII cleanup
removes requests on decline, cancellation, timeout, and dropped operations.
The broker never writes values to a temporary secret file. An approved command may intentionally persist a credential. Restart invalidates all requests.

The backend inserts a sensitive Authorization header for the exact approved
request. Redirects and proxy environment inheritance are disabled. DNS addresses
are checked against a conservative public-address policy and pinned for the
request; lookup and HTTP execution have time limits. Only HTTP status is
returned, with generic errors. Response bodies and headers are withheld even
when a remote server echoes credentials.

HTTPS mode supports bearer-authenticated public HTTPS operations only and withholds response bodies. It remains the default for existing callers.

Command mode delivers the value directly to the approved child process through
stdin (exact bytes, followed by EOF) or one named environment variable. It never
interpolates the value into executable arguments, command text, or question metadata.
There is no implicit shell: shell scripts require an explicitly approved shell
executable and arguments. Both stdout and stderr go to the null device, so even
an echo of the value cannot enter tool output. Results contain only success or
failure; spawn and IO errors are generic. Execution defaults to 60 seconds, is
limited to 1–300 seconds, and is cancelled with the operation. The immediate
child is killed on drop; Unix sets a restrictive file creation mask (077)
and kills its process group on completion,
timeout, cancellation, or drop. Detached descendants and Windows descendant
processes are not isolated by this mechanism.

This mode supports CLI authentication and commands that save configuration.
The card displays all command metadata, host context, delivery method, timeout,
and a warning that the process can read, save, or transmit the value. It does
not promise that the agent can never see a saved credential. A command that
writes credentials must set appropriate file permissions and avoid source
control, logs, and other persistent output itself. The broker does not create a
reusable credential handle or alter global environment state.

Example CLI authentication operation (use the actual absolute executable path
and checkout path on the execution host):

```json
{"mode":"command","label":"GitHub CLI token","reason":"Authenticate gh for repository operations","program":"/usr/bin/gh","args":["auth","login","--with-token"],"cwd":"/workspace/project","delivery":"stdin","timeout_seconds":60}
```

For a CLI reading an environment variable, use `"delivery":"env"` and
`"env_var":"SERVICE_API_KEY"` instead. The variable exists only in the child
and any descendants it starts. Use one approved command/script to perform all
steps that need the credential; every new private operation requires fresh entry.

Example agent tool call (the credential is entered only in the private card):

```json
{"label":"GitHub API token","reason":"Check API access","method":"GET","url":"https://api.github.com/user"}
```

The result is an HTTP status. The backend intentionally withholds `/user`'s
response body. Secret submission is bound to a fresh engine-instance namespace
as well as the chat and pending request, so profiles cannot reuse each other's
request metadata even when chat IDs overlap.

## 1Password references

The card also takes a 1Password reference (`op://vault/item/field`). The engine that
runs the agent reads the value when the card is submitted, so a client only ever
sends the reference. A reference that can't be read answers with the reason and
leaves the request pending. The rules for references live in
`zuse_protocol::secret_reference` and the reader in `zuse_providers::onepassword`,
which every other key field uses too.

## Security boundary

This protects normal agent context, transcripts, durable queues, and tool output.
It does not isolate the engine's address space from a hostile process with the
same OS identity, a debugger, administrator access, or a compromised UI/host.
Achieving that stronger guarantee requires an independently permissioned broker
process and OS restrictions on agent execution. This change does not claim that
boundary. Header/transport libraries and input editors may retain transient
copies; zeroizing broker storage is not a promise that every memory copy is wiped.

The authenticated user approves the exact destination and payload. As with any
credential entry, the receiving service must be trusted with the token.

## Future stronger isolation contract

1. An agent requests a secret with a label, purpose, and supported consuming
   operation. The transcript contains only metadata and pending/saved/declined/
   expired status. User input is masked and never copied to ordinary answers.
2. An authenticated, authorized transient endpoint accepts the value on the
   execution host. Do not put values in command queues, document synchronization,
   transcripts, telemetry, error bodies, or generic RPC request logging. Remote
   submission requires an authenticated encrypted transport.
3. Store values in a broker isolated from the agent OS identity. Return an opaque
   capability scoped to project, session, run, operation, expiry, and use count.
   A guessed or cross-session capability must fail. Validate scope at consumption.
4. Prefer fixed backend operations: the broker inserts credentials into an
   authenticated request to an approved destination and returns a validated,
   bounded response. It must never return authentication headers or raw request
   dumps. The agent cannot select an arbitrary destination for a credential.
5. Generic shell injection cannot promise that an agent never sees the value:
   the process can print, transform, persist, or transmit it. Environment variables,
   private files, and output redaction do not establish that guarantee. The implemented
   command mode uses an explicitly weaker, accurately labeled contract.
6. Use short deadlines checked on every consume, atomic one-use consumption,
   cancellation/revocation, bounded input sizes, and deletion on completion or
   expiry. Restart invalidates memory-only capabilities. Persistent storage needs
   a separately reviewed encryption/key-management design.

## Required verification before release

- Sentinel values absent from transcripts, durable queues, sync, logs, traces,
  errors, tool results, and reconnect snapshots.
- Cross-project/session/run use denied; expired, revoked, replayed, or concurrently
  consumed references denied; cancellation and duplicate submission handled.
- Agent filesystem and shell cannot access broker storage or broker credentials.
- Consuming operations reject arbitrary destinations and response echo of secrets.
- UI clears submitted input and offers decline; closed runs cannot accept values.

Automated tests cover broker scope, routing, replay, expiry, decline, cancellation,
public destination policy, and value-free errors. The integration test exercises
transient submission and scans chat data and persisted host files for a sentinel.
A real desktop interaction and a live credential/network operation require a
manual smoke test; do not use real credentials in automated tests.

## Earlier HTTPS-only verification

- Desktop and web viewport Cargo checks: passed. Linux development files were
  extracted locally for the check; system packages were not changed.
- Broker/security unit tests: 7 passed.
- MCP origin-binding test: 1 passed.
- Private submission integration test: 1 passed, including sentinel scans of
  transcript data and persisted host files.
- Existing native-tool regression suite: 12 passed.
- Question wizard regression tests: 8 passed.
- Git whitespace/error check: passed.

These checks used synthetic credentials. A live credential request and manual
interaction with the desktop/web secret cards were not exercised. OS-level
isolation against a hostile same-user process remains outside this change.

## Visual fixture

`private-secrets-fixture` renders the production desktop Composer's private
request card with isolated synthetic state. It captures empty and masked-token
states, without sending a credential or performing an HTTP operation. On Linux,
the capture helper reads only the fixture's own X11 window and requires Python
with Pillow and a working X11 display.

```sh
cargo run -j 2 -p zuse-ui --features appshots-fixture,browser-fixture --example private-secrets-fixture -- /tmp/private-secret-screenshots
```

The desktop and web question UI follows the attached tray structure in
`swarajbachu/zuse` (reference commit `c02d624db23b2317c14b7aff90526828b040eb67`):
a centered tray at 14/15 width above a full-width answer composer. Private
requests use a separate masked input with Decline immediately left of Approve
and use. Ordinary questions use the composer editor.

The fixture also captures empty and typed ordinary questions. Latest verified
captures are in `.context/question-composer-screenshots/` in this checkout.
Captures succeeded, but the fixture reports a ComposerInput handle leak during
shutdown; its process exit is not a passing runtime check. The last Decline button
move was compile checked after these captures.

## Command-mode verification

Synthetic tests cover stdin and environment injection into real child processes,
intentional configuration writes, secret echoes on both output streams,
invalid/read-only/declined operations, generic failures, timeout, cancellation,
and dropped-approval cleanup. Broker scope and replay tests apply to both modes.
These tests do not claim OS isolation or exercise a real credential.

Verified for this command-mode change:

- Engine broker/private-operation tests: 12 passed.
- End-to-end transient submission and persistence scans (HTTPS and command): 2 passed.
- Native tool regression suite, including both operation schemas: 13 passed.
- MCP origin-binding regression: 1 passed.
- Rust formatting and Git whitespace checks: passed.

No real credential or live CLI account was used. Desktop/web interactions were
not manually exercised for this change; UI changes only generalize secret input
and retry wording. On native tools the existing checkout working-directory
validation still applies before the private approval flow.
