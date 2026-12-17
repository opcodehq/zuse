# Reliability ledger

The bug classes that kept coming back in December 2026, written down so we stop
re-creating them. Each class file records what the user saw, every occurrence
with its date and PR, the real root causes, which fixes worked and which did
not, the invariants that keep the class closed, and a checklist to read before
touching that area.

Before changing cloud, Zapper, Slack, runtime, update or start code, read this
page and the class file for the area. Keep its invariants and their tests
green. Every new incident gets a row in the class's Occurrences table, or a new
class file when it fits none.

## Index

Status counts come from each file's Invariants table:

- **Tested**: a test or CI check on main enforces it. Partial coverage counts here and is flagged in the file.
- **Added**: a test or check added with this ledger.
- **Missing**: no automated guard yet. The file gives a precise test spec.

| Class | File | Invariants | Tested | Added | Missing |
|---|---|---|---|---|---|
| Cloud Zapper is not the local Zapper (UI and behaviour drift) | [cloud-zapper-parity.md](cloud-zapper-parity.md) | 17 | 13 | 3 | 1 (ZAP-17) |
| Cloud Zapper is not the local Zapper (UI and behaviour drift) | [cloud-zapper-parity.md](cloud-zapper-parity.md) | 20 | 13 | 4 | 3 (ZAP-9, 16, 17) |
| Cloud Zapper is not the local Zapper (UI and behaviour drift) | [cloud-zapper-parity.md](cloud-zapper-parity.md) | 19 | 13 | 3 | 3 (ZAP-9, 16, 19) |
| Version skew between desktop, server and runtime | [version-skew.md](version-skew.md) | 15 | 10 | 1 | 4 (SKEW-10, 12, 13, 14) |
| Silent machine cost, computers that never sleep | [machine-cost.md](machine-cost.md) | 16 | 10 | 3 | 3 (COST-06, 15, 16) |
| Updates that block work or never apply | [updates.md](updates.md) | 16 | 11 | 4 | 1 (UPD-15) |
| Base and runtime rollouts breaking new computers | [base-runtime-rollouts.md](base-runtime-rollouts.md) | 10 | 6 | 1 | 3 (ROLL-2, 3, 10) |
| Slack delivery | [slack-delivery.md](slack-delivery.md) | 18 | 14 | 1 | 3 (SLACK-8, 17, 18) |
| Agent work killing the runtime | [runtime-killed-by-agent-work.md](runtime-killed-by-agent-work.md) | 12 | 10 | 0 | 2 (KILL-11, 12), and KILL-7 unit half |
| Things merged to the wrong base | [wrong-merge-base.md](wrong-merge-base.md) | 7 | 0 | 3 | 4 (BASE-2 manual by design, 4, 5, 6) |
| Startup speed regressions (investigation ongoing) | [startup-speed.md](startup-speed.md) | 9 | 5 | 0 | 4 (START-4, 5, 6, 9) |
| Verification gaps: scripts reported as "verified" | [verification-gaps.md](verification-gaps.md) | 8 | 2 | 1 | 5 (VER-4, 5, 6, 7, 8) |
| Command sender identity: Slack requests refused, stuck computer | [command-sender-identity.md](command-sender-identity.md) | 6 | 5 | 1 | 0 |
| Lost in-flight work: a session restart stops every agent | [lost-in-flight-work.md](lost-in-flight-work.md) | 4 | 0 | 1 | 3 (WORK-1, 3, 4) |
| Silent turn failures: a turn that never starts reads as "working" forever | [silent-turn-failures.md](silent-turn-failures.md) | 2 | 0 | 0 | 2 (SILENT-1, 2) |
| Visible reconnects | [reconnect.md](reconnect.md) | see file | | | |
| **Total (excluding reconnect)** | | **138** | **79** | **15** | **44** |
| **Total (excluding reconnect)** | | **141** | **79** | **16** | **46** |
| **Total (excluding reconnect)** | | **143** | **79** | **16** | **48** |
| **Total (excluding reconnect)** | | **140** | **79** | **15** | **46** |
| Model names: the chip switches to a raw id mid-chat | [model-names.md](model-names.md) | 5 | 0 | 4 | 1 (NAME-5) |
| Visible reconnects | [reconnect.md](reconnect.md) | see file | | | |
| **Total (excluding reconnect)** | | **143** | **79** | **17** | **47** |
| **Total (excluding reconnect)** | | **138** | **86** | **14** | **38** |
| Inference relay: replies dropped for being slow, and charged anyway | [inference-relay.md](inference-relay.md) | 5 | 0 | 4 | 1 (INF-5) |
| Visible reconnects | [reconnect.md](reconnect.md) | see file | | | |
| **Total (excluding reconnect)** | | **143** | **79** | **17** | **47** |

Open work that will flip rows from Missing to Tested when it merges:

