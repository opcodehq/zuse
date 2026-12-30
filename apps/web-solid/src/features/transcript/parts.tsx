import { MachineProposalRow } from "@/features/plugins-cloud/cloud/MachineSetupPanel";
import { specProposals } from "@/features/plugins-cloud/cloud/proposal-model";
import { parseConnectCard } from "./connect-card";
import { PhoneWidgetCard } from "./PhoneWidgetCard";
import { parsePhoneWidget } from "./phone-widget";
import { PluginConnectCard } from "./PluginConnectCard";
// Small transcript rows: notices, attachments, generated images, UI blocks, the working trailer.
import type { MessagePart } from "@/core/protocol";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { classifyError, type ErrorKind, providerErrorMessage } from "@/features/composer/failureClass";
import { pendingInput } from "./Input";
import { LiveMascot } from "@/features/interns/LiveMascot";
import { coordinatorOf, selectedIntern } from "@/features/interns/state";
import { activityLabel, internActivity } from "./turn-activity";
import { chatProvider } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { Dialog } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import { copyText } from "./clipboard";
import { FileIcon } from "@/features/workspace/parts";
import { agentBrand, agentLabel, answersWithFiles, fileBadgeName, formatElapsed, harnessIcon, harnessName, isImagePath, type AgentIdentity, type MessageAttachment } from "./model";
import { blobState, fetchBlob, imageState, loadImage } from "./resources";

type Part<K extends MessagePart["kind"]> = Extract<MessagePart, { kind: K }>;

const ERROR_ICON: Record<ErrorKind, string> = { usage: "dashboard-speed", signIn: "logout-2", reconnecting: "refresh", generic: "alert-circle" };

/** Desktop `error_chip`: a quiet line, since recovery lives in the composer's tray. The message wraps: failures carry exit codes and stderr. */
export function ErrorChip(props: { part: Part<"error"> }) {
  const [copied, setCopied] = createSignal(false);
  let reset: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(reset));
  const message = () => providerErrorMessage(props.part.message);
  const kind = () => classifyError(message());
  const copy = async () => {
    if (!(await copyText(message()))) return;
    setCopied(true);
    clearTimeout(reset);
    reset = setTimeout(() => setCopied(false), 1500);
  };
  return (
    <div class="t-error" role="alert" data-kind={kind()}>
      <span class="t-error-icon"><Icon name={ERROR_ICON[kind()]} size={14} /></span>
      <div class="t-error-message">{message()}</div>
      <button type="button" class="t-error-copy" aria-label={copied() ? "Copied" : "Copy message"} title="Copy message" onClick={copy}>
        <Icon name={copied() ? "check" : "copy"} size={12} />
      </button>
    </div>
  );
}

/** A marker for a question the agent asked; the controls live in the docked panel. Once answered, it opens to the question and the answer. Files given with it show either way. */
export function InputChip(props: { part: Part<"input">; answerTool?: Part<"tool">; device: string | null }) {
  const given = () => answersWithFiles(props.part);
  const files = () => given().flatMap(answer => answer.files);
  const [open, setOpen] = createSignal(false);
  const questions = () => props.part.questions as { id?: string; header?: string; question?: string; options?: string[] }[];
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
              <div class="t-qa-pair">
                <Show when={q.question}>
                  <div class="t-qa-question">{q.header ? <strong>{q.header}: </strong> : null}{q.question}</div>
                </Show>
                <Show when={given().find(answer => answer.questionId === q.id)}>
                  {(own) => <>
                    <Show when={own().text}><div class="t-qa-answer">{own().text}</div></Show>
                    <Show when={own().files.length}><AnswerFiles items={own().files} device={props.device} /></Show>
                  </>}
                </Show>
              </div>
            )}
          </For>
          <Show when={!given().length && answer()} fallback={<Show when={!given().length && ref() && blobState(ref()!)?.status === "loading"}><div class="t-qa-question">Loading answer…</div></Show>}>
            <div class="t-qa-answer">{answer()}</div>
          </Show>
        </div>
      </Show>
      <Show when={!open() && files().length}><AnswerFiles items={files()} device={props.device} /></Show>
    </div>
  );
}

const AnswerFiles = (props: { items: MessageAttachment[]; device: string | null }) => <div class="t-answer-files"><Attachments items={props.items} device={props.device} /></div>;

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

