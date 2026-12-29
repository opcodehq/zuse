// One dictation at a time: record in this browser, transcribe on the connected computer, add the words to the draft.
// The recording lives in memory until its words are there. It is never stored.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { errorText } from "@/core/util";
import { t } from "@/features/settings/i18n";
import { draftFor, setDraft } from "@/features/composer/drafts";
import { createSignal, flush } from "solid-js";
import { insert, pieces, RATE, silent, wav } from "./audio";
import { chosen, type Source } from "./sources";

export type Phase = "idle" | "opening" | "listening" | "transcribing";
const LIMIT_MS = 150_000;
/** A slow computer may need most of this for one piece. */
const ANSWER_MS = 300_000;

const [phase, setPhase] = createSignal<Phase>("idle");
const [notice, setNotice] = createSignal<string | null>(null);
const [startedAt, setStartedAt] = createSignal(0);
export { notice, phase, startedAt };

interface Session { draft: string; source: Source; recorder?: MediaRecorder; stream?: MediaStream; limit?: ReturnType<typeof setTimeout> }
let current: Session | null = null;
let noticeTimer: ReturnType<typeof setTimeout> | undefined;

export function say(text: string | null) {
  clearTimeout(noticeTimer);
  setNotice(text);
  if (text) noticeTimer = setTimeout(() => setNotice(null), 5_000);
}

function release(session: Session) {
  clearTimeout(session.limit);
  for (const track of session.stream?.getTracks() ?? []) track.stop();
}

/** Ends `session` unless another took its place. */
function end(session: Session, message: string | null = null) {
  release(session);
  if (current !== session) return;
  current = null;
  setPhase("idle");
  say(message);
}

export function cancelDictation() {
  if (current) end(current);
}

/** Its message box went out of sight: the microphone closes, and what was said still goes into the draft. */
export function leaveDictation() {
  if (phase() === "opening") cancelDictation();
  else finishDictation();
}

function microphoneProblem(error: unknown): string {
  const name = error instanceof DOMException ? error.name : "";
  if (name === "NotAllowedError") return t("native-dictation_web_denied", "Allow the microphone for this site in your browser, then try again.");
  if (name === "NotFoundError") return t("native-dictation_web_no_microphone", "No microphone found.");
  return t("native-dictation_web_microphone_failed", "The microphone didn't open. Try again.");
}

export async function startDictation(draft: string) {
  const source = chosen();
  if (current || !source) return;
  // Browsers only share a microphone with secure pages.
  if (!navigator.mediaDevices || typeof MediaRecorder === "undefined") {
    say(t("native-dictation_web_insecure", "Your browser only shares the microphone over HTTPS or on the computer itself."));
    return;
  }
  const session: Session = { draft, source };
  current = session;
  say(null);
  setPhase("opening");
  // The model loads while the person speaks.
  if (source !== "codex") void rpc.call(M.WARM_DICTATION, { source }).catch(() => {});
  try {
    session.stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
  } catch (error) {
    return end(session, microphoneProblem(error));
  }
  if (current !== session) return release(session);
  const chunks: Blob[] = [];
  const recorder = new MediaRecorder(session.stream);
  session.recorder = recorder;
  recorder.ondataavailable = event => { if (event.data.size) chunks.push(event.data); };
  recorder.onerror = () => end(session, microphoneProblem(null));
  recorder.onstop = () => { release(session); if (current === session) void transcribe(session, new Blob(chunks, { type: recorder.mimeType })); };
  recorder.start();
  session.limit = setTimeout(finishDictation, LIMIT_MS);
  setStartedAt(Date.now());
  setPhase("listening");
}

export function finishDictation() {
  const recorder = current?.recorder;
  if (recorder?.state !== "recording") return;
  setPhase("transcribing");
  recorder.stop();
}

async function transcribe(session: Session, recording: Blob) {
  try {
    // Decoding in a 16 kHz context also resamples.
    const context = new OfflineAudioContext(1, 1, RATE);
    const samples = (await context.decodeAudioData(await recording.arrayBuffer())).getChannelData(0);
    let heard = false;
    for (const piece of silent(samples) ? [] : pieces(samples)) {
      // Canceled, also while decoding: nothing more is sent.
      if (current !== session) return;
      const audio = base64(wav(piece));
      // Codex has a method of its own, so no engine can take one for the other.
      const { text } = session.source === "codex"
        ? await rpc.call<{ text: string }>("TranscribeDictation", { audio }, { timeoutMs: ANSWER_MS })
        : await rpc.call<{ text: string }>(M.DICTATE, { source: session.source, audio }, { timeoutMs: ANSWER_MS });
      if (current !== session) return;
      if (!text.trim()) continue;
      heard = true;
      place(session.draft, text.trim());
    }
    end(session, heard ? null : t("native-dictation_web_no_speech", "No speech heard."));
  } catch (error) {
    end(session, errorText(error, t("native-dictation_web_failed", "Dictation didn't work. Your message is unchanged.")));
  }
}

/** Adds words where the caret is, or at the end when that message box is no longer open. */
function place(key: string, words: string) {
  const box = document.querySelector<HTMLTextAreaElement>(".cmp-input");
  const text = draftFor(key).text;
  const shown = box?.value === text;
  const next = insert(text, shown ? box.selectionEnd : text.length, words);
  setDraft(key, { text: next.text });
  if (!shown) return;
  flush();
  box.focus();
  box.setSelectionRange(next.caret, next.caret);
}

function base64(bytes: Uint8Array) {
  let binary = "";
  for (let at = 0; at < bytes.length; at += 0x8000) binary += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
  return btoa(binary);
}
