# Cloud model catalogs

## How it worked

Cloud launch context copied `providerAgentCatalogs` from certified managed-base
manifests (`managed_bases.rs`, certification fixtures). A computer also sealed
its own model list in `zuse_rust_task_command_policies` at creation. Admission
and the guest checked that list. Consequently a newer server-wide picker could
offer a model which an existing computer refused.

Local Zuse discovery already fetches provider models at runtime, caches them,
and forwards selected IDs. A model ID names a remote service, not an image file.
Codex fetches backend inventories into `~/.codex/models_cache.json` and accepts
explicit IDs independently of that cache; Claude accepts full IDs and aliases.
Local `model_catalogs` probes CLIs; native `harness_models` queries providers.
CLI compatibility can still require a platform update.
Sources: [Codex model manager](https://github.com/openai/codex/blob/main/codex-rs/models-manager/src/manager.rs),
[Claude models](https://code.claude.com/docs/en/model-config).

## What changed

One discovery implementation in `engine/harness_models` serves local and hosted
engines and launch catalog reads. Hosted credentials come from existing sealed
provider grants; they never import desktop login files. New capable cloud chats
run OpenAI/Grok through `HarnessId::Zuse`. Claude stays on Claude Code. Existing
Codex/Grok chats keep their execution harness.

New-chat catalogs merge certified choices with selected-account discovery
(OpenAI/Grok) and maintained full model IDs (Claude).
Existing-chat pickers read only that computer's policy catalog. Authenticated
live discoveries extend that policy additively and advance its revision.
Encrypted command bindings deliver the additive catalog before execution; bootstrap
also reports the actual policy revision. Older admitted commands remain valid
across additive updates. Changes cannot add installed agents or replace account
bindings. Workspace model policy and credits billing remain enforced.

The send-error detail no longer repeats its “Couldn't send” title.

## CLI updates and rollout

The existing control plane already serves signed, content-addressed per-agent
bundles with version, SHA-256, architecture, adapter and state-format metadata.
Guests poll at boot and every ten minutes (no new selection trigger), verify, install
side by side, then atomically replace the active `state.json` mapping at a safe
boundary. New processes use that mapping; running processes retain their binary.
This is equivalent to activating a verified tools directory by atomic symlink
swap, without a second tools-bundle format. Updates belong to the platform,
not the agent. Managed installs disable CLI self-updaters; the Codex app server
has none. See `infra/cloud/HARNESS_BUNDLES.md`.

Runtime updates are separate: `cloud-runtime/updates/agent.rs` also polls every
ten minutes and adopts signed runtimes in place.
Other tools use new models on old machines through live inventory and explicit
IDs, while updating agent tools independently of the machine image.

Publish a signed runtime with native-model and live-catalog capabilities, then
deploy the API/UI changes. Older computers adopt the runtime in place; no new
base image or recreation is needed. Native OpenAI/Grok model discovery does not
require a newer agent CLI. Publish a compatible signed Claude bundle when its
CLI needs newer model support. Credits inference remains a separate catalog.
