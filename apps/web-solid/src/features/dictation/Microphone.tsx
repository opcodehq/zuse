// The microphone in the message box. The first press sets up what the connected computer needs.
import { hostedBrowser } from "@/core/auth";
import { navigate } from "@/core/view";
import { t } from "@/features/settings/i18n";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { Popover } from "@kobalte/core/popover";
import { createEffect, createSignal, Match, Show, Switch } from "solid-js";
import "./dictation.css";
import { cancelDictation, finishDictation, notice, phase, startDictation, startedAt } from "./dictation";
import { fraction, loading, ModelAction, problem, progressText } from "./Model";
import { computerName, offered, outdated, pending, ready } from "./sources";
import { Wave } from "./Wave";

const clock = (ms: number) => `${Math.floor(ms / 60_000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, "0")}`;

export function Microphone(props: { draftKey: string }) {
  const [setup, setSetup] = createSignal(false);
  const [now, setNow] = createSignal(0);
  createEffect(() => phase() === "listening", listening => {
    if (!listening) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(timer);
  });
  createEffect(() => phase() !== "idle", active => {
    if (!active) return;
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      cancelDictation();
    };
    window.addEventListener("keydown", escape, true);
    return () => window.removeEventListener("keydown", escape, true);
  });
  // Another chat's message box must not get these words.
  createEffect(() => props.draftKey, () => cancelDictation);

  const label = () => {
    switch (phase()) {
      case "opening": return t("native-dictation_web_opening", "Opening the microphone…");
      case "listening": return t("native-dictation_stop", "Stop and add the text");
      case "transcribing": return t("native-dictation_web_cancel", "Transcribing. Select to cancel.");
      default: return t("native-dictation_start", "Dictate");
    }
  };
  const press = () => {
    if (phase() === "listening") return finishDictation();
    if (phase() !== "idle") return cancelDictation();
    if (!ready()) return setSetup(!setup());
    setSetup(false);
    void startDictation(props.draftKey);
  };
  return (
    <Show when={!hostedBrowser()}>
      <Popover open={setup()} onOpenChange={setSetup} placement="top-end" gutter={8}>
        <Popover.Anchor class="dct-anchor">
          <Show when={phase() === "listening"}><span class="dct-clock" role="timer">{clock(Math.max(0, now() - startedAt()))}</span></Show>
          <button type="button" class="cmp-key dct-mic" data-phase={phase()} aria-label={label()} title={label()} aria-pressed={phase() === "listening" ? "true" : "false"} onClick={press}>
            <Switch fallback={<Icon name="microphone" size={14} />}>
              <Match when={phase() === "listening"}><span class="cmp-stop-square" /></Match>
              <Match when={phase() !== "idle"}><GlyphSpinner /></Match>
            </Switch>
          </button>
          <Show when={notice()}>{text => <div class="cmp-popover dct-notice" role="status">{text()}</div>}</Show>
        </Popover.Anchor>
        <Popover.Portal>
          <Popover.Content class="cmp-popover dct-setup"><Setup close={() => setSetup(false)} /></Popover.Content>
        </Popover.Portal>
      </Popover>
    </Show>
  );
}

function Setup(props: { close: () => void }) {
  const computer = () => ({ computer: computerName() });
  const model = () => pending();
  /** The model that still has to arrive. Codex can be missing beside one that is there. */
  const missing = () => (model()?.readiness.state === "ready" ? undefined : model());
  const words = (): { title: string; text: string } => {
    const current = model();
    if (loading(current)) return { title: t("native-dictation_downloading", "Downloading the speech model"), text: progressText(current!) };
    if (problem(current)) return { title: t("native-dictation_failed_title", "The download didn't finish"), text: problem(current)! };
    if (ready()) return { title: t("native-dictation_ready_title", "Ready to dictate"), text: t("native-dictation_web_ready", "Select the microphone and talk.") };
    if (current && !missing()) return { title: t("native-dictation_none_title", "Use Codex to dictate"), text: t("native-dictation_codex_missing", "Sign in to Codex under Agents to use it.") };
    if (outdated()) return { title: t("native-dictation_outdated_title", "Zuse needs an update"), text: t("native-dictation_web_outdated", "Update Zuse on { $computer } to dictate here.", computer()) };
    if (offered() && !current) return { title: t("native-dictation_none_title", "Use Codex to dictate"), text: t("native-dictation_web_none", "{ $computer } can't run the speech model. You can dictate with Codex once it is signed in there.", computer()) };
    return { title: t("native-dictation_web_setup_title", "Dictate with { $computer }", computer()), text: t("native-dictation_web_setup", "Works offline after one download. Audio goes only to { $computer }.", computer()) };
  };
  return (
    <>
      <Wave fraction={ready() ? 1 : loading(model()) ? fraction(model()!) ?? 0 : 0} />
      <div class="dct-words">
        <Popover.Title class="dct-title">{words().title}</Popover.Title>
        <Popover.Description class="dct-text" data-problem={problem(model()) ? "" : undefined} role="status">{words().text}</Popover.Description>
      </div>
      <Show when={!ready()}>
        <div class="dct-actions">
          <Show when={!loading(model())}>
            <button type="button" class="btn" data-variant={missing() ? "ghost" : "outline"} onClick={() => { props.close(); navigate({ kind: "settings", section: "voice" }); }}>{t("native-dictation_other", "Other options")}</button>
          </Show>
          <Show when={missing()}>
            {current => (
              <ModelAction model={current()}>
                {(action, run) => <button type="button" class="btn" data-variant={action().commit ? "primary" : "outline"} onClick={run}>{action().label}</button>}
              </ModelAction>
            )}
          </Show>
        </div>
      </Show>
    </>
  );
}
