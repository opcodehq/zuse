import { parseConnectCard } from "./connect-card";
import { PluginConnectCard } from "./PluginConnectCard";
// Small transcript rows: notices, attachments, generated images, UI blocks, the working trailer.
import type { MessagePart } from "@/core/protocol";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { pendingInput } from "./Input";
import { LiveMascot } from "@/features/zappers/LiveMascot";
import { selectedZapper } from "@/features/zappers/state";
import { activityLabel, zapperActivity } from "./turn-activity";
import { chatProvider } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { AttachmentFile, AttachmentIcon } from "@/ui/AttachmentFile";
import { AttachmentDownload } from "@/ui/AttachmentDownload";
import { AttachmentDetails } from "@/ui/AttachmentDetails";
import { attachmentSizeFor, loadAttachmentInfo } from "@/ui/attachmentInfo";
import { GlyphSpinner } from "@/ui/loaders";
import { Dialog } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { copyText } from "./clipboard";
import { agentBrand, agentLabel, fileBadgeName, formatElapsed, harnessIcon, harnessName, isImagePath, type AgentIdentity, type MessageAttachment } from "./model";
import { blobState, fetchBlob, imageState, loadImage } from "./resources";

type Part<K extends MessagePart["kind"]> = Extract<MessagePart, { kind: K }>;

/** Desktop `error_chip`: a tinted card whose message wraps, since failures carry exit codes and stderr. */
export function ErrorChip(props: { part: Part<"error"> }) {
  const [copied, setCopied] = createSignal(false);
  let reset: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(reset));
  const copy = async () => {
    if (!(await copyText(props.part.message))) return;
    setCopied(true);
    clearTimeout(reset);
    reset = setTimeout(() => setCopied(false), 1500);
  };
  return (
    <div class="t-error" role="alert">
      <div class="t-error-head">
        <span class="t-error-tile"><Icon name="danger-triangle" size={12} /></span>
        <span class="t-error-label">Error</span>
        <button type="button" class="t-error-copy" aria-label={copied() ? "Copied" : "Copy message"} title="Copy message" onClick={copy}>
          <Icon name={copied() ? "check" : "copy"} size={12} />
        </button>
      </div>
      <div class="t-error-message">{props.part.message}</div>
    </div>
  );
}

/** A marker for a question the agent asked; the controls live in the docked panel. Once answered, it opens to the question and the answer. */
export function InputChip(props: { part: Part<"input">; answerTool?: Part<"tool"> }) {
  const [open, setOpen] = createSignal(false);
  const questions = () => props.part.questions as { header?: string; question?: string; options?: string[] }[];
  const header = () => questions()[0]?.header ?? "";
  const ref = () => props.answerTool?.outputRef;
  // The fold keeps only a summary inline; the full answer sits in a blob fetched on first open.
  const answer = () => {
    const key = ref();
    const blob = key ? blobState(key) : undefined;
    return blob?.status === "ready" ? blob.text.trim() : props.answerTool?.output?.trim();
  };
  const toggle = () => {
    const next = !open();
    setOpen(next);
    const key = ref();
    if (next && key) void fetchBlob(key);
  };
  const expandable = () => !!props.part.resolved && (!!props.answerTool || questions().some((q) => q.question));
  return (
    <div class="t-notice-box">
      <div class="t-notice">
        <span class="t-notice-tile"><Icon name="chat-round-line" size={12} /></span>
        <span class="t-notice-label">Question</span>
        <span class="t-notice-value">{props.part.resolved ? header() : "Awaiting your answer…"}</span>
        <Show when={expandable()}>
          <button type="button" class="t-notice-action" aria-expanded={open() ? "true" : "false"} onClick={toggle}>
            {open() ? "Hide" : "Show answer"}
          </button>
        </Show>
      </div>
      <Show when={open()}>
        <div class="t-qa">
          <For each={questions()}>
            {(q) => (
              <Show when={q.question}>
                <div class="t-qa-question">{q.header ? <strong>{q.header}: </strong> : null}{q.question}</div>
              </Show>
            )}
          </For>
          <Show when={answer()} fallback={<Show when={ref() && blobState(ref()!)?.status === "loading"}><div class="t-qa-question">Loading answer…</div></Show>}>
            <div class="t-qa-answer">{answer()}</div>
          </Show>
        </div>
      </Show>
    </div>
  );
}

export function ForkMarker(props: { part: Part<"fork"> }) {
  return (
    <div class="t-fork" role="separator" aria-label={`Forked from ${props.part.sourceTitle}`}>
      <div class="t-fork-rule">
        <span />
        <span class="t-fork-label">Forked from</span>
        <span />
      </div>
      <div class="t-fork-title">{props.part.sourceTitle}</div>
    </div>
  );
}

/** Each word is its own flex item so the gap separates them, as desktop's children do. */
export function AgentSwitch(props: { from: AgentIdentity; to: AgentIdentity }) {
  return (
    <div class="t-agent-switch">
      <span>Model switched from</span>
      <Icon name={harnessIcon(agentBrand(props.from))} size={14} />
      <span>{agentLabel(props.from)}</span>
      <span>to</span>
      <Icon name={harnessIcon(agentBrand(props.to))} size={14} />
      <span>{agentLabel(props.to)}</span>
      <span>· Context handed off.</span>
    </div>
  );
}

