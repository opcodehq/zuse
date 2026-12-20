# Model names: the chip switches to a raw model id mid-chat

What a model is called was worked out separately by each surface. Each copy
had its own memory of labels and its own fallback, and every fallback ended in
the raw model id. When a cloud chat's catalog was rebuilt, the composer chip
lost the name it had shown a moment before.

## Symptom (what the user saw)

- In a cloud chat, the composer's model chip first read "GPT-6.3 Astra Medium".
  Mid-chat, while a catalog refresh was in flight (spinner beside the chip),
  it switched to `chatgpt/gpt-6.3-astra Medium`.
- Other places that named a model (chat details, the automation model field,
  the Intern form, the connection policy summary) showed raw ids such as
  `chatgpt/gpt-6.3-astra` or `custom` for any model their own table did not
  know.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-17 | production, desktop 0.28.0-preview.11, server `cloud-production-1af4919c` | The cloud chat's chip switched from "GPT-6.3 Astra" to `chatgpt/gpt-6.3-astra` mid-chat. The owner confirmed the label was right at first. | #1039 (branch `swarajbachu/stable-model-labels`): one resolver, described below. |
| 2026-12-18 | production, desktop 0.28.1, server `cloud-production-d29cd7ea` | After the owner switched a cloud chat's model, every message failed: "Agent or model unavailable" (`cloud_command_agent_catalog_invalid`, 06:12Z). Reading the model list ran live Codex discovery, which merged `chatgpt/…` models into the credits-only Zuse catalog. Its empty default is valid only while every model is a credit model, so the saved policy held a catalog the runtime refuses. | #1070 (`swarajbachu/cloud-catalogs-always-valid`): `installed_catalogs` gives any catalog without a valid default its first model, for every sent catalog, including policies already saved. |
| 2026-12-18 | production, server `27018564`, runtime booted 05:04Z | After #1070, the same cloud chat failed every message (any agent) with "Computer lost this turn / the computer restarted" (10:19Z, 12:33Z); the computer never restarted. At 06:12Z it had accepted the broken catalog (Zuse, empty default, subscription models) into its cache. #1070's repaired default then failed `CatalogUpdate::extends`, which required an unchanged default, so `update_catalog` raised `cloud_model_catalog_update_invalid` as a plain error: an unknown outcome, shown as a restart. | `swarajbachu/catalog-default-repair-accepted`: `extends` accepts a valid default replacing an empty or missing one; a refused catalog update is a definitive refusal ("Agent or model unavailable"), never an unknown outcome. Computers on older runtimes recover on their next launch, which fetches the repaired catalog. |

The existing test `a_local_pick_on_cloud_runs_the_same_model_through_the_resolver`
asserted that the chip read `chatgpt/gpt-6.3-astra`. Its fixture rows used the
id as the label, so the bug was encoded as the expected result.

## Root causes

1. **Three label memories, none complete.**
   - The picker kept a thread-local, in-memory table (`KNOWN_MODEL_LABELS`). It
     matched exact ids only and was empty after a restart.
   - The composer defaults kept a persisted table (`label_for`). Only local
     catalogs filled it, never cloud catalogs.
   - The client kept a third table, keyed by harness (`LEARNED_LABELS`).
2. **Every fallback chain ended in the raw id.** These copies each had their own
   chain: the selection label, the settings chip, chat details, the Intern
   form, the automation field and the connection policy summary.
3. **A cloud catalog is cleared and rebuilt on every context refresh.** These
   all reset the catalog: `bind_cloud_task`, `ensure_cloud`, `apply_cloud` and
   `restore_cloud_canvas`.
   - While it reloaded, or when the refreshed catalog lacked the model, the
     chip fell through the chain to the raw id.
   - A refreshed row whose label was just its id was shown as is. It also
     overwrote the remembered name.
4. **Prefixed ids never matched.** A native subscription id (`chatgpt/x`,
   `supergrok/x`) did not find the name learned for the agent's own `x`.

## Fixes that worked / fixes that didn't

