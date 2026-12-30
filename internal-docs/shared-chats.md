# Shared chat links

A link that lets others watch a chat that runs on someone's own computer: live
while the computer is connected, and the last kept copy when it isn't. It is
for anyone who has it or for certain people, and runs out after a day unless
its owner extends it. View only. Cloud chats are shared inside a workspace instead
(`crates/cloud/src/routes/chat_sharing.rs`).

## How it works

```text
computer ── one outbound WebSocket ──▶ relay ── a WebSocket each ──▶ viewers
                                         │
                                         └─ last sealed copy in object storage
```

- **Link:** `https://<web app>/j/<share id>#<secret>`. The secret is after the
  `#`, so browsers never send it.
- **Encryption:** the computer compresses each frame and seals it with
  AES-256-GCM. The key and the viewer's token are both derived from the secret
  (HKDF-SHA256). The servers see the token and keep its hash, never the secret,
  so they can pass on and keep frames but can't read them. A sealed frame is bound to its share and
  its place in the stream. Browsers run the page we serve, so this protects
  stored data and the relay, not against a changed web app.
- **Nothing connects to the computer.** The relay takes only frames from it and
  tells it who is watching. A viewer's connection has no message after the
  first that the server acts on: any other closes it.

| Part | Where |
| --- | --- |
| Wire format | `crates/protocol/src/shared_chats.rs` |
| Links, storage | `crates/cloud/src/shared_chats.rs`, migration `0126` |
| Who is connected, and the frames kept for them | `crates/cloud/src/shared_chats/relay.rs` |
| What one viewer is sent next | `crates/cloud/src/shared_chats/watching.rs` |
| Sockets and routes | `crates/cloud/src/shared_chats/sockets.rs` |
| Who is signed in to the web app | `crates/cloud/src/shared_chats/visitors.rs` |
| Links and connection on the computer | `crates/engine/src/shared_chats.rs` |
| What viewers may see | `crates/engine/src/shared_chats/present.rs` |
| The page | `apps/web-solid/share.html`, `src/features/shared-chat` |
| Desktop dialog and Share button | `crates/viewport/src/chat_sharing/{link,link_dialog}.rs` |

## What viewers see

`present.rs` builds every part from what may be shown, so a new kind of part or
field stays private until someone allows it. Shown: messages, the agent's
questions with their options, that something failed, and for each step its name
and subject (a file's path, a command's first line, a search or a web address,
cut to 80 characters).

Never shown: tool output, file contents, tool inputs, approvals (they quote the
input), answers, error text, thoughts, attachments, pictures, visuals, blocks,
other chats and computers, and messages the app
writes to the agent itself (`APP_MESSAGE` ids), such as an answer delivered late. Messages leave out what was added
for the agent: text read from other apps' windows, and the full prompt behind a
message from Slack, GitHub or an Intern, blocks such as a pull request brief or a quoted
reply, review comments, and the CI logs and trigger data in automatic messages. `presentation/words.rs` holds that rule: whatever adds
context to a message has its counterpart there. The title is shown as it is. The home folder reads as `~`. Things
that look like credentials in commands are hidden, which is a safety net and not
a promise: messages are shown as written.

## Traffic, memory and cost

The database is read when someone connects (one row each), never on a timer.

- With nobody watching, a computer sends one copy after each finished reply.
- With someone watching, it sends a snapshot, then changes at most four times a
  second. The relay keeps the snapshot and the changes since; each viewer holds
  only its place, so a reconnect gets what it missed. When the changes outgrow
  the snapshot the relay asks for a new one, and viewers who are up to date
  aren't sent it. It asks at most every 10 seconds.
- Frames travel in 64 KB pieces both ways. Every frame counts toward one 64 MB
  limit from its first piece until the last viewer is done with it, kept copies
  included. Without room, a frame is dropped and asked for again later. Many
  people opening an offline chat read its copy from storage once.
- A room is dropped a minute after its last viewer leaves.

Limits: 50 links, 8 connected computers and 16 MB of the memory per account, 50 viewers per link,
2 MB per sealed frame (older messages are left out beyond that), 5 GB per link
per day. `shared_chat_traffic_high` is logged when all links together pass 5 GB
in a day. Counts are per process and start again when the API restarts.

## Who may do what

A computer signs in with its account to connect, then shows the token it made
for each link. Viewers show the token derived from the link. Neither works in
the other's place.

After the token, `admit_viewer` decides, and tells the page what is missing:

- **Anyone with the link:** they give a name first. Nobody checks it.
- **Certain people:** they sign in to the web app, and their account's verified
  email address has to be one the owner added. The name is the account's. The
  computer keeps the addresses and sends the server a hash of each, salted with
  the share's id. That keeps a list of addresses out of the database; it isn't
  a secret from us, as an address can be guessed and checked, and the server
  sees the address of whoever signs in.

The relay knows the names of the people watching, passes them to the owner's
computer and stores none. A viewer who is signed in uses one of the web app's
sessions (`crates/cloud/src/hosted_browser.rs`), which are limited for everyone
together.

## Running out

A link works for 24 hours unless its owner picks another time. Time added later goes on top of what is left, up to 30 days from now.
Then nobody can open it, whoever is watching is told, and the computer stops
sending. The same link works again once it is extended. A week after it ran out
the computer stops it for good, with its kept copy. If that computer is gone,
the copy is deleted when the account next makes a link, or is deleted.

Changing who a link is for, or how long it works, closes every viewer's
connection without a word (`Hub::revise`): pages reconnect and are let in again
by the new rules. A viewer checked just before the change is caught too.

## Stopping

Stopping invalidates both tokens, disconnects everyone, waits for copies on
their way to storage, deletes the kept copies, then the row. If the server can't
be reached the computer stops sending at once, says the link may still open, and
keeps trying, also without a connection to the relay. Deleting the chat,
or moving it to another computer or the cloud, stops its link. Asking to delete the account stops all of them at once, also while the feature is off.
Signing out pauses sending until the same account is back; viewers see the kept
copy meanwhile.

## Turning it on

1. Apply migration `0126_shared_chats.sql`.
2. Deploy the API with `ZUSE_CLOUD_SHARED_CHATS=1`. It needs
   `ZUSE_CLOUD_BROWSER_ORIGIN` and the transcript object storage; the API
   refuses to start without them.
3. Deploy the web app, whose Worker serves `/j/*`.
4. Only then release the desktop app: its Share button shows on local chats
   whether or not the API has links turned on.

The relay runs inside the API process. It shares only the database pool and
object storage with it, so it can move to its own process by mounting
`shared_chats::routes()` there. All sockets of one link must reach one process.

## Next: one MCP address

The computer's connection is named for the relay, not for sharing
(`/v1/relay/host`, `zuse.relay.v1`), so other traffic can use it. Reaching a
computer's MCP server through it is different in kind: an outside app would ask
the computer to do things. It needs its own message types and its own sign-in,
the computer must check its own grants for every request
(`crates/engine/src/rpc/mcp_access.rs`), and a share token must never be
accepted for it.
