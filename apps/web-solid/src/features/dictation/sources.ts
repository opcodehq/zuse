// Who can turn speech into text on the connected computer, and who the person chose in this browser.
import { hostedBrowser } from "@/core/auth";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { unsupported } from "@/core/rpc";
import { state } from "@/core/store";
import { errorText } from "@/core/util";
import { setPref, pref } from "@/features/settings/prefs";
import { t } from "@/features/settings/i18n";
import { createSignal } from "solid-js";

/** crates/protocol/src/dictation.rs. A newer engine may name one this client doesn't know. */
export const SOURCES = ["system", "local", "local-multilingual", "codex"] as const;
export type Source = (typeof SOURCES)[number];
export type Readiness =
  | { state: "ready" | "needs-download" | "checking" }
  | { state: "downloading"; received?: number }
  | { state: "failed"; problem: string };
/** How to write a word, and what comes out instead. */
export interface Word { write: string; heard?: string[] }
export type WordChange = { save: Word } | { remove: string };
export interface Offered { source: Source; readiness: Readiness; size?: number }

const [offered, setOffered] = createSignal<Offered[] | null>(null);
/** Null while the engine lists none, also when it is too old to keep them. */
const [words, setWords] = createSignal<Word[] | null>(null);
const [outdated, setOutdated] = createSignal(false);
const [changeError, setChangeError] = createSignal<string | null>(null);
export { changeError, offered, outdated, words };

onConnected(() => {
  setOffered(null);
  setWords(null);
  setOutdated(false);
  if (hostedBrowser()) return;
  return rpc.subscribe<{ options: Offered[]; words?: Word[] }>(
    M.WATCH_DICTATION,
    {},
    ({ options, words }) => {
      setOffered(options.filter(option => SOURCES.includes(option.source)));
      setWords(words ?? null);
    },
    error => { if (error && unsupported(error)) setOutdated(true); },
  );
});

export const computerName = () => state.devices[state.localDeviceId ?? ""]?.name ?? t("native-dictation_your_computer", "your computer");
const onDevice = (source: Source) => source !== "codex";

/** Who listens: this browser's choice, or the computer itself while there is none. */
export function chosen(): Source | undefined {
  const saved = pref("dictation");
  return saved === "auto" ? offered()?.find(option => onDevice(option.source))?.source : saved;
}
export const option = (source = chosen()) => offered()?.find(item => item.source === source);
/** The model a setup is about; Codex needs none. */
export const pending = () => {
  const current = option();
  return current && onDevice(current.source) ? current : offered()?.find(item => onDevice(item.source));
};

/** Whether the microphone can listen now. */
export const ready = () => option()?.readiness.state === "ready";

export function change(source: Source, action: "download" | "cancel" | "remove") {
  setChangeError(null);
  if (action === "download") setPref("dictation", source);
  rpc.call(M.CHANGE_DICTATION_MODEL, { source, action }).catch(error => setChangeError(errorText(error)));
}

/** Adds or forgets a word; returns why when it was refused. */
export const changeWords = (next: WordChange): Promise<string | null> =>
  rpc.call(M.CHANGE_DICTATION_WORDS, next).then(() => null, errorText);

/** A choice's name and where its audio goes. */
export function describe(source: Source): { label: string; note: string } {
  const computer = computerName();
  switch (source) {
    case "codex":
      return { label: "Codex", note: t("native-dictation_web_codex_note", "{ $computer } sends audio to OpenAI with its Codex sign-in.", { computer }) };
    case "system":
      return { label: t("native-dictation_system", "Apple speech recognition"), note: t("native-dictation_web_note", "Audio goes only to { $computer }.", { computer }) };
    case "local":
      return { label: computer, note: t("native-dictation_web_local_note", "Fast, 14 languages. Audio goes only to { $computer }.", { computer }) };
    case "local-multilingual":
      return { label: t("native-dictation_web_multilingual", "{ $computer }, more languages", { computer }), note: t("native-dictation_web_multilingual_note", "Slower, about 100 languages. Audio goes only to { $computer }.", { computer }) };
  }
}

export function problemText(problem: string): string {
  switch (problem) {
    case "connection": return t("native-dictation_problem_connection", "Check your connection and try again.");
    case "disk-full": return t("native-dictation_problem_disk", "There isn't enough space on this disk.");
    case "checksum": return t("native-dictation_problem_checksum", "The file arrived damaged. Download it again.");
    default: return t("native-dictation_problem_other", "The speech model couldn't be saved. Try again.");
  }
}

/** Decimal units, as disk makers count. */
export const size = (bytes: number) => (bytes < 999_500_000 ? `${Math.round(bytes / 1e6)} MB` : `${(bytes / 1e9).toFixed(1)} GB`);
