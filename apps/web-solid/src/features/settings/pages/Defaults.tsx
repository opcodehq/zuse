import { setView, view } from "@/core/view";
// Default models: how new chats start (crates/ui/src/settings/defaults.rs). The composer reads the same
// remembered defaults, so a choice here is what the next new chat offers.
import { Show } from "solid-js";
import { automaticReviewSupported, defaults, pinnedDefault, rememberHarness, type Sandbox, updateDefaults } from "@/features/composer/catalog";
import { providerName } from "../harness";
import { t } from "../i18n";
import { ModelPicker, offeredAgents, offeredModels } from "../ModelPicker";
import { PERMISSION_MODES } from "../prefs";
import { ReviewerPicker } from "@/features/review-loop/ReviewLoop";
import { MAX_ROUNDS, type ReviewLoopSettings } from "@/features/review-loop/model";
import { reviewDefaults, saveReviewDefaults } from "@/features/review-loop/store";
import { toast } from "@/ui/primitives";
import { Card, Group, Row, SectionTitle, Segmented, Select, Switch, WarningStrip } from "../widgets";

const ROUNDS = Array.from({ length: MAX_ROUNDS }, (_, index) => ({ value: String(index + 1), label: String(index + 1) }));
const saveReview = (change: Partial<ReviewLoopSettings>) =>
  void saveReviewDefaults(change).catch((error) => toast(`Couldn't save the default: ${error instanceof Error ? error.message : String(error)}`, "danger"));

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
            "These choices apply when you start a new chat. You can still change them from the composer.",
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
            <Show when={reviewDefaults()}>
              {(review) => (
                <>
                  <Row
                    top
                    title={t("native-review_loop", "Review loop")}
                    description={t("native-review_loop_default", "Another model reviews each change in new chats and sends back what it finds.")}
                  >
                    <Switch label="Review loop" checked={review().enabled} onChange={(enabled) => saveReview({ enabled })} />
                  </Row>
                  <Show when={review().enabled}>
                    <Row top title={t("native-review_loop_reviewer", "Reviewer")} description={t("native-review_loop_reviewer_default", "Automatic picks a different model from the chat's own.")}>
                      <ReviewerPicker width={256} device={null} value={review().reviewer} onChange={(reviewer) => saveReview({ reviewer })} />
                    </Row>
                    <Row top title={t("native-review_loop_rounds", "Rounds")} description={t("native-review_loop_rounds_default", "Most reviews per change.")}>
                      <Segmented label={t("native-review_loop_rounds", "Rounds")} value={String(review().maxRounds)} options={ROUNDS} onChange={(rounds) => saveReview({ maxRounds: Number(rounds) })} />
                    </Row>
                  </Show>
                </>
              )}
            </Show>
          </Card>
          <Show when={sandbox() === "auto" && harness() && !automaticReviewSupported(harness()!)}>
            <WarningStrip>{harnessName()} can't review actions on its own, so its new chats ask for approval instead.</WarningStrip>
          </Show>
        </Group>
      </div>
    </>
  );
}
