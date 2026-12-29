// Voice: who turns speech into text for the message box (crates/ui/src/dictation/model.rs). The choice is this browser's.
import { ModelAction, loading, problem, Progress } from "@/features/dictation/Model";
import { Words } from "@/features/dictation/Words";
import "@/features/dictation/dictation.css";
import { chosen, computerName, describe, offered, option, outdated, size, type Source } from "@/features/dictation/sources";
import { Show } from "solid-js";
import { t } from "../i18n";
import { setPref } from "../prefs";
import { ActionButton, Card, Group, Row, SectionTitle, Select } from "../widgets";

export function Voice() {
  const computer = () => ({ computer: computerName() });
  // A choice that isn't available now stays visible.
  const sources = (): Source[] => {
    const listed = offered()?.map(item => item.source) ?? [];
    const saved = chosen();
    return !saved || listed.includes(saved) ? listed : [...listed, saved];
  };
  const note = () => {
    const source = chosen();
    if (source && (!offered() || option())) return describe(source).note;
    if (source === "codex") return t("native-dictation_codex_missing", "Sign in to Codex under Agents to use it.");
    if (outdated()) return t("native-dictation_web_outdated", "Update Zuse on { $computer } to dictate here.", computer());
    if (offered()) return t("native-dictation_web_none", "{ $computer } can't run the speech model. You can dictate with Codex once it is signed in there.", computer());
    return undefined;
  };
  const model = () => (chosen() === "codex" ? undefined : option());
  const title = () => t("native-dictation_listener", "Transcribe with");
  return (
    <>
      <SectionTitle title={t("native-voice", "Voice")} description={t("native-dictation_about", "Talk instead of typing.")} />
      <div class="st-stack">
        <Group title={t("native-dictation", "Dictation")} description={t("native-dictation_web_how", "Select the microphone in the message box and talk. Select it again to add the text to your message.")}>
          <Card>
            <Row title={title()} description={note()}>
              <Show when={sources().length > 0}>
                <Select<Source | "">
                  label={title()}
                  value={chosen() ?? ""}
                  options={sources().map(source => ({ value: source, label: describe(source).label, detail: describe(source).note }))}
                  onChange={value => { if (value) setPref("dictation", value); }}
                  width={200}
                />
              </Show>
            </Row>
            <Show when={model()}>
              {current => (
                <ModelAction model={current()}>
                  {(action, run) => (
                    <Row
                      title={t("native-dictation_model", "Speech model")}
                      description={
                        <Show when={problem(current())} fallback={
                          <Show when={loading(current())} fallback={
                            current().readiness.state === "ready" && current().size
                              ? t("native-dictation_web_model_size", "{ $size } on { $computer }", { size: size(current().size!), ...computer() })
                              : t("native-dictation_model_missing", "Needed once. Works offline after that.")
                          }>
                            <Progress model={current()} />
                          </Show>
                        }>
                          {message => <span class="dct-problem" role="alert">{message()}</span>}
                        </Show>
                      }
                    >
                      <ActionButton tone={action().commit ? "solid" : "outlined"} onClick={run}>{action().label}</ActionButton>
                    </Row>
                  )}
                </ModelAction>
              )}
            </Show>
          </Card>
        </Group>
        <Words />
      </div>
    </>
  );
}
