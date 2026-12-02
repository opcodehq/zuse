# Scaleway Mac provisioning

The Apple silicon control-plane client lives in
`crates/cloud/src/providers/scaleway.rs`. It uses the worker's existing bounded
HTTP transport with X-Auth-Token authentication and project-scoped inspection.
The example below is an operator entry point for dedicated Macs.

The worker registry recognizes the `scaleway` provider when its credentials,
project, SSH key and pinned host-key file are configured. The dedicated Mac
adapter supplies allocation, inspection, SSH commands, uploads and delayed
deletion. Sleep returns an explicit rejection because Scaleway has no supported
hibernate/wake endpoint. The Mac remains billable until actually deleted.

For automatic first-start bootstrap, set SCW_RUNTIME_BINARY_FILE to an
operator-verified macOS arm64 runtime executable and SCW_RUNTIME_BINARY_SHA256
to its SHA-256. The worker validates and retains the release bytes at startup.
After delivery it uploads the runtime and bundled installer, creates the task
identity, installs launchd supervision and waits for a supervisor ping before
writing the readiness marker. Installation uses the server's API-provided sudo
password over the SSH input stream. API credentials stay in the worker.

Live workspace certification is pending. Install a verified macOS arm64 runtime
with `scaleway/install-macos.sh` on the Mac, which creates a dedicated `zuse` account
and group with home `/Users/zuse`. The installer places the runtime and launch
wrappers and registers a launchd supervisor. Its Python dependency must be
available at /usr/bin/python3. Xcode, licensing, Simulator runtimes, agent
executables and managed-base certification still need to be prepared and
verified on the actual Mac. No Scaleway managed base is advertised as ready.

The worker additionally needs absolute `SCW_SSH_KEY_FILE` and
`SCW_KNOWN_HOSTS_FILE` paths. Obtain and verify each rented Mac's SSH host key
through a trusted operator channel before adding it to that file. SSH rejects
unknown or changed keys. The private key must match a public key registered
with the Scaleway project. Interactive desktop streaming is pending.

## Configuration

Set SCW_SECRET_KEY and SCW_DEFAULT_PROJECT_ID in the operator's environment.
SCW_DEFAULT_ZONE defaults to fr-par-1. fr-par-3 is supported for the M1.
Register your operator SSH public key in the Scaleway project before provisioning.
The example prints server metadata, excluding sudo passwords and VNC URLs.

List hardware inventory before choosing a server type:

```bash
cargo run -p zuse-cloud --example scaleway_mac -- types
```

Create one Mac with the model's default OS. This starts a paid 24-hour minimum
lease. The name must start with zuse-. Each intent uses a new private receipt.
Serialize requests for the same workspace.

```bash
cargo run -p zuse-cloud --example scaleway_mac -- create zuse-mac-pilot M2-L .context/scaleway-pilot.jsonl --accept-24h-minimum
```

The intent is synced before sending the mutation and the server ID is appended
after success. If the request times out, keep the receipt and reconcile by name.
The create endpoint has no documented idempotency guarantee. An absent result
after a timeout does not prove that an in-flight creation cannot finish.
Never replay an uncertain create automatically.

```bash
cargo run -p zuse-cloud --example scaleway_mac -- find zuse-mac-pilot
cargo run -p zuse-cloud --example scaleway_mac -- inspect SERVER_UUID
```

Provider delivery means macOS is ready at the control plane. Verify SSH,
the Xcode license and toolchain, and Zuse enrollment separately.

Request cleanup explicitly. Deletion is scheduled for the earliest time the
provider permits it, including the minimum lease. Poll inspect until it returns
null before treating the machine as deleted. Closing SSH does not end billing.

```bash
cargo run -p zuse-cloud --example scaleway_mac -- schedule-delete SERVER_UUID
```

API shapes follow the first-party
[Scaleway Go SDK](https://github.com/scaleway/scaleway-sdk-go/blob/master/api/applesilicon/v1alpha1/applesilicon_sdk.go).

Runtime auto-updates are currently pinned for Scaleway. The existing release
catalog selects architecture without an operating-system field; selecting a
Linux aarch64 release for macOS would break the guest. Publish and verify a new
macOS bootstrap release before replacing the operator-selected binary.