/** A centered divider naming the old and new model, as desktop's `agent_switch_notice`. */
export function AgentSwitch(props: { from: AgentIdentity; to: AgentIdentity }) {
  return (
    <div class="t-agent-switch" role="separator" aria-label={`Model switched from ${agentLabel(props.from)} to ${agentLabel(props.to)}`}>
      <div class="t-agent-switch-rule">
        <span class="t-agent-switch-line" />
        <span class="t-agent-switch-agent">
          <Icon name={harnessIcon(agentBrand(props.from))} size={14} />
          {agentLabel(props.from)}
        </span>
        <span class="t-agent-switch-arrow">→</span>
        <span class="t-agent-switch-agent">
          <Icon name={harnessIcon(agentBrand(props.to))} size={14} />
          {agentLabel(props.to)}
        </span>
        <span class="t-agent-switch-line" />
      </div>
      <div class="t-agent-switch-caption">Model switched · context handed off</div>
    </div>
  );
}

/** Thumbnails and file pills above a user bubble, right-aligned. */
export function Attachments(props: { items: MessageAttachment[]; device: string | null }) {
  return (
    <div class="t-attachments">
      <For each={props.items}>
        {(item) => (
          <Show when={isImagePath(item.path)} fallback={<FilePill name={item.name} path={item.path} />}>
            <ImageThumb path={item.path} name={item.name} device={props.device} />
          </Show>
        )}
      </For>
    </div>
  );
}

export function FilePill(props: { name: string; path: string }) {
  return (
    <span class="t-file-pill" title={props.path}>
      <FileIcon name={props.name} />
      <span class="truncate">{props.name}</span>
    </span>
  );
}

function ImageThumb(props: { path: string; name: string; device: string | null }) {
  const [open, setOpen] = createSignal(false);
  let button!: HTMLButtonElement;
  createEffect(() => [props.device, props.path], () => { void (void loadImage(props.device, props.path)); });
  const image = () => imageState(props.device, props.path);
  return (
    <>
      <button ref={button} type="button" class="t-thumb" aria-label={`Open ${props.name}`} title={props.name} onClick={() => setOpen(true)}>
        <Show when={image()?.status === "ready" && image()} fallback={<Icon name={image()?.status === "failed" ? "file-image" : "gallery"} size={16} />}>
          {(ready) => <img src={(ready() as { url: string }).url} alt="" />}
        </Show>
      </button>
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

/** Zuse's own cards work on the web; other blocks retain their readable source fallback. */
export function UiBlockNotice(props: { part: Part<"uiBlock"> }) {
  return (
    <Switch fallback={<UiBlockSource part={props.part} />}>
      <Match when={parseConnectCard(props.part.spec)}>{card => <PluginConnectCard card={card()} />}</Match>
      <Match when={parsePhoneWidget(props.part.spec)}>{widget => <PhoneWidgetCard widget={widget()} />}</Match>
      <Match when={specProposals(props.part.spec)[0]}>{id => <MachineProposalRow proposal={id()} />}</Match>
    </Switch>
  );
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
  if (view.route.kind !== "interns" || status === "awaitingInput" || status === "error") return false;
  const transcript = state.transcript;
  const entry = transcript?.messages.at(-1);
  return transcript?.chatId === chatId && transcript.ready && state.connection.kind === "connected"
    && entry?.role === "assistant" && entry.status === "streaming" && !pendingInput();
}

/** `sending`: a message is on its way to the agent, which counts as work whatever its computer is doing. */
export function WorkingTrailer(props: { chatId: string; sending?: boolean }) {
  const intern = () => view.route.kind === "interns";
  const session = () => state.sessions[props.chatId];
  const current = createMemo(() => intern() ? internActivity(state.transcript?.messages.at(-1)) : "thinking");
  const working = () => props.sending === true || turnWorking(props.chatId);
  // A new Intern speaks first: it reads as thinking from the moment it exists until it does.
  const starting = () => !working() && !!coordinatorOf(props.chatId) && state.transcript?.chatId === props.chatId && state.transcript.ready && !state.transcript.messages.length;
  const waiting = () => (working() ? 0 : Number(session()?.runningSubagents ?? 0));
  const phase = () => working() || starting() ? current() : "wait";
  const activity = () => activityLabel(phase(), waiting());
  const started = () => {
    const at = session()?.startedAt;
    return typeof at === "string" ? Date.parse(at) : NaN;
  };
  return (
    <Show when={(working() || starting() || waiting() > 0) && !(intern() && pendingInput())}>
      <div class="t-working">
        <Show when={intern() && selectedIntern()} fallback={<>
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
