# Cloud launch choice

Which agent runs a cloud chat, on which model, and who pays is decided in one
place and carried unchanged. Terms: **Offer** and **Launch choice** (see
`GLOSSARY.md`).

## Modules

| Module | Owns |
|---|---|
| `crates/protocol/src/cloud_launch.rs` | `Offers`, `Offer`, `LaunchChoice`, `Preference`, `Refusal`. `Offers::choose` turns a preference into a choice; `Offers::admit` re-checks one; `Refusal::message(purpose)` words a refusal for new chat / handoff / Zapper / Slack. |
| `crates/cloud/src/managed_bases/offers.rs` | Building offers: per provider for a new chat (`build`), and for an existing chat from what its computer has installed (`for_chat`). One offer per connection, one for credits, one "connect required" per unconnected agent. Credits never absorb subscription models. |
| `crates/cloud/src/runtime/creation.rs` (`launch_choice`) | Keeps the admitted choice with the chat (`request_config.launchChoice`, plus `model` for older readers). |
| `crates/cloud/src/runtime.rs` (bootstrap) | Sends `launchChoice` to runtimes advertising `rust-launch-choice-v1`. |
| `apps/cloud-runtime/src/main.rs` | Starts from `launchChoice` (agent, harness, model); the old inference stays only for servers without it. |
| `crates/ui/src/pickers/cloud/launch.rs` | Desktop entry points: `cloud_offers`, `cloud_preference`, `cloud_launch_choice`, `picker_catalog`, `launch_fields`. |
| `crates/viewport/src/cloud/creation.rs` (`cloud_launch_choice`) | The same for the in-app chat view. |

## Flow

```
picker pick ──► Preference ──► Offers::choose ──► LaunchChoice ──► create request
                                   ▲                                  │
              context.providerOffers / taskOffers                      ▼
                                   │                      server admits, keeps
              server: offers::build / offers::for_chat     request_config.launchChoice
                                                                       │
                                                  bootstrap.launchChoice (capable runtimes)
                                                                       ▼
                                                runtime: agent + harness + model as given
```

## Rules

- Credits are chosen only for a credit model the member picked; never a default.
- A connection offer pays only for its own agent's models. Native subscription
  models (`chatgpt/…`, `supergrok/…`) stay on that agent's offer and run in
  Zuse's own harness (`LaunchChoice::harness`).
- An unconnected agent is named in the refusal ("Connect Claude for this
  workspace …"); a launch never silently switches to another agent.
- New and existing chats read offers from the same builder; an existing chat's
  offers are narrowed only to what its computer has installed.

## Compatibility

The server still publishes `agentCatalog`, `providerAgentCatalogs`, the task
`catalog` and `managedInferenceModelIds` unchanged, and accepts the same create
body, so older desktops, phones and the web app keep working. Runtimes that do
not advertise `rust-launch-choice-v1` receive the same bootstrap as before.

## Not yet moved

- Server admission still re-derives agent and billing per turn
  (`runtime/admission.rs`) and `create_workspace_impl` still makes its own
  checks; folding both into `Offers::admit` and splitting launch admission out
  of `creation.rs` is the next step.
- Client display rules that read the `managed/` prefix (badges, never
  auto-selecting credits) remain in `pickers.rs` / `run_selection.rs`.