/** Consistent attachment cards above a user bubble, right-aligned. */
export function Attachments(props: { items: MessageAttachment[]; device: string | null }) {
  return (
    <div class="t-attachments">
      <For each={props.items}>
        {(item) => {
          createEffect(() => [props.device, item.path], () => { void loadAttachmentInfo(props.device, item.path); });
          const size = () => attachmentSizeFor(props.device, item.path);
          return (
          <Show when={isImagePath(item.path)} fallback={<AttachmentFile card class="t-file-pill" name={item.name} path={item.path} device={props.device}><span class="attachment-card-icon"><AttachmentIcon name={item.name} /></span><AttachmentDetails name={item.name} size={size()} /></AttachmentFile>}>
            <ImageThumb path={item.path} name={item.name} device={props.device} size={size()} />
          </Show>
        ); }}
      </For>
    </div>
  );
}

function ImageThumb(props: { path: string; name: string; device: string | null; size?: number }) {
  const [open, setOpen] = createSignal(false);
  let button!: HTMLButtonElement;
  createEffect(() => [props.device, props.path], () => { void (void loadImage(props.device, props.path)); });
  const image = () => imageState(props.device, props.path);
  return (
    <>
      <span class="attachment-file t-attachment-card"><button ref={button} type="button" class="t-thumb" aria-label={`Open ${props.name}`} title={props.name} onClick={() => setOpen(true)}>
        <span class="attachment-card-icon">
        <Show when={image()?.status === "ready" && image()} fallback={<Icon name={image()?.status === "failed" ? "file-image" : "gallery"} size={16} />}>
          {(ready) => <img src={(ready() as { url: string }).url} alt="" />}
        </Show>
        </span><AttachmentDetails name={props.name} size={props.size} />
      </button>
      <AttachmentDownload name={props.name} path={props.path} device={props.device} /></span>
      <Lightbox open={open()} onClose={() => setOpen(false)} opener={() => button} name={props.name} path={props.path} device={props.device} />
    </>
  );
}

function Lightbox(props: { open: boolean; onClose: () => void; opener: () => HTMLElement | undefined; name: string; path: string; device: string | null }) {
  const image = () => imageState(props.device, props.path);
  // Opened from a plain button rather than a dialog trigger, so focus goes back to it by hand.
  const close = () => {
    props.onClose();
    queueMicrotask(() => props.opener()?.focus());
  };
  return (
    <Dialog
      open={props.open}
      onOpenChange={(open) => !open && close()}
      title={props.name}
      footer={<button type="button" class="btn" onClick={close}>Close</button>}
    >
      <div class="t-lightbox">
        <Show when={image()?.status === "ready" && image()} fallback={<span class="t-muted">{image()?.status === "failed" ? (image() as { error: string }).error : "Loading image…"}</span>}>
          {(ready) => <img src={(ready() as { url: string }).url} alt={props.name} />}
        </Show>
      </div>
    </Dialog>
  );
}

/** An image the agent produced (`image` part), read from the host that owns it. */
export function GeneratedImage(props: { part: Part<"image">; device: string | null }) {
  const [open, setOpen] = createSignal(false);
  let button: HTMLButtonElement | undefined;
  createEffect(() => [props.device, props.part.path, props.part.mimeType], () => { void (void loadImage(props.device, props.part.path, props.part.mimeType)); });
  const image = () => imageState(props.device, props.part.path);
  return (
    <figure class="t-image">
      <Show
        when={image()?.status === "ready" && image()}
        fallback={
          <div class="t-image-placeholder" role="status">
            <Show when={image()?.status === "failed"} fallback={<span>Loading {props.part.name}…</span>}>
              <Icon name="file-image" size={16} />
              <span>{fileBadgeName(props.part.name)} could not be shown: {(image() as { error: string }).error}</span>
              <button type="button" class="t-link-button" onClick={() => void loadImage(props.device, props.part.path, props.part.mimeType, true)}>Try again</button>
            </Show>
          </div>
        }
      >
        {(ready) => (
          <button ref={button} type="button" class="t-image-button" aria-label={`Open ${props.part.name}`} onClick={() => setOpen(true)}>
            <img src={(ready() as { url: string }).url} alt={props.part.name} loading="lazy" />
          </button>
        )}
      </Show>
      <Lightbox open={open()} onClose={() => setOpen(false)} opener={() => button} name={props.part.name} path={props.part.path} device={props.device} />
    </figure>
  );
}

/** Connection cards work on the web; other blocks retain their readable source fallback. */
export function UiBlockNotice(props: { part: Part<"uiBlock"> }) {
  return <Show when={parseConnectCard(props.part.spec)} fallback={<UiBlockSource part={props.part} />}>{card => <PluginConnectCard card={card()} />}</Show>;
}

