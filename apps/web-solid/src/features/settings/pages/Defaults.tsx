import { setView, view } from "@/core/view";
// Default models: how new chats start (crates/ui/src/settings/defaults.rs). The composer reads the same
// remembered defaults, so a choice here is what the next new chat offers.
import { state } from "@/core/store";
import { toast } from "@/ui/primitives";
import { createEffect, createSignal, Show } from "solid-js";
import { automaticReviewSupported, defaults, pinnedDefault, rememberHarness, type Sandbox, updateDefaults } from "@/features/composer/catalog";
import { commandSandbox, loadCommandSandbox, saveCommandSandbox } from "@/features/composer/commandSandbox";
import { message } from "../data";
import { providerName } from "../harness";
import { t } from "../i18n";
import { ModelPicker, offeredAgents, offeredModels } from "../ModelPicker";
import { PERMISSION_MODES } from "../prefs";
import { Card, Group, Row, SectionTitle, Select, Switch, WarningStrip } from "../widgets";

export function Defaults() {
  const harness = () => view.preferences.defaultModel?.provider ?? null;
  const model = () => view.preferences.defaultModel?.model ?? null;
  const sandbox = (): Sandbox => defaults().sandbox ?? "workspace-write";
  const harnessName = () => (harness() ? (offeredAgents().find((h) => h.id === harness())?.name ?? providerName(harness()!)) : null);

  return (
    <>
      <SectionTitle
        title={t("settings-settings_page_default_models", "Default models")}
        description={t("native-choose_how_new_chats_start", "Choose how new chats start.")}
      />
      <div class="st-stack">
        <Group
          title={t("settings-settings_page_chat_defaults", "Chat defaults")}
          description={t(
            "settings-settings_page_these_choices_apply_when_you_start_a_new_chat_you_can_still_change_eit",
            "These choices apply when you start a new chat. You can still change either one from the composer.",
          )}
        >
          <Card>
            <Row
              top
              title={t("settings-settings_page_default_model", "Default model")}
              description={harnessName() ? `Model for new chats · ${harnessName()}` : "Model for new chats."}
            >
              <ModelPicker
                label="Default model"
                harness={harness()}
                model={model()}
                agentDefaultLabel="Agent default"
                placeholder={offeredAgents().length ? "Choose a model" : "No agents enabled"}
                disabled={!offeredAgents().length}
                onChange={(nextHarness, nextModel) =>
                  { const label = nextHarness && nextModel ? offeredModels(nextHarness).find(model => model.id === nextModel)?.label ?? nextModel : null;
                  setView(draft => { draft.preferences.defaultModel = nextHarness && nextModel ? pinnedDefault(nextHarness, nextModel, label!) : null; });
                  updateDefaults((draft) => {
                    if (!nextHarness) return;
                    rememberHarness(draft, nextHarness);
                    if (nextModel) {
                      const label = offeredModels(nextHarness).find((m) => m.id === nextModel)?.label ?? nextModel;
                      draft.models[nextHarness] = { id: nextModel, label };
                    } else delete draft.models[nextHarness];
                  }); }
                }
              />
            </Row>
            <Row
              top
              title={t("settings-settings_page_default_permission_mode", "Default permission mode")}
              description={t(
                "settings-settings_page_how_new_chats_handle_tool_calls_each_chat_can_override_this_from_the_c",
                "How new chats handle tool calls. Each chat can override this from the composer.",
              )}
            >
              <Select<Sandbox>
                label="Default permission mode"
                value={sandbox()}
                options={PERMISSION_MODES.map((mode) => ({ value: mode.value, label: mode.label, detail: mode.description }))}
                onChange={(value) => updateDefaults((draft) => (draft.sandbox = value))}
                width={256}
              />
            </Row>
          </Card>
          <Show when={sandbox() === "auto" && harness() && !automaticReviewSupported(harness()!)}>
            <WarningStrip>{harnessName()} can't review actions on its own, so its new chats ask for approval instead.</WarningStrip>
          </Show>
        </Group>
        <CommandSandbox />
      </div>
    </>
  );
}

/** One switch for every chat on this computer. Hidden until the engine says it has a sandbox to talk about. */
function CommandSandbox() {
  const [saving, setSaving] = createSignal(false);
  const title = () => t("settings-command_sandbox", "Sandbox commands");
  createEffect(() => (state.connection.kind === "connected" ? state.epoch : null), (epoch) => {
    if (epoch !== null) void loadCommandSandbox(null);
  });
  const save = async (enabled: boolean) => {
    setSaving(true);
    try {
      await saveCommandSandbox(enabled);
    } catch (error) {
      toast(`Couldn't change the sandbox: ${message(error)}`, "danger");
    } finally {
      setSaving(false);
    }
  };
  return (
    <Show when={commandSandbox(null)}>
      {(status) => (
        <Group title={t("settings-command_sandbox_group", "All chats on this computer")}>
          <Card>
            <Row
              top
              title={title()}
              description={status().unavailable
                ? `${t("settings-command_sandbox_unavailable", "Not available on this computer.")} ${status().unavailable}`
                : t("settings-command_sandbox_description", "Keeps Zuse's agent inside the chat's folder and off the network until you allow more. Full access is never sandboxed.")}
            >
              <Switch
                label={title()}
                checked={status().enabled && !status().unavailable}
                disabled={saving() || !!status().unavailable}
                onChange={(enabled) => void save(enabled)}
              />
            </Row>
          </Card>
        </Group>
      )}
    </Show>
  );
}