Worked (#1039):

- **One resolver.** `zuse_protocol::model_names` (`crates/protocol/src/model_names.rs`)
  picks a name in this order:
  1. the row's own label, when it is readable (not just the id);
  2. any name a catalog showed for the id, or for the same model's unprefixed
     or prefixed id;
  3. the id humanised ("GPT-6.3 Astra"). It never returns the raw id.
- **Catalogs are named once, where they enter.** `name_rows` runs in both
  places: the local `apply_model_catalog` and the cloud `receive_cloud_models`.
  - Rows, chips and menus therefore agree.
  - A row that only repeats its id never replaces a known name.
- **Cloud labels are persisted like local ones,** so a restarted app names a
  cloud chat's model before its catalog arrives.
- **The old copies are deleted:** `KNOWN_MODEL_LABELS`, `known_model_label`,
  `remember_model_labels`, `ComposerDefaults::label_for`, `LEARNED_LABELS` and
  `learned_label`.
- **Every surface calls the resolver:** the composer chip, picker rows, chat
  details, the automation field, the Intern form, the connection policy summary
  and client chat rows.

Didn't:

- Adding one more lookup to the chip's fallback chain. It would have fixed the
  chip and left the other surfaces on their own copies, still ending in the raw
  id.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| NAME-1 | A catalog refresh never changes the chip's model name: not while the catalog is cleared, not when the refreshed row's label is just its id, and not when the refreshed catalog lacks the model. | `crates/ui/src/pickers/cloud_models.rs` `model_name_tests::a_catalog_refresh_never_changes_the_chip` | Added |
| NAME-2 | A native subscription id (`chatgpt/…`) takes the name of the agent's own id for the same model, on the chip and on the picker row. | `model_name_tests::a_prefixed_id_takes_its_agents_name`; `crates/protocol/src/model_names.rs` `tests::a_prefixed_id_reads_as_its_agents_name` | Added |
| NAME-3 | A model nothing has named still reads as a humanised name, never the raw id. | `model_name_tests::a_missing_model_still_reads_as_a_name`; `model_names::tests::a_model_nothing_named_still_reads_as_a_name` | Added |
| NAME-4 | A row whose label only repeats its id never replaces a known name. | `model_names::tests::a_row_that_only_repeats_its_id_never_replaces_a_name` | Added |
| NAME-6 | Every catalog sent to a computer has models and a valid default, even after live discovery merged models into it. | `crates/cloud/src/runtime/task_commands/catalogs.rs` `tests::discovery_into_the_credits_catalog_never_sends_an_invalid_catalog` | Added |
| NAME-5 | No surface names a model without the resolver. | MISSING. Spec below. | MISSING |

NAME-5 spec:

- **Where:** a source check in `scripts/`, written as a Python unittest. CI's
  "Script tests" step picks it up.
- **Assertion:** it fails when anything under `crates/ui/src`,
  `crates/client/src` or `crates/viewport/src` reintroduces a label fallback of
  the form `unwrap_or(id)`, `unwrap_or_else(|| id.to_owned())` or
  `unwrap_or_else(|| model.to_owned())` next to a model label lookup.
- **What it catches:** the next per-surface copy.

## Before you touch model labels, catalogs or the model picker, read this

1. Name a model only through `zuse_protocol::model_names::name` (or
   `crate::pickers::model_name` in the desktop). Never fall back to the id.
2. New catalog sources must pass through `name_rows` where they enter, like
   `apply_model_catalog` and `receive_cloud_models`.
3. Do not add another label table. Persist into `ComposerDefaults.model_labels`,
   the on-disk copy that teaches the resolver at load.
4. Test fixtures whose labels equal their ids model exactly this bug. Assert
   the humanised name, not the id.
5. Drive the real flow on staging:
   - open a cloud chat;
   - send a message;
   - while the reply runs and the catalog refreshes, watch the chip: the name
     must not change.

## Related

- [README.md](README.md), rule 1: one resolver per concept.
- [cloud-intern-parity.md](cloud-intern-parity.md): the same per-surface drift, for Intern state.
- [version-skew.md](version-skew.md): an older server's catalog rows may carry only ids; the resolver keeps them readable.