function UiBlockSource(props: { part: Part<"uiBlock"> }) {
  const [open, setOpen] = createSignal(false);
  return (
    <div class="t-uiblock">
      <div class="t-notice">
        <span class="t-notice-tile"><Icon name="widget" size={12} /></span>
        <span class="t-notice-label">Interactive block</span>
        <span class="t-notice-value">Not supported in the web app yet. Open this chat in the desktop app to use it.</span>
        <button type="button" class="t-notice-action" aria-expanded={(open()) ? "true" : "false"} onClick={() => setOpen(!open())}>
          {open() ? "Hide source" : "Show source"}
        </button>
      </div>
      <Show when={open()}>
        <pre class="t-uiblock-source" tabindex={0}>{props.part.spec}</pre>
      </Show>
    </div>
  );
}

const now = (() => {
  const [tick, setTick] = createSignal(Date.now());
  let timer: ReturnType<typeof setInterval> | undefined;
  let users = 0;
  return {
    read: tick,
    acquire() {
      if (users++ === 0) timer = setInterval(() => setTick(Date.now()), 1000);
    },
    release() {
      if (--users === 0) clearInterval(timer);
    },
  };
})();

const animePhrases = [
  "Expanding domain…",
  "Summoning shadow army…",
  "Activating Gear 5…",
  "Charging total concentration breathing…",
  "Unlocking bankai…",
  "Gathering chakra…",
  "Going Super Saiyan…",
  "Raising power level past 9000…",
  "Charging a Kamehameha…",
  "Spinning up a Rasengan…",
  "Activating sharingan…",
  "Entering sage mode…",
  "Opening the Eight Gates…",
  "Naruto running to the answer…",
  "Loading training arc…",
  "Engaging Ultra Instinct…",
];

function AnimeWorkingWord() {
  const since = Date.now();
  now.acquire();
  onCleanup(now.release);
  return <span class="t-working-word" aria-hidden="true">{animePhrases[Math.floor(Math.max(0, now.read() - since) / 6000) % animePhrases.length]}</span>;
}

function turnWorking(chatId: string) {
  const status = state.sessions[chatId]?.status;
  if (status === "working") return true;
  if (view.route.kind !== "zappers" || status === "awaitingInput" || status === "error") return false;
  const transcript = state.transcript;
  const entry = transcript?.messages.at(-1);
  return transcript?.chatId === chatId && transcript.ready && state.connection.kind === "connected"
    && entry?.role === "assistant" && entry.status === "streaming" && !pendingInput();
}

export function WorkingTrailer(props: { chatId: string }) {
  const zapper = () => view.route.kind === "zappers";
  const session = () => state.sessions[props.chatId];
  const current = createMemo(() => zapper() ? zapperActivity(state.transcript?.messages.at(-1)) : "thinking");
  const working = () => turnWorking(props.chatId);
  const waiting = () => (working() ? 0 : Number(session()?.runningSubagents ?? 0));
  const phase = () => working() ? current() : "wait";
  const activity = () => activityLabel(phase(), waiting());
  const started = () => {
    const at = session()?.startedAt;
    return typeof at === "string" ? Date.parse(at) : NaN;
  };
  return (
    <Show when={(working() || waiting() > 0) && !(zapper() && pendingInput())}>
      <div class="t-working">
        <Show when={zapper() && selectedZapper()} fallback={<>
          <GlyphSpinner cell={2.5} box={14} tone="glyph" decorative />
          <Show when={working()} fallback={<span class="t-working-word">{activity()}</span>}><AnimeWorkingWord /></Show>
          <Show when={working() && Number.isFinite(started())}><Elapsed since={started()} /></Show>
        </>}>
          {owner => <>
            <LiveMascot owner={owner()} activity={phase()} />
            <span class="zp-live-label" role="status">{activity()}</span>
          </>}
        </Show>
      </div>
    </Show>
  );
}

/** The turn's state for assistive tech: working, waiting, done. Streamed text and the clock are never announced. */
export function TurnStatus(props: { chatId: string }) {
  const [said, setSaid] = createSignal("");
  createEffect(() => {
    const session = state.sessions[props.chatId];
    if (turnWorking(props.chatId)) return "working";
    const waiting = Number(session?.runningSubagents ?? 0);
    return waiting > 0 ? `waiting:${waiting}` : "idle";
  }, (status, previous) => {
    const agent = harnessName(chatProvider(state.chats[props.chatId]?.config));
    if (status === "working") setSaid(`${agent} is working`);
    else if (status.startsWith("waiting:")) {
      const n = Number(status.slice(8));
      setSaid(n === 1 ? "Waiting for 1 agent" : `Waiting for ${n} agents`);
    } else setSaid(previous && previous !== "idle" ? `${agent} finished` : "");
  });
  return <div class="t-sr" role="status">{said()}</div>;
}

function Elapsed(props: { since: number }) {
  now.acquire();
  onCleanup(now.release);
  return <span class="t-working-timer" aria-hidden="true">{formatElapsed((now.read() - props.since) / 1000)}</span>;
}