- `swarajbachu/waiting-is-not-working`: a chat waiting for input no longer counts as active (COST-02, UPD-10, UPD-11).
- `swarajbachu/zapper-kickoff-on-start` and `swarajbachu/deleted-zapper-closes-everywhere`: the cloud Zapper becomes the local Zapper UI over a relayed engine (ZAP-9, ZAP-16, ZAP-17).
- `swarajbachu/zapper-kickoff-on-start`: the cloud Zapper becomes the local Zapper UI over a relayed engine (ZAP-9).
| **Total (excluding reconnect)** | | **138** | **79** | **16** | **43** |

Open work that will flip rows from Missing to Tested when it merges:

- `swarajbachu/zapper-kickoff-on-start` and `swarajbachu/deleted-zapper-closes-everywhere`: the cloud Zapper becomes the local Zapper UI over a relayed engine (ZAP-9, ZAP-17).
- `swarajbachu/slack-command-delivery`: Slack chats move to `server-admitted-v2` with the Slack label carried on task commands (SLACK-8).

When one of these lands, update the Status column in the same PR.

## Rules distilled from every class

These are the patterns behind most of the occurrences. A change that breaks one
of them needs a written reason in its PR.

1. **One resolver per concept, no per-surface copies.** Which computer a call
   targets, who owns a thread, which model a launch runs on, who sent a command,
   whether a chat is busy: each has exactly one function, and every surface
   calls it. Cloud Zapper drift (#1005, #1006, #1029, #1035), the Slack
   nested-actor rejection (#911) and the 15-hour awake computer (busy defined
   in seven places) all came from the same concept being re-derived.
2. **Policy follows the thing, never the transport.** "Is this a Zapper chat?"
   decides access, admission and UI chrome. "Is this a cloud chat?" never does.
   A cloud surface is the local surface fed by a relayed data source. Do not
   add cloud-only branches next to local ones.
3. **Protocols are additive and gated by capabilities.** New fields are
   optional, unknown enum variants decode to a fallback, and a new message kind
   goes only to peers that advertise it. Never gate on version comparisons.
   Every cross-process change states what the previously released app and the
   oldest live runtime do with it ([version-skew.md](version-skew.md)).
4. **Every in-progress state has a deadline, and only working counts as busy.**
   Turns, launches, repairs, downloads and lifecycle operations resolve to a
   visible state on their own. Waiting for a person is not work, so it must not
   keep a computer awake or hold an update. Failure never leaves a provider
   machine running.
5. **Updates never sit on the message path.** Downloads happen in the
   background, the swap happens at a safe boundary, and a failed update falls
   back to the current version. A user's message is never slowed by an update.
6. **Certification must exercise first start.** A base or runtime is not
   certified until a brand-new computer has booted from it, enrolled, run a turn,
   updated in place and run another turn. `--version` and a supervisor ping
   prove nothing ([base-runtime-rollouts.md](base-runtime-rollouts.md)).
7. **The runtime is protected from the work it hosts.** Agent processes run in
   their own slice and memory budget, repair only touches services it owns, and
   a killed runtime rejoins on its own.
8. **One production rollout at a time.** Ship one server deploy, base or
   runtime promotion, verify it with the everyday flows in the real app, then
   ship the next. If a flow breaks, roll back first and investigate second.
9. **Real-app verification, not scripts.** API scripts, unit tests and health
   checks are not verification. A release gate that tested nothing must fail,
   not pass. Name exactly which flows were driven in the real app and list
   everything else as not verified ([verification-gaps.md](verification-gaps.md)).
10. **Merges land on main.** Check the base before merging a stacked PR, merge
    stacks as a stack, and never merge while a helper may still push
    ([wrong-merge-base.md](wrong-merge-base.md)).
11. **Commit and push early; keep state in files.** A session restart stops
    every helper, build and waiter at once. Work that is uncommitted, or only
    described in chat, is at risk until it is pushed. Run
    `scripts/unsaved_work.sh` before ending a session and after a restart, and
    wrap every cargo call in the shared build lock
    ([lost-in-flight-work.md](lost-in-flight-work.md)).
12. **Refusal cleans up after itself.** Check admission before creating
    computers or chats. When work is refused after something was created for
    it, release what was created ([command-sender-identity.md](command-sender-identity.md)).
13. **Fix the class, not the symptom.** When a second bug shares a root with the
    first, stop patching. Write one redesign PR (one type, one resolver, old
    paths deleted) with a test that would have caught both.

## Adding an entry

For a new incident in a known class:

1. Add a row to the class file's Occurrences table: date, PR or commit, what
   broke, fix attempt.
2. If the incident got past an existing invariant, say why in "Fixes that
   didn't", and tighten the invariant or its test.
3. If no invariant covers it, add one with the next ID. Name the test that
   enforces it, or mark it MISSING with a spec precise enough to write: where
   the test lives, its setup, the action, the assertion and the bug it catches.
4. Update the counts in the index above.

For a new class, copy the section layout of an existing file:

- Symptom
- Occurrences
- Root causes
- Fixes that worked / fixes that didn't
- Invariants
- Before you touch X, read this
- Related

Then add a row to the index.

Tests follow [internal-docs/testing.md](../testing.md): each one must catch a
bug we have already shipped or a realistic one, through the public surface.
