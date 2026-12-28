# Paired remote access

The shared encrypted channel is implemented in `zuse-remote` for native and WASM. The engine owns persistent pairing grants, and the browser server exposes a binary paired RPC endpoint. Native and browser connection adapters plus pairing settings controls are implemented. Native controls still require desktop runtime acceptance; the operator-managed outbound broker and settings-owned connector are implemented; account-scoped provisioning and production relay acceptance remain pending. Existing device-room relay traffic retains its previous transport.

## Channel contract

A pairing capability contains a random 128-bit route ID and a random 256-bit pre-shared secret. Its explicit export is a versioned `#pair=` fragment. The secret wrapper redacts Debug output and zeroizes its key bytes on drop. Invitation parsing bounds input and rejects malformed or unsupported formats.

The fixed suite is `Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s`, implemented by [Snow](https://docs.rs/snow/0.10.0/snow/). The pair ID and protocol purpose are bound into the handshake prologue. Application data starts after the two-message handshake. Fresh ephemeral keys establish each connection; previous connection records cannot be accepted by a new channel. Cipher state and nonce sequencing come from Noise.

The [Noise specification](https://noiseprotocol.org/noise.html) limits each encrypted record to 65,535 bytes. The application layer fragments messages up to 16 MiB into ordered authenticated records. Receivers grow partial buffers as records arrive, with capacity bounded by the declared message limit. Authentication errors, invalid framing, reflection, replay and reordering close the channel permanently. Recovery requires a fresh handshake; this API has no plaintext fallback.

The native client and browser share the explicit `methods::retryable_read` classification. Only those read operations can redial after an uncertain RPC disconnect. Actions and unknown methods retain uncertainty instead of being repeated. This classification governs replay; execution-host authorization remains separate.

## Host authorization and transport

The canonical engine RPC exposes `CreatePairing {label}`, `ListPairings {}` and `RevokePairing {pairId}`. Creation returns `{peer, fragment}`; listing returns metadata only. A grant permits full control of the connected profile. There is no read-only pairing role. Controls reject a foreign `targetDeviceId`.

Each profile stores `pairing/peers.json` under its own store root. The directory is private (0700), files are private (0600), and an exclusive owner lock prevents competing authorities. Updates use a synced temporary file, atomic rename and directory sync. Failed persistence closes the authority and cancels its connection credentials. Damaged saved data is preserved and reported instead of silently reset.

Up to 32 devices may be saved. Invitations expire after ten minutes. The host makes a grant persistent only after a valid encrypted application request and before dispatching RPC; completing or replaying a handshake alone does not confirm it. Revocation and engine shutdown cancel active connection credentials. Already admitted agent jobs remain owned by the host.

`/api/paired-rpc/{pairId}` accepts binary Noise records and uses the existing canonical RPC dispatcher, including subscriptions and cancellation. The secret is never part of the endpoint URL. No cookie is required: explicit possession of the pairing capability supplies authentication. Text frames, invalid keys and malformed initial requests close the connection. Handshakes have ten seconds and initial application proof has thirty seconds. A shared limit of 64 paired sockets bounds pending and active connections. Explicit requests to another execution host are rejected so this endpoint cannot forward them through the old device-room relay.

## Connecting applications

Open Settings → Devices in the browser workspace, enter a device label and create an invitation. Copy its private link to the intended device. Opening it imports the capability, immediately removes the URL fragment and retains access in session storage for that tab. Reloading the tab makes a fresh Noise session. An invalid or revoked pairing never falls back to cookie-authenticated RPC. “Forget this browser’s pairing” removes the saved capability and reloads; save local drafts first.

Paired browser attachments use separate authenticated RPC connections, staging 45,000-byte chunks with sequence numbers and committing only after every acknowledgement. They never use the plaintext HTTP attachment route. Disconnects stop that upload instead of replaying requests. Workspace read subscriptions reopen after reconnect; actions retain their existing delivery uncertainty.

The desktop command accepts `zuse --paired-link-file /private/path/engine-link.txt`. The file contains only the copied private invitation URL. Imports are bounded and made private (0600 on Unix). An explicit paired destination skips local-daemon probing and embedded-engine creation, authenticates the remote host and reads its engine identity. Extra media connections use the same paired target. Reconnection never switches to a local engine or the legacy relay. Native Settings → Devices can create/copy/revoke invitations and open a pasted pairing link in a separate workspace window. Physical desktop runtime acceptance remains pending.

Paired origins require HTTPS; HTTP is accepted only on localhost for development. The native adapter uses the normal trusted-root TLS checks. Keep exported files private. The pairing secret is omitted from socket URLs, target Debug output and connection errors.

## Integration still required

- Persisted target selection and physical acceptance of connection management across desktop windows.
- Full browser and physical-device stalled-broker acceptance. Encrypted end-to-end challenges are implemented and verified through the shared state, native adversarial endpoint, actual direct/relay sessions and compiled browser periodic exchange described below. Paired mode rejects plaintext RPC and does not fall back after authentication failure.
- Host identity pinning and complete connection-target selection. Pairing secrets stay outside relay URLs, logs and ordinary settings metadata.
- Physical Mac/Linux and browser acceptance, revoked and expired keys, broker outages, profile/account changes and deployment packaging. A trusted application bundle remains necessary for browser-held capabilities.

## Evidence

Six native channel scenarios cover invitation round trips, wrong keys/identities, malformed authenticated framing, bidirectional boundaries through 16 MiB, tampering, replay, reflection, reordering and reconnect keys. A WASM compile check validates the portable primitive selection and browser randomness bindings; it does not establish browser runtime acceptance. The full ten-scenario live-client suite passes, including a real device-room fault that drops an actual successful action reply: one action executes, its caller receives uncertainty, and a separate read query can reconnect and retry. The browser WASM build also passes with the shared method classification.

Local logs: `.context/paired-channel-final-tests.log`, `.context/paired-channel-final-wasm-check.log`, `.context/relay-client-live-tests.log`, and `.context/relay-policy-browser-build.log`.

The host integration passes five authority scenarios, five actual binary WebSocket scenarios and an engine RPC restart/profile-isolation scenario. The existing nine HTTP/TLS/upload tests pass alongside them. Subscription cancellation and revocation drop canonical streams; successful encrypted traffic confirms pending grants. Failure fixtures cover damaged storage, failed confirmation persistence, expired invitations, wrong keys, plaintext requests and foreign host routing. Native authority code is excluded from the passing WASM compile check. Evidence: `.context/pairing-transport-final-tests.log`, `.context/pairing-engine-tests.log` and `.context/pairing-authority-wasm-check.log`.

Application adapter validation passes 29 remote/serve scenarios, including destination validation and a native paired client exercising canonical calls, streams and revocation. The browser runtime imports/copies invitations through the actual UI, removes fragments, retains tab access, transfers exact text/image bytes without HTTP uploads, preserves drafts after a forced disconnect, receives a completed live Claude response, and rejects work after revocation despite an authenticated owner cookie. Existing-tab invitation navigation and explicit forget/reload are exercised separately. Evidence is recorded in `.context/paired-browser-*-acceptance.json`. The browser fixture records only ciphertext metadata; no paired RPC frame was plaintext. Native desktop compilation is a CI gate and physical runtime acceptance remains pending.

## Settings-owned browser access

Native Settings → Devices exposes browser access status, start/stop, listen address, public HTTPS URL and certificate/key paths. The embedded engine owns this listener; RPC service clones cannot extend its ownership. Shutdown cancels listener admission before awaited cleanup and closes upgraded connections. Stopping browser access preserves saved device grants. A foreground server reports its existing listener instead of allowing a duplicate start; its process owns shutdown.

`BrowserAccessStatus`, `StartBrowserAccess` and `StopBrowserAccess` reject foreign targets. Status exposes no access token. The optional start parameters are `listen`, `publicOrigin`, `tlsCert`, `tlsKey` and `assets`. Non-loopback access requires an explicit HTTPS public origin; direct HTTPS also requires a certificate and matching key. Browser assets are discovered from `ZUSE_WEB_ASSETS`, an executable sibling `web`, macOS bundle `Resources/web`, or development `dist/web`. Starting direct browser access is currently explicit per engine session; direct-listener auto-start preferences and complete bundle assets packaging remain pending.

Three real-engine/control scenarios exercise start/stop/restart with a native paired RPC subscription, persisted grants, shutdown/drop ownership, duplicate admission and invalid/foreign settings. Evidence: `.context/native-pairing-browser-access-tests.log` and `.context/settings-engine-final-tests.log`.

## Operator-managed outbound relay

`zuse-relay` serves the browser assets and two rendezvous endpoints. Hosts authenticate `/api/paired-host/{pairId}` with an independent 64-hex-character operator token in an Authorization header. Clients use the existing `/api/paired-rpc/{pairId}` path. The broker forwards binary records and has no Noise secrets or canonical RPC dispatcher. A host must register before a client can connect. Client text frames are rejected. There are at most 256 host sockets and eight idle registrations per pair ID, with RAII route cleanup, bounded WebSocket messages, five-second send deadlines and link heartbeats.

`zuse serve --relay-origin ORIGIN --relay-host-token-file FILE` maintains four standby outbound sockets per saved grant, within the 32-grant profile limit. Claimed sockets become independent session workers and are replaced in the standby pool; completion retires them. Freshly created invitations register automatically. Expiry, revocation and shutdown cancel workers and sessions. Disconnection retries host registration with bounded backoff; each client connection performs fresh Noise authentication and application proof through the same host session as direct access. The existing shared 64-session host admission limit also applies to relayed RPC. Restarting a connector preserves grants and cannot replay actions. Private routing files are bounded and made 0600 on Unix; their contents are never in URLs or status metadata.

The foreground server advertises the broker origin for invitations while its local owner browser remains on the direct origin. Creation returns that public origin to native/browser controls. Browser-held capabilities therefore use the normal paired adapter without a second transport policy.

Three actual-socket relay scenarios cover concurrent native clients, 180 KB payloads, canonical subscriptions, profile routing rejection, revocation, connector process-task replacement, shutdown, unauthorized host registration, wrong pairing keys and rejected plaintext. The full transport suite remains a regression gate for the shared direct/relay session. Evidence: `.context/relay-transport-tests.log`.

Still pending: per-account host credential provisioning/rotation, broker restart/outage acceptance through browser and physical Mac/Linux clients, and production deployment. The global operator token is suitable for an operator-controlled relay; it is not a tenant authorization service. Control-frame pings are not proof that an untrusted broker can reach the execution host.

Connector cancellation is also a canonical RPC lifetime gate. Request tasks now have a connection-owned drop guard, so aborting the dispatcher cancels its subscriptions. Reusing a request ID cancels the previous task. The connector-replacement scenario asserts that its subscription guard is released; it failed before this fix (`.context/relay-cancellation-regression-before.log`) and passes afterward in the transport suite. Shared host writes have a 30-second deadline.

The connector keeps four standby sockets per grant and grows active workers independently, within 192 total workers per connector and the profile’s shared 64-session limit. Burst connection admission is described below; physical/browser outage acceptance remains open.

## Settings-owned outbound relay

Native and browser Settings → Devices provide relay URL and private host credential file fields, explicit start/stop and transport status refresh. The credential path refers to the engine computer. `RelayAccessStatus`, `StartRelayAccess {origin, hostTokenFile}` and `StopRelayAccess` belong to the connected profile and reject foreign targets. Status exposes only the normalized origin, running flag, broker socket/session counts and a sanitized terminal error, never credential contents or paths. A running connector with zero sockets does not establish broker reachability or encrypted application responsiveness. Grants are registered as they appear; no local HTTP listener or browser asset folder is required for outbound access.

The engine owns the connector. RPC clones cannot extend its lifetime; stop drains workers before admitting a replacement, cancels active relayed sessions and retains pairing grants. Direct and relay sessions share the profile's 64-session admission budget. Invitations advertise the relay origin while its connector is running and fall back to direct browser access after stop. Existing invitations retain their exported origin. The CLI relay flags now start this same connector, so Settings can inspect and stop a foreground server's relay too. Native invitation copying uses the creation receipt's origin instead of a cached browser origin.

Starting relay access saves the validated origin and absolute credential-file path in the connected profile's `relay-access.json`. The file is versioned, bound to this device, atomically replaced and private on Unix. Token contents are never copied into settings. Status reports `configured`, `autoStart` and the origin, without exposing the credential path. Native/browser Devices settings have a Start when Zuse opens switch; `SetRelayAutoStart {enabled}` saves that choice without changing the current connector. Stopping affects the current session and preserves the startup choice. With both form fields blank, Start resumes saved configuration through `ResumeRelayAccess`.

Runtime assembly restores an enabled configuration once after building the RPC service. A malformed/foreign saved record or missing credential leaves the engine running and exposes a sanitized Settings error. Disabling startup still works if the credential has disappeared. Shutdown cancels/drains the connector without changing the preference. Explicit server relay flags replace an automatically restored connector and save the supplied configuration. Settings controls serialize admission; admitted RPC mutations complete after their caller disconnects. Browser uncertain receipts reconcile with status reads instead of replaying a mutation.

Host credentials remain operator-issued private files. Automatic account credential provisioning/rotation and physical/browser outage recovery remain open. Real-broker cold-core and outage recovery checks establish native encrypted reconnection, not physical/browser acceptance or broker trust. Refresh status after reconnecting.


## Encrypted host heartbeat

Native and browser paired clients now confirm application responsiveness before exposing a connection. After the Noise handshake they send an encrypted transport message with the byte prefix `\0zuse-paired-heartbeat-v1:`, a request byte `0` and a fresh 16-byte random challenge. The host replies through the same channel with type byte `1` and the exact challenge. These fixed-size controls are disjoint from JSON RPC, never reach chat dispatch, and confirm the client's possession of its pairing secret. Live authorization, revocation and engine shutdown still gate the host session.

The initial reply has a ten-second deadline. After each matching reply the client waits twenty seconds before a new challenge; its reply deadline is sixty seconds. Unsolicited, reflected, malformed, stale or late replies fail the connection. Ordinary RPC traffic and WebSocket pongs cannot acknowledge a pending challenge. The native and WASM adapters use the same state machine with elapsed monotonic time. Desktop paired links check more often and give up sooner: LAN every 10 seconds and other routes every 15, both after 15 seconds of silence. On these links any authenticated record from the host gives a pending challenge another 15 seconds, because on slow Wi-Fi its reply waits behind that traffic, but the matching reply must still arrive within sixty seconds. After a network change the allowed silence is three seconds. A browser suspended beyond its deadline reconnects with fresh keys through the existing interrupted-request policy; uncertain mutations are not replayed. New clients require a host supporting these controls and report a confirmation failure for an older host. Updated hosts continue accepting older clients' existing JSON application proof.

Once a host receives heartbeat controls, ninety seconds without a complete authenticated client message closes that session; WebSocket pings do not extend it. Full encrypted writes and incoming dispatch backpressure have bounded deadlines, so a stalled recipient cannot indefinitely occupy the exchange loop. Relay Settings socket counts continue to describe transport ownership, rather than claim that an execution host answered a challenge.

The milestone passes two shared challenge-state regressions, a native endpoint that completes Noise but supplies only link pongs, and the actual direct/relay suites. A fresh compiled WASM browser pairing confirms the initial challenge and a later periodic binary exchange on one stable connection, clears its invitation fragment and persists the confirmed grant. No plaintext paired frames or screenshot fixtures are used. Physical desktop runtime, suspended-tab recovery and a rendered browser stalled-broker scenario remain separate acceptance gates.


## Concurrent media and connection admission

An assigned outbound socket leaves the four-socket standby count immediately. Its pool creates a replacement while the assigned worker serves its one encrypted session. When that session closes, its worker exits; it does not become an additional permanent standby. All pairing pools share a 192-worker budget: enough for 32 grants with four standby workers each and the profile’s 64 active sessions. Direct browser listeners and relayed connections still compete for the same 64 execution-host permits. Exhausting that budget does not create a second limit or replay a request.

The broker retains the presence of active registered hosts when their idle queue empties. A burst can wait for a replacement for up to five seconds before WebSocket upgrade. There are at most 64 such pending upgrades at a broker; unknown routes fail immediately. No agent request, attachment chunk or encrypted handshake is accepted from a queued client before a host is assigned. Full pending capacity returns HTTP 429; an absent host, expired wait or shutdown returns an unavailable response. Route notifications are registered before availability checks to avoid missed replacements. Registration ownership removes stale routes and wakes waiters on departure; shutdown releases pending admission.

A real-broker scenario opens 24 encrypted connections with one dial apiece while an existing subscription remains active, verifies separate payloads and revocation, and shuts down both owners. A real-engine scenario opens 16 upload connections alongside a chat subscription, commits exact file bytes, fills the shared session budget to verify refusal without expanding it, and verifies that completed uploads release their permits and excess workers. Broker-level socket coverage exercises replacement admission, a virtual five-second timeout and shutdown cleanup. These checks establish local concurrent transport/file behavior; rendered multi-file browser uploads, physical clients and hosted multi-tenant provisioning remain separate acceptance requirements.

## Managed account access target

The remaining hosted-account flow must reuse Zuse's existing account service and identity lifetime. Keep three owners separate: account linking/discovery, the reachable environment endpoint, and the execution host's authorization. Account sign-in alone must not report the machine as reachable. A saved exposure preference survives an ordinary process stop; explicit unlink or revocation must not silently recreate access.

The account service already has contracts for environment-link challenges, asymmetric environment proofs, managed endpoint provisioning, client-bound credentials, discovery and heartbeat. Integrate those contracts rather than introducing another sign-in service or treating the operator broker's global token as account authorization. Provisioning a hostname alone is insufficient: host-signed health/bootstrap responses, credential renewal, account/profile change fences and connector ownership must work together. The shared account-control client, profile-owned discovery/device/link RPCs, durable host link authority and account-authorized canonical RPC endpoint are implemented; see `managed-access.md`. Managed connector supervision, native transport restoration and environment-authenticated heartbeat publication are also implemented. Native/browser account-host controls, discovery and account-device revocation are implemented, and private invitations use the matching managed address. Account-scoped saved endpoint history, native account destination windows and in-place grant renewal are implemented. Browser account destination tabs, fresh authorization on reconnect and selected-host chunk uploads are implemented. Native account windows also reauthorize and recover after socket loss through a stable client without replaying actions. Native paired recovery is implemented through the same supervisor. Nested browser account destinations and live runtime/deployment acceptance remain pending.

Application traffic should use the selected environment endpoint, with the account control API handling discovery and authorization. Keep the existing encrypted paired channel, canonical RPC dispatcher, host responsiveness checks and uncertain-mutation policy. Credential renewal for an auxiliary request must not tear down an otherwise healthy application session. Authentication rejection is distinct from a transport outage; neither may trigger plaintext fallback or action replay.

Clients need one saved environment entry per verified execution-host identity, with ordered route metadata separate from private grants. Adding a reachable address must not duplicate the machine; losing an account route must not erase another authorized route. Existing conversations stay attached to their execution host. Connection status must distinguish configured intent, connector transport and confirmed host responsiveness.

A remotely displayed browser must operate on the execution computer so its local addresses, files and agent tabs remain host-owned. The current isolated iframe can show a direct-local or published URL; it does not provide host browser streaming. The desktop app opens the other computer's local pages through forwarded ports (below); the web app cannot listen on a port, so it still needs a published URL.

## Native paired recovery

Paired native windows now retain the backend/client and use the same lease, binding-revision, status and uncertainty handling as account windows. Every replacement socket starts fresh Noise authentication, confirms encrypted host responsiveness and verifies canonical engine identity before accepting workspace requests. The first verified engine contract remains pinned across reconnection; changed device, scope, SDK or capabilities require explicit reopening. Legacy paired hosts without `EngineInfo` retain the existing `LocalDevice` identity fallback. Account mode keeps strict `EngineInfo` admission. There is no plaintext or local-engine fallback.

Socket loss retries with bounded backoff and Retry wakes the existing loop. A verified invalid host proof blocks automatic attempts. Ambiguous socket/HTTP failures remain transient, including an opaque unavailable or revoked route; host authorization still refuses revoked or expired grants before dispatch. Recovery never repeats a pending action or transfers its queued frames to the replacement socket. The host and existing grants survive this viewport's shutdown; cancellation retires only its owned main and auxiliary sockets, including authentication still in flight. Auxiliary connections perform host-identity verification too.

The production native paired scenario restarts an actual encrypted WebSocket server at the same address, observes a lost write reply without repeating the write, reopens a subscription through the retained client, checks an auxiliary connection, detaches the viewport while a separately authorized client still works, and refuses a changed runtime on a later restart. The existing native account scenario passes against the shared supervisor, including coalesced UI-state recovery and account retirement. RPC library, direct paired/relay transport scenarios and the native desktop/CLI/viewport check pass. Evidence: `.context/paired-reconnect-{native-tests,account-tests,rpc-tests,socket-tests,native-check}.log`. These are local account/RPC service fixtures and production transport, not physical rendered input, suspend/resume, live provider/voice or deployed multi-device acceptance. Browser source/wire framing remain unchanged; nested account browser tabs and the broader replacement gates remain open.

## Choosing the fastest route

A paired host can be reached many ways, and the choice is automatic. `Link` and `RouteTable` in `zuse-remote` own the decisions; native desktop (`zuse_rpc::paired_link`), the browser and the mobile apps apply them. Noise authenticates the host and encrypts everything end to end, so a route is only a pipe: a stale address reaches another machine, fails the handshake and learns nothing. This is also why plain `ws://` is acceptable on private addresses.

Hosts report their reachable addresses in the attach reply and whenever they change. Learned routes replace earlier learned routes, invitation addresses stay, and they are saved without secrets for the next launch. Settings → Devices → Direct connections, or `zuse serve --lan`, starts a listener serving only paired RPC to private peers. Tailscale HTTPS is an option because it is the one direct route an HTTPS page can open. A shared-address-space IPv4 address is advertised as a tailnet only with Tailscale evidence, and cloud machines offer only their tailnet.

Connecting starts this network's last winner and adds other routes every 200 ms; the first through Noise wins. A connected client measures other routes with a real handshake and encrypted heartbeat. It moves when a route is at least 30% and 15 ms faster on two consecutive probes, or at equal speed when the route is a better class (LAN, then tailnet, direct, relay). It then rests for 30 seconds. A route that passes probes but fails to take over cools down for five minutes. Probing stops on LAN and only looks at better classes when the current route is already under the margin.

## Forwarded ports

In a chat on another computer, `localhost` means that computer. The desktop app makes such an address work here by listening on this computer's loopback and carrying each connection over the computer's own connection. `crates/ui/src/port_forward.rs` owns the forwards; browser tabs, links in replies and detected previews all go through its `local_address`.

- **Transport.** `OpenPortTunnel {port}` dials the port on the host and streams its bytes; `WritePortTunnel` carries the other direction (`zuse_preview::tunnel`). The bytes are raw TCP, so WebSockets, live reload, server-sent events and TLS work unchanged, over any route the connection uses. They use a separate socket (`media_client`), so page traffic does not delay chat.
- **Flow control.** The host stops reading a port after 64 unacknowledged 32 KiB chunks. The limit is per tunnel, so one stalled page does not stop another.
- **Port numbers.** The forward keeps the remote port's number when it is free here. Otherwise it takes any free port and the address is rewritten; the Browser tab shows both. Clicking the port there changes it (`forward_to`), and its last row forwards any other port; a taken number is then an error rather than swapped. The project's other detected servers are forwarded at the same time, because a page often calls an API on a second port. If that API's number is taken here, a page with the number written into it reaches this computer's server instead.
- **Which computer an address names.** Links, detected servers and saved tabs always use the other computer's port numbers. A tab keeps its own record of the local ports its pages had (`PagePorts`), because a forward can move or stop while the page stays open. Only typed or pasted addresses are ambiguous: the page's own port and the computer's own forwards come first, then a number only a forward has here.
- **Same machine.** A computer can share this one's loopback (WSL with mirrored networking). The first forward asks the host to dial a port only this process listens on; if a nonce comes back, addresses open directly and nothing is forwarded.
- **Access.** Any connection that may call these methods can already open a terminal on the host. The host refuses its own unauthenticated RPC ports. On this side the port is on loopback only, but every user of this computer can connect to it, as with `ssh -L`.
- **Lifetime.** Forwards belong to the app, not a tab, so a page stays open in the system browser. They end with Stop in the Browser tab, when the computer is removed, or when the app quits. A lost connection is dialed again on the next request. The forwards hold the computer's `Controller`, so they also follow an engine that was opened afresh.
- **Not covered.** Cloud computers refuse both methods and use private preview links. Older hosts answer with an unknown method, shown as a request to update them.

Tests: `crates/preview/tests/tunnel.rs`, `rpc::port_tunnels` in the engine, `port_forward::tests`, and `a_paired_computers_port_opens_here_and_survives_a_reconnect`, which runs over a real encrypted socket.

## Resumable sessions

The dispatcher, subscriptions and unacknowledged replies belong to a session shared by all of a profile's listeners and connectors. Each socket still does its own Noise handshake and heartbeat, then sends `PairedAttach`. Older hosts answer with an ordinary RPC error and the client continues without a session. Both sides count delivered application messages and retain what the peer has not acknowledged, so attaching elsewhere resends exactly what is missing: nothing is lost, repeated or executed twice. Hosts hold a detached session for 60 seconds, and clients stop trying after 50. Revocation or engine shutdown sends an end frame so clients stop at once. Past that point the existing interrupted-request policy applies: uncertain mutations are reported and never replayed.

Application messages over 1 KiB are compressed per message with LZ4 before sealing, since ciphertext cannot be compressed. Each message stands alone so one message's contents cannot influence another's size.

## Mobile

The iOS and Android apps own their sockets and call `zuse-mobile-bridge`'s `link*` operations, which drive the `Link` state machine. They report socket and network events and perform the returned effects, so route choice, moves and resume are decided once for both platforms. Both apps start a fresh connection on foreground, using the remembered route. Network changes while open go through the link. The apps' `zuse serve` address-and-token connections are single-route and do not use this path.

Evidence: `zuse-remote` state-machine tests; `crates/serve/tests/paired_link.rs` runs desktop and mobile links against real sockets, including resume and live upgrade; the portable Swift suite compiles and unit-tests the iOS transport on Linux. An emulator run exercised the packaged Android app against a real engine and relay: LAN, tailnet address, automatic tailnet-to-LAN upgrade, relay, remembered routes, a killed route, an airplane-mode drop and revocation. The emulator reaches this machine's tailnet address through its own NAT, so that run proves addressing and upgrade logic, not a phone's WireGuard path. iOS against a live host and physical devices on real Wi-Fi, cellular and Tailscale remain acceptance gates.

### Computers screen and SSH

The Android app keeps every way of reaching a computer on one Computers screen: each saved computer shows a status dot and one line ("Connected · Local network · 12 ms", "Reconnecting…", "Can’t reach · last connected 5 min ago"), and its detail page shows the route, how it was paired, the SSH host key and a Check connection walk-through. Adding a computer takes a QR code, a pasted link or SSH. Hosts no longer advertise mDNS or serve the one-time `/pair` code, so those flows are gone from the add screen; saved legacy entries still connect. A pasted invitation whose origin is loopback is refused with instructions to turn on Direct connections or run `zuse serve --lan`, since it can only work on that computer.

Pairing over SSH signs in with a key made on the phone (ECDSA P-256 in the encrypted vault; a password is only used once, to append that key to `~/.ssh/authorized_keys`, and is never stored). Host keys are trusted on first use and a changed key is refused. The phone runs `zuse pair --json` (falling back to plain `zuse pair` output on older CLIs), with common install directories added to PATH and `ZUSE_LANGUAGE=en` so messages stay recognizable. When the engine isn't running it offers to start `zuse serve` in the background (log file private to the user) or install it with `zuse daemon install --serve`. If the invitation is loopback-only, or the user asks for it, the computer is reached through an SSH local forward to the invitation's address as the computer sees it, and the invitation's origin is rewritten to that loopback port; Noise still authenticates the host, so the forward is just a pipe. Otherwise direct routes are tried for eight seconds before falling back to the tunnel. One SSH session per computer is shared by the open chat and the background inbox refresh and closes after a minute unused; network changes drop idle sessions.

Tailscale and Headscale need nothing special: both use the shared address space and `fd7a:115c:a1e0::/48`, the host advertises those routes when `tailscale status` confirms them, and the phone's failure hints check whether a VPN is active.

Evidence: the flow was driven on the Android emulator against a temporary OpenSSH server: refused key and recovery, pairing, cold relaunch, engine restart, and starting a stopped engine from the phone.

## Running on another machine

`zuse serve` finds the packaged web files itself, so one installed command is enough. The desktop app's `zuse` has it, and so does the standalone `zuse-cli` archive for machines without a display, which needs no desktop libraries. Three commands cover the common cases:

- `zuse serve --lan` serves this network and prints a private link and QR code.
- `zuse serve --account` signs in with a device code, links this computer to the account, and prints a link that works from anywhere.
- `zuse serve --lan --tailscale-serve` also publishes over Tailscale HTTPS, which browsers trust without a warning.

With a server already running, `zuse pair` creates another link and `pair --app` shows the QR code for the Zuse apps. `pair --json` prints `{"app", "browser", "selfSigned", "localOnly"}` on one line for scripts and the apps pairing over SSH. `zuse link` makes the computer available through the account, signing in with a device code first when needed, and `zuse unlink` reverses it. `zuse status` reports the local workspace and, when an engine answers on the loopback port, its account, linked computer, routes and browser origin. Pass `--ipc-port` when the server does not use the default (`ZUSE_IPC_PORT`, else 27654). `zuse login` and `zuse logout` are unrelated to remote access: they manage the workspace sync session.

`zuse daemon install --serve [serve flags]` keeps the server running as a systemd user unit, a launchd agent or a scheduled task; plain `zuse daemon install` runs `zuse headless` as before. The flags are written into the unit as given and checked at install time.

On Windows (`crates/commands/src/daemon/windows.rs`) the scheduled task runs a small supervisor, `zuse daemon run`, which starts the engine and starts it again after a crash. A task instead of a Windows service because agents need the user's profile, credential store and tools, and because only an administrator can install a service. A second trigger every minute brings back a killed supervisor; Windows ignores it while the supervisor runs. The supervisor holds the engine's stdin, and the engine ends when it closes (`--stop-with-stdin`), so a stop is graceful and an engine never outlives its supervisor. Setup stops the service before it replaces `zuse.exe` and starts it again afterwards. `scripts/test-windows-service.py` checks all of this on a Windows runner.

`zuse-server` is the old name of `zuse serve`. Packages still install it, and invoked under that name the standalone binary keeps the old interface: `zuse-server [serve flags]`, plus `pair`, `login`, `logout`, `link`, `unlink`, `status` and `mcp`, where `login` and `logout` are the engine's account sign-in.

### Why LAN browsers use HTTPS

The browser client is built with WebAssembly threads and draws through WebGPU. Browsers expose shared memory only to cross-origin-isolated pages and WebGPU only to secure contexts, so the app cannot start from a plain `http://192.168.x.x` page. Checked in Chromium: plain HTTP on a LAN address has neither, while a generated certificate the user has clicked through has both.

Direct access therefore opens a second listener, by default on port 27659, serving the app over HTTPS with a certificate generated for this computer. It is stored privately in the profile as `lan-https.json`. Addresses from earlier networks stay on the certificate, so returning to a known network does not repeat the browser warning. Paired apps keep using the plain listener, whose traffic is protected by Noise, and this HTTPS route is not advertised to them because they would reject the certificate.

The trade-off is the page itself. Chat traffic stays end-to-end encrypted, but the certificate warning means the browser cannot prove the app came from this computer, and someone able to intercept traffic on that network could serve a modified page. Use Tailscale HTTPS or an account link on networks you do not trust.

The app listener has no owner token, cookie session or `/api/rpc`: a browser reaching it still needs a pairing link. Non-private peers are dropped when the connection is accepted. Tailscale Serve points at a separate loopback listener with the same routes when web files are available.

### Invitations and saved computers

`CreatePairing` returns `browserOrigin` and `browserSelfSigned` beside `origin`. A public HTTPS origin serves both kinds of client. Otherwise `origin` is the paired-app route and `browserOrigin` is the best browser route: Tailscale HTTPS first, then the generated certificate.

After a paired connection succeeds, the browser saves that link in `zuse.paired-computers.v1` in local storage, keeping the 16 most recent. A tab with no link and no owner session reopens the latest one. Links are saved only once they have worked, so a bad link never becomes the default. Settings → Devices lists them with Open and Forget, and revoking the pairing on the host ends access regardless of what the browser holds. Each origin has its own list. Add computer connects within the same tab for trusted HTTPS origins, and opens private-network links in their own page so the browser can show its certificate prompt.

### Links with several addresses

`CreatePairing` also returns `alternates` (every direct LAN and tailnet address of the host) and `link`, the full app link. The link keeps one main address and carries the others after the code as `&via=<base64url JSON array>`, at most four. Clients put every address in the route table as invitation routes, so one code pairs at home over Wi-Fi and away over Tailscale. Hosts drop invalid or public plain-HTTP entries, and a damaged list costs only the extra addresses. Older clients cannot read links that carry `&via=`; links without alternates are unchanged.

`zuse://pair?link=<invitation>` opens an invitation in the desktop app (after a confirmation prompt) and in the iOS app. The pair dialog's Computer tab copies either form.

### Tailscale setup and HTTPS

`DirectAccessStatus` reports `tailscaleState` (`missing`, `stopped`, `signedOut`, `needsApproval`, `running`), `tailscaleLoginUrl`, `tailscaleName` and `hostOs`, and Settings offers the next step for each: download, open the app, sign in, approve, or a copied `tailscale up --operator=$USER` on Linux. The command is looked up beyond `PATH` (the macOS app bundle, Homebrew, `/usr/bin`, snap, Program Files). While Tailscale is not running, status re-checks on every call, and once it comes up the tailnet routes are advertised at once.

Turning the tailnet on turns Tailscale HTTPS on with it. Zuse claims port 443 when nothing else uses it on that machine (or when Zuse claimed it before, remembered as `servePort`), otherwise 27658. A failure is `tailscaleServeProblem`, a hint pointing at the tailnet's HTTPS certificate setting, not an error: paired apps work without it.

### Connecting over a tailnet without a code

The main direct listener also serves, to tailnet peers only:

- `GET /.well-known/zuse/host` → `{v, service: "zuse", name, deviceId, requests}`, for discovery.
- `POST /api/pair-requests` `{name, platform}` → `202 {id, secret, code, status, link?}`. Other peers get 403; more than eight waiting requests get 429. One open request per peer address.
- `GET /api/pair-requests/{id}` with `Authorization: Bearer <secret>` → `pending`, `approved` with the link (returned once), `denied`, or 404 `expired` after five minutes. `DELETE` withdraws.

The tailnet authenticates and encrypts the traffic, so the link may cross plain HTTP there; a LAN peer can never ask. Being on the tailnet is not permission: nothing is allowed automatically. The desktop app polls `ListPairRequests` every two seconds and shows each request as a card over every screen with Allow and Deny, plus a desktop notification (clicking it opens Settings → Devices, which lists them too). Each request carries the asking device's Tailscale login from `tailscale whois` and whether it is this machine's own account (tagged machines have none), so the owner sees who is asking, and the six-digit code to compare with the one on the asking device. An allowed request creates a pairing labelled `<name> · Tailscale` whose link puts the tailnet address first.

Desktop hosts list other Zuse computers on the tailnet (`DiscoverTailnetHosts`: online `tailscale status` peers that answer the host endpoint on the default port) under "On your tailnet", and `AskTailnetHost`, `TailnetAskStatus` and `CancelTailnetAsk` drive the request from the asking side. iOS cannot list tailnet peers, so Add computer offers "Connect over Tailscale" by name or 100.x address against the same endpoints. `zuse pair --tailscale` turns on the tailnet and Tailscale HTTPS before printing the code.
