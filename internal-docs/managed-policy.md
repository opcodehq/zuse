# Managed policy

One policy an administrator puts on a computer, followed by everything Zuse does there. The page for administrators, with a sample for each system and the list of what isn't covered, is `apps/docs/content/docs/reference/managed-policy.mdx`.

## Who does what

| Part | Where |
| --- | --- |
| Finding, checking and reading it | `crates/policy`. Nothing else opens the file, the preferences or the registry key. |
| What the rules mean | `crates/protocol/src/managed_policy.rs`. The engine and every client share it, so a client never judges a rule differently. |
| Holding the engine to it | `crates/engine/src/managed_policy.rs` |
| `zuse policy` | `crates/commands/src/policy.rs`. It reads the policy itself, so it answers without an engine. |
| Locks and the summary in settings | `crates/ui/src/settings/managed.rs`, and `ManagedLock.tsx` with `core/managed-policy.ts` on the web |

Code holds a `zuse_policy::Policy` and asks what is allowed right now. `Policy::machine()` is the one for this computer. The registry of agents carries it through the engine, and tests give the registry one of their own with `HarnessRegistry::with_policy`.

## Where the engine enforces it

1. `refusal` judges every call before it does anything. All clients, the command line, MCP and Interns go through the same service. A call meant for another computer isn't judged here, because that computer has its own policy.
2. `HarnessRegistry::govern` runs right before an agent gets a turn, whatever started it. A chat that asks for a higher access level gets the highest one allowed. Another agent or model is refused, and the chat says why. A turn without a model gets the first allowed one, because nobody can judge what an agent would pick itself.
3. `harness_models/transport.rs` asks again for each request of Zuse's own agent, together with the workspace's cloud model policy. Both have to allow the model, so the stricter one wins.

A few things start without a call or a turn and ask by themselves: cloud automations, automatic updates of Zuse and of the agents, usage data, remote access that comes back at startup, `zuse serve` and `zuse bridge`.

Some calls stay allowed on purpose. Looking at something, turning it off, deleting it or making it private never needs a rule, so a policy that arrives late doesn't lock in what it forbids. Bringing a cloud chat back to a computer is allowed for the same reason.

Hiding or locking a control is only a courtesy. An older client without the locks gets the engine's refusal, which names the organization and the rule.

## Which policy counts

- The file and every folder above it must belong to root and be writable by nobody else. A link is checked where it points as well. On Windows the key must belong to administrators, the system or the installer service, with no one else allowed to write. Otherwise the state is `Refused`, no rule applies, and settings and `zuse policy` say what is writable.
- A rule that can't be read applies at its strictest. So does one that is there twice, and one with a name that is up to two letters off. A policy that can't be read at all applies every rule at its strictest. An unknown name restricts nothing, since it may be a newer version's, and is reported.
- Only a development build reads `ZUSE_POLICY_ROOT`, which puts the place under another folder and trusts the current user. In a release, whatever a person can point elsewhere would be a way around the policy.

### WSL

The Windows app starts an engine inside a Linux distribution. It hands its rules over in `ZUSE_POLICY_FROM_HOST`, and the engine applies them on top of the distribution's own. The variable only ever adds rules, so setting it by hand restricts nobody else. The engine takes over a changed Windows policy the next time the app starts it.

## When the policy changes

A thread reads the policy again every 30 seconds. A change counts once it reads the same twice, two seconds apart, so a file that is still being written never applies half.

| Running at that moment | What happens |
| --- | --- |
| A turn the new rules allow | It goes on. Looser rules change nothing for it. |
| A turn whose agent, model or access level isn't allowed any more | It is stopped, and its chat says why. It isn't moved to another model or access level halfway, because the agent already acted on the old ones. |
| An agent without a turn that isn't allowed any more | It is closed without a note. The next message starts under the new rules. |
| Direct access, Tailscale, relay, account link, browser access for other devices, computer bridge | Closed. The saved choice stays, and applies again the next time Zuse starts under a policy that allows it. The account link comes back at once. |
| `zuse serve` opened to other devices | Its listener closes, it prints why, and the engine keeps running until Ctrl-C so agents can finish. |
| A chat linked to Slack, with sharing off | Its link stays, but no reply is posted and no worker of an Intern is linked. Replies written meanwhile count as posted, so they aren't sent later. |
| Usage data that wasn't sent yet | Dropped. |

## Adding a rule

Add a `Capability`, its name and its strictest value in the protocol, the calls that need it in `needs`, and whatever starts without a call. Then add the lock in both clients, the row in `zuse policy`, the docs and all three samples. A test in `crates/policy` fails when a sample misses a rule.

## What proves it

- `crates/policy`: trust, mistakes and formats on a temporary root, and that the samples are one and the same policy.
- `.github/workflows/managed-policy.yml`: the real places on macOS, Windows and Linux runners, with the published samples, once as an administrator leaves them and once writable by everyone.
- `crates/engine/tests/managed_policy.rs`: calls, messages and a change during a run, through the engine's own service.
