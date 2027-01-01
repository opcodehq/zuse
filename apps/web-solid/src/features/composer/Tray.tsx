// The attached tray: notices, staged attachments, sign-in and error rows, and the message queue.
import type { MessagePart } from "@/core/protocol";
import { queueHold, rewindMark, threadGoal } from "@/core/chat";
import { state } from "@/core/store";
import { navigate, view } from "@/core/view";
import { ProjectCreationNotice } from "@/features/projects/CreationNotice";
import { writeClipboard } from "@/ui/clipboard";
import { Icon } from "@/ui/Icon";
import { ImageViewer } from "@/ui/ImageViewer";
import { Spinner, toast } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import { deviceOnline, draftSpace, resolve, selectedChat } from "./catalog";
import { attachmentsFor, clearFailure, composer, draftFor, fail, focusComposer, removeDraftAnnotation, removeAttachment, setComposer } from "./drafts";
import { cancelLogin, login, providerName, reopenLoginPage, signsIn, startLogin, submitLoginCode } from "./login";
import { beginQueueEdit, cancelQueueEdit, commitQueueEdit, queueEdit, queuedRows, queueTitle, type QueuedMessage } from "./queueEdit";
import { classifyError, providerErrorMessage, type ErrorKind } from "./failureClass";
import { goalElapsedSeconds, goalPill, queueHeader } from "./cloudSend";
import { act, conversation, reference, resumeQueue, unrunRecords } from "./messages";
import { codeWords, heldLabel, needsPerson, notice, queuedRecords } from "./messages/contract";
import { openCloud } from "./cloudCatalog";
import { TrayPill } from "./TrayPill";
import { useUsageResume } from "./usageResume";
import { formatElapsed } from "@/features/transcript/model";
import { canGoBack, undoGoingBack, undoing } from "@/features/transcript/goBack";
import { draftKey, hasContent, interrupt, lastPrompt, queueAction, retry, runLive, sendText } from "./send";


/** One tray row: icon, medium title, muted subtitle, trailing actions, and optional details below. */
/** What a person quotes to have a message found: its code and its reference. Wherever one is shown, it can be copied. */
export function CopyReference(props: { from: string | undefined }) {
  const quote = () => props.from?.match(/\([^)]+\) Reference: [0-9A-Z]{8}/)?.[0];
  return <Show when={quote()}>{found => <button type="button" class="cmp-text-action" title="Copy this message's reference" onClick={() => void navigator.clipboard?.writeText(found())}>Copy reference</button>}</Show>;
}

function CopyDismiss(props: { copy: string; onDismiss: () => void }) {
  return (
    <>
      <button
        type="button"
        class="cmp-icon-action"
        aria-label="Copy details"
        title="Copy details"
        onClick={() => void writeClipboard(props.copy).then((ok) => (ok ? toast("Copied") : toast("Couldn't copy", "danger")))}
      >
        <Icon name="copy" size={14} />
      </button>
      <button type="button" class="cmp-icon-action" aria-label="Dismiss" title="Dismiss" onClick={() => props.onDismiss()}>
        <Icon name="close" size={14} />
      </button>
    </>
  );
}

const ERROR_COPY: Record<ErrorKind, string> = {
  usage: "Usage limit reached",
  reconnecting: "Reconnecting",
  signIn: "Sign-in expired",
  generic: "Run failed",
};

/** The newest run's provider error, when the transcript ends on one. */
function latestError(): { id: string; message: string } | null {
  const messages = state.transcript?.messages ?? [];
  const last = messages[messages.length - 1];
  if (!last || last.role !== "assistant") return null;
  const errors = (last.parts as MessagePart[]).flatMap((part) =>
    part.kind === "error" && part.message.trim() ? [{ id: `${last.id}#${part.id}`, message: providerErrorMessage(part.message.trim()) }] : [],
  );
  // A failed turn often ends with a generic summary after the provider's specific error; prefer the specific one.
  return [...errors].reverse().find((e) => classifyError(e.message) !== "generic") ?? errors[errors.length - 1] ?? null;
}
const firstLine = (text: string) => text.split("\n").map((l) => l.trim()).find(Boolean) ?? "";

const CHECK_PROXY = "Check CLIProxyAPI in Settings > Providers.";
function proxyErrorCopy(kind: ErrorKind, message: string): [string, string] | null {
  if (kind === "signIn") return ["CLIProxyAPI refused this chat", CHECK_PROXY];
  const at = message.indexOf(": CLIProxyAPI refused this chat.");
  if (at >= 0) return [message.slice(0, at), CHECK_PROXY];
  if (message.includes("CLIProxyAPI isn't answering")) return ["CLIProxyAPI isn't answering", "Start it, or check it in Settings."];
  if (message.includes("No CLIProxyAPI is set up")) return ["CLIProxyAPI isn't set up", "Add it in Settings."];
  return null;
}

/** The chat's host is offline while the engine link is up. A down link has the window's connection strip instead. */
function deliveryDegraded() {
  // The cloud takes messages for its computers itself.
  if (openCloud) return false;
  if (state.connection.kind !== "connected") return false;
  const chat = selectedChat();
  const device = chat?.deviceId ?? draftSpace()?.deviceId;
  return !!device && !deviceOnline(device);
}

function ConnectionRow() {
  return (
    <Show when={deliveryDegraded()}>
      <TrayPill icon="refresh" title="Reconnecting" subtitle="Messages will send once the connection recovers." />
    </Show>
  );
}

function TranscriptNotice() {
  return (
    <Show when={view.selectedChatId && state.transcript?.notice}>
      {(notice) => <TrayPill icon="refresh" title={notice()} />}
    </Show>
  );
}

/** How long a message goes unanswered before the tray offers to cancel it. */
const SLOW_SEND = 20_000;
/** A cloud message that ended failed or interrupted with nobody having dealt with it, or one the cloud hasn't answered for. */
function DeliveryRow() {
  const chatId = () => view.selectedChatId;
  const [busy, setBusy] = createSignal(false);
  const [now, setNow] = createSignal(Date.now());
  createEffect(() => !!openCloud && conversation(chatId()).sending.length > 0, sending => {
    if (!sending) return;
    const timer = setInterval(() => setNow(Date.now()), 5_000);
    return () => clearInterval(timer);
  });
  const row = () => {
    const id = chatId();
    if (!openCloud || !id || busy()) return null;
    const gone = conversation(id).unavailable;
    if (gone) return { messageId: "", title: "This chat can't be read", subtitle: gone, retry: false, dismiss: null, verb: null };
    // One the transcript does not hold says so itself, where it stands in the chat.
    const said = new Set(unrunRecords(id).map(record => record.messageId));
    const item = notice(conversation(id).records.filter(record => !said.has(record.messageId)));
    // The transcript's own error says more, and a running turn has moved on.
    if (item && !(runLive(id) || (item.failed && latestError()))) return { ...item, subtitle: [item.subtitle, `(${item.code})${reference(item.messageId)}`].filter(Boolean).join(" "), dismiss: "Dismiss", verb: "dismiss" as const };
    // About to run and held for a person: the reason, under the message, where a thinking indicator alone would say nothing.
    const person = needsPerson(conversation(id).records);
    if (person) return { messageId: person.messageId, title: "Waiting for you", subtitle: `${codeWords(person.heldReason ?? "")}${reference(person.messageId)}`, retry: false, dismiss: null, verb: null };
    const slow = conversation(id).sending.find(message => now() - message.createdAt > SLOW_SEND);
    return slow ? { messageId: slow.messageId, title: "Still sending", subtitle: `${codeWords("no-answer")}${reference(slow.messageId)}`, retry: false, dismiss: "Cancel", verb: "cancel" as const } : null;
  };
  const run = (messageId: string, verb: "retry" | "dismiss" | "cancel") => {
    const id = chatId()!;
    clearFailure();
    setBusy(true);
    act(id, messageId, { verb }).then(() => { if (verb === "cancel") focusComposer(); }, (error: Error) => fail(id, error.message)).finally(() => setBusy(false));
  };
  return (
    <Show when={row()}>
      {item => (
        <TrayPill role="alert" tone="warning" icon="alert-circle" title={item().title} subtitle={item().subtitle}>
          <CopyReference from={item().subtitle} />
          <Show when={item().retry}><button type="button" class="cmp-text-action" onClick={() => run(item().messageId, "retry")}>Retry</button></Show>
          <Show when={item().verb}>{verb => <button type="button" class="cmp-text-action" onClick={() => run(item().messageId, verb())}>{item().dismiss}</button>}</Show>
        </TrayPill>
      )}
    </Show>
  );
}

function GoalRow() {
  const goal = () => goalPill(threadGoal(view.selectedChatId));
  const [nowMs, setNowMs] = createSignal(Date.now());
  const [busy, setBusy] = createSignal(false);

  createEffect(
    () => {
      const item = goal();
      return Boolean(item && item.status === "active" && item.startedAt !== null);
    },
    (live) => {
      if (!live) return;
      setNowMs(Date.now());
      const id = setInterval(() => setNowMs(Date.now()), 1000);
      onCleanup(() => clearInterval(id));
    },
  );

  const running = () => runLive(view.selectedChatId);
  const interrupting = () => Boolean(view.selectedChatId && composer.interrupting[view.selectedChatId]);
  const offline = () => !openCloud && state.connection.kind !== "connected";
  const meta = () => {
    const item = goal();
    if (!item) return null;
    const parts: string[] = [];
    const secs = goalElapsedSeconds(item, nowMs());
    if (secs !== null) parts.push(formatElapsed(secs));
    if (item.continuations) parts.push(`#${item.continuations}`);
    return parts.length ? parts.join(" · ") : null;
  };
  const sendControl = async (text: string, steer: boolean) => {
    const chatId = view.selectedChatId;
    if (!chatId || busy()) return;
    setBusy(true);
    try {
      await sendText(chatId, text, steer);
    } catch (error) {
      fail(chatId, error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Show when={goal()}>
      {item => (
        <TrayPill
          icon="flag"
          tone={item().status === "active" ? "default" : "warning"}
          title={item().title}
          subtitle={item().objective}
          details={item().objective}
        >
          <Show when={meta()}>
            {text => <span class="cmp-goal-meta" title={item().continuations ? `Continuation #${item().continuations}` : "Elapsed goal time"}>{text()}</span>}
          </Show>
          <Show
            when={running() && item().status === "active"}
            fallback={
              <Show when={!running()}>
                <button
                  type="button"
                  class="cmp-text-action"
                  disabled={busy() || offline()}
                  onClick={() => void sendControl("Continue working on the goal.", false)}
                >
                  Resume
                </button>
              </Show>
            }
          >
            <button
              type="button"
              class="cmp-text-action"
              disabled={interrupting() || offline()}
              onClick={() => void interrupt(view.selectedChatId)}
            >
              Pause
            </button>
          </Show>
          <button
            type="button"
            class="cmp-text-action cmp-text-action-muted"
            disabled={busy() || offline()}
            title="Ask the agent to end this goal"
            onClick={() => void sendControl("Stop and cancel the current /goal.", running())}
          >
            End
          </button>
        </TrayPill>
      )}
    </Show>
  );
}

/** "Went back 3 messages · Undo", until something new is in the chat. */
function RewindRow() {
  const mark = () => (canGoBack(view.selectedChatId) ? rewindMark(view.selectedChatId) : null);
  return (
    <Show when={mark()}>
      {it => (
        <TrayPill icon="restore" title={it().removed === 1 ? "Went back 1 message" : `Went back ${it().removed} messages`} subtitle={it().files ? "Files were put back too" : undefined}>
          <Show when={!undoing()} fallback={<Spinner label="Undoing" cell={2.5} />}>
            <button type="button" class="cmp-text-action" onClick={() => void undoGoingBack(view.selectedChatId!, it())}>Undo</button>
          </Show>
        </TrayPill>
      )}
    </Show>
  );
}

export function SendFailure() {
  const failure = () => (composer.failure?.key === draftKey() ? composer.failure : null);
  return (
    <Show when={failure()}>
      {(f) => {
        const offline = () => f().message === "Engine not connected";
        return (
          <TrayPill
            role="alert"
            tone={offline() ? "warning" : "danger"}
            icon={offline() ? "wifi-off" : "alert-circle"}
            title={offline() ? "Engine not connected" : "Couldn't send"}
            subtitle={offline() ? undefined : f().message}
            details={offline() ? undefined : f().message}
          >
            <CopyReference from={f().message} />
            <CopyDismiss copy={f().message} onDismiss={clearFailure} />
          </TrayPill>
        );
      }}
    </Show>
  );
}

function ProviderRows() {
  const [code, setCode] = createSignal("");
  const [signedInErrors, setSignedInErrors] = createSignal<Set<string>>(new Set());
  const chatId = () => view.selectedChatId;
  const harness = () => resolve().harness;
  const recovery = useUsageResume(chatId);
  const error = createMemo(() => {
    const id = chatId();
    if (!id || runLive(id)) return null;
    const e = latestError();
    return e && composer.dismissedErrors[id] !== e.id ? e : null;
  });
  const kind = () => (error() ? classifyError(error()!.message) : null);
  const dismiss = (id: string) => {
    const chat = chatId();
    if (chat) setComposer(draft => { draft["dismissedErrors"]![chat] = id; });
  };
  const pending = () => recovery.status()?.pending;
  const resetTime = () => {
    const at = pending()?.resetsAt;
    if (!at) return null;
    const date = new Date(at);
    const day = date.toDateString() === new Date().toDateString() ? {} : { month: "short", day: "numeric" } as const;
    return date.toLocaleString([], { hour: "numeric", minute: "2-digit", ...day });
  };
  const activeLogin = () => (login()?.chatId === chatId() ? login() : null);
  const needsSignIn = () => kind() === "signIn" && !signedInErrors().has(error()!.id);
  const showSignIn = () => signsIn(harness()) && (activeLogin() || needsSignIn());
  const signIn = () => {
    const id = chatId();
    const h = harness();
    if (!id || !h) return;
    setCode("");
    void startLogin(id, h, kind() === "signIn" ? error()?.id : activeLogin()?.errorId, (resolved) => {
      setCode("");
      if (!resolved) return;
      setSignedInErrors((previous) => new Set([...previous, resolved]));
      if (chatId() !== id || latestError()?.id !== resolved || runLive(id) || hasContent()) return;
      const prompt = lastPrompt();
      if (prompt) {
        dismiss(resolved);
        void retry(prompt);
      }
    });
  };
  return (
    <>
      <Show when={showSignIn()}>
        <Switch>
          <Match when={activeLogin() && activeLogin()!.step !== "failed"}>
            <TrayPill
              iconElement={<Spinner label="Signing in" cell={2.5} />}
              title={`Signed out of ${providerName(harness())}`}
              subtitle={activeLogin()!.step === "starting" ? `Starting ${providerName(harness())} sign-in…` : activeLogin()!.step === "submitting" ? "Verifying sign-in…" : activeLogin()!.message || (activeLogin()!.step === "paste" ? "Finish in your browser, then paste the sign-in code below." : "Waiting for browser sign-in…")}
            >
              <Show when={activeLogin()!.url}>
                <button type="button" class="cmp-text-action" onClick={reopenLoginPage}>
                  <Icon name="arrow-up-right" size={14} style={{ color: "var(--text-muted)" }} />
                  Open browser again
                </button>
              </Show>
              <button type="button" class="cmp-text-action" onClick={cancelLogin}>Cancel</button>
            </TrayPill>
            <Show when={activeLogin()?.step === "paste" || activeLogin()?.step === "submitting"}>
              <form class="cmp-login-code" onSubmit={(event) => { event.preventDefault(); void submitLoginCode(code()); }}>
                <input aria-label="Sign-in code" placeholder="Paste the authorization code" autocomplete="off" spellcheck="false"
                  value={code()} onInput={(event) => setCode(event.currentTarget.value)} disabled={activeLogin()?.step === "submitting"} />
                <button type="submit" class="cmp-text-action" disabled={!code().trim() || activeLogin()?.step === "submitting"}>Finish sign-in</button>
              </form>
            </Show>
          </Match>
          <Match when={true}>
            <TrayPill icon="logout-2" title={`Signed out of ${providerName(harness())}`} subtitle={activeLogin()?.message ?? "Sign in to continue this chat."}>
              <button type="button" class="cmp-text-action" onClick={signIn} disabled={state.connection.kind !== "connected"}>
                {activeLogin() ? "Retry" : "Sign in"}
              </button>
            </TrayPill>
          </Match>
        </Switch>
      </Show>
      <Show when={!(needsSignIn() && signsIn(harness())) ? error() : null}>
        {(current) => {
          const e = current;
          const k = () => kind()!;
          const proxy = () => (harness() === "cliproxyapi" ? proxyErrorCopy(k(), e().message) : null);
          const prompt = () => (k() !== "reconnecting" && !hasContent() ? lastPrompt() : null);
          return (
            <TrayPill
              role="alert"
              tone={k() === "usage" ? "warning" : k() === "reconnecting" ? "default" : "danger"}
              icon={k() === "usage" ? "dashboard-speed" : k() === "reconnecting" ? "refresh" : "alert-circle"}
              title={proxy()?.[0] ?? ERROR_COPY[k()]}
              subtitle={recovery.error() ?? proxy()?.[1] ?? (k() === "usage" && pending() ? (resetTime() ? `${pending()!.enabled ? "Resumes" : "Resets"} at ${resetTime()}` : "Resume when your limit resets.") : firstLine(e().message))}
              details={e().message}
            >
              <Show when={k() === "usage" && pending()}>
                <button type="button" class="cmp-text-action" disabled={recovery.busy() || state.connection.kind !== "connected"} onClick={() => void recovery.resume()}>
                  {recovery.busy() ? "Resuming…" : "Resume now"}
                </button>
                <Show when={resetTime()}>
                  <button type="button" class="cmp-text-action" disabled={recovery.busy() || state.connection.kind !== "connected"} onClick={() => void recovery.setEnabled(!pending()?.enabled)}>
                    {pending()?.enabled ? "Cancel" : "Auto-resume"}
                  </button>
                </Show>
              </Show>
              <Show when={!(k() === "usage" && pending()) && prompt()}>
                {(text) => (
                  <button
                    type="button"
                    class="cmp-text-action"
                    onClick={() => {
                      dismiss(e().id);
                      void retry(text());
                    }}
                  >
                    Retry
                  </button>
                )}
              </Show>
              <Show when={k() === "usage" || k() === "signIn" || proxy()}>
                <button type="button" class="cmp-text-action" onClick={() => navigate(harness() === "cliproxyapi" ? { kind: "settings", section: "providers", device: selectedChat()?.deviceId, focus: "cliproxyapi" } : { kind: "settings", section: "providers" })}>Settings</button>
              </Show>
              <CopyDismiss copy={e().message} onDismiss={() => {
                if (k() === "usage" && pending()?.enabled) {
                  void recovery.setEnabled(false).then((cancelled) => { if (cancelled) dismiss(e().id); });
                } else dismiss(e().id);
              }} />
            </TrayPill>
          );
        }}
      </Show>
    </>
  );
}

const sizeText = (bytes: number) => (bytes < 1024 ? `${bytes} B` : bytes < 1024 * 1024 ? `${(bytes / 1024).toFixed(0)} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`);

const [lightbox, setLightbox] = createSignal<{ src: string; name: string } | null>(null);

/** `slot`: another draft slot than the composer's, and what takes the caret after a file is removed there. */
export function AttachmentsRow(props: { slot?: string; onRemoved?: () => void }) {
  const key = () => props.slot ?? draftKey();
  return (
    <>
    {/* The message box is always there with its preview, which shows any slot's picture. */}
    <Show when={!props.slot}><ImageViewer open={!!lightbox()} name={lightbox()?.name ?? ""} src={lightbox()?.src} onClose={() => setLightbox(null)} onReturnFocus={focusComposer} /></Show>
    <Show when={attachmentsFor(key()).length}>
      <div class="cmp-attachments" role="list" aria-label="Attachments">
        <For each={attachmentsFor(key())}>
          {(item) => {
            const state = () => (item.error ? "error" : item.path ? "ready" : "uploading");
            const label = () => `${item.name}, ${sizeText(item.size)}${item.error ? `, ${item.error}` : state() === "uploading" ? ", uploading" : ""}`;
            // A rejected or unreadable image falls back to the file chip, which can show the error.
            const [broken, setBroken] = createSignal(false);
            const preview = () => (item.error || broken() ? undefined : item.preview);
            return (
              <div class={["cmp-thumb", { "cmp-thumb-file": !preview() }]}  data-state={state()} role="listitem" title={item.error ?? item.name} aria-label={label()}>
                <Show when={preview()} fallback={<><Icon name="document" size={14} /><span class="cmp-truncate">{item.name}</span></>}>
                  {(src) => (
                    <button type="button" class="cmp-thumb-open" aria-label={`Preview ${item.name}`} onClick={() => setLightbox({ src: src(), name: item.name })}>
                      <img src={src()} alt="" onError={() => setBroken(true)} />
                    </button>
                  )}
                </Show>
                <Show when={state() === "uploading" && preview()}>
                  <span class="cmp-thumb-overlay"><Spinner label="Uploading" /></span>
                </Show>
                <Show when={state() === "uploading" && !preview()}><Spinner label="Uploading" /></Show>
                <Show when={state() === "error"}><Icon name="alert-circle" size={12} style={{ color: "var(--danger)" }} /></Show>
                <button type="button" class="cmp-thumb-remove" aria-label={`Remove ${item.name}`} onClick={() => {
                  removeAttachment(key(), item.id);
                  (props.onRemoved ?? focusComposer)();
                }}>
                  <Icon name="close" size={10} />
                </button>
              </div>
            );
          }}
        </For>
      </div>
    </Show>
    </>
  );
}

type Primary = "steer" | "sendNext" | "sendNow";
const PRIMARY_LABEL: Record<Primary, string> = { steer: "Steer", sendNext: "Send next", sendNow: "Send now" };
const PRIMARY_TIP: Record<Primary, string> = {
  steer: "Steer (keep current work running)",
  sendNext: "Send at the next turn (this agent cannot steer mid-turn)",
  sendNow: "Send now",
};

/** crates/protocol/src/presentation/queue.rs queue_primary_action. */
function primaryFor(row: QueuedMessage): Primary | null {
  if (row.deliveryGate) return null;
  if (row.attachments?.length) return "sendNow";
  const h = resolve().harnessInfo;
  return h?.supportsSteering && h.steeringMode === "step-boundary" ? "steer" : "sendNext";
}

/** Mod+Enter on an empty composer delivers the first waiting message. */
export function activateFirstQueued() {
  const chatId = view.selectedChatId;
  const row = queuedRows(chatId)[0];
  const action = row && primaryFor(row);
  if (!chatId || !row || !action) return false;
  void queueAction("steer", chatId, row.id);
  return true;
}

function QueuePanel() {
  const chatId = () => view.selectedChatId;
  const rows = () => queuedRows(chatId());
  const [drag, setDrag] = createSignal<{ from: number; over: number } | null>(null);
  const [removing, setRemoving] = createSignal<Record<string, boolean>>({});
  const [resuming, setResuming] = createSignal(false);
  const resume = async () => {
    const chat = chatId();
    if (!chat) return;
    setResuming(true);
    try { await resumeQueue(chat); } catch { fail(chat, "Couldn't resume the queue. Try again."); } finally { setResuming(false); }
  };
  // Keyboard reorders re-render the rows; keep the caret on the moved row's handle.
  let refocus: string | null = null;
  let list: HTMLDivElement | undefined;
  createEffect(rows, () => {
    if (!refocus || !list) return;
    const handle = list.querySelector<HTMLElement>(`[data-queue-id="${CSS.escape(refocus)}"] .cmp-queue-handle`);
    if (handle) {
      handle.focus();
      refocus = null;
    }
  });
  const move = (from: number, to: number, keyboard = false) => {
    const id = rows()[from]?.id;
    const chat = chatId();
    if (!id || !chat || from === to || to < 0 || to >= rows().length) return;
    if (keyboard) refocus = id;
    void queueAction("move", chat, id, to);
  };
  const remove = async (id: string) => {
    const chat = chatId();
    if (!chat) return;
    setRemoving((r) => ({ ...r, [id]: true }));
    await queueAction("remove", chat, id);
    setRemoving((r) => ({ ...r, [id]: false }));
  };
  const edit = (row: QueuedMessage) => void beginQueueEdit(chatId()!, row).then(focusComposer);
  const deviceName = (id: string | undefined) => (id ? (id === state.localDeviceId ? "this computer" : state.devices[id]?.name ?? id) : "another device");
  const actions = (row: QueuedMessage) => (
    <>
      <button type="button" class="cmp-queue-action" data-icon="true" aria-label={removing()[row.id] ? "Removing…" : "Remove"} title="Remove" disabled={removing()[row.id]} onClick={() => void remove(row.id)}>
        <Icon name="trash-bin-minimalistic" size={13} />
      </button>
      <button type="button" class="cmp-queue-action" data-icon="true" aria-label="Edit" title="Edit" disabled={!!queueEdit()} onClick={() => edit(row)}>
        <Icon name="pen" size={13} />
      </button>
    </>
  );
  /** The first message says why they all wait, also one that is not listed. */
  const first = () => (openCloud ? queuedRecords(conversation(chatId()).records)[0] : rows()[0]);
  /** Why the queue waits for a person, with the first message's reference. */
  const held = () => (label => (label ? `${label}${reference(first()?.messageId)}` : undefined))(heldLabel(first()?.heldReason));
  return (
    <Show when={rows().length}>
      <div class="cmp-queue" role="region" aria-label="Queued messages">
        <div class="cmp-queue-head">
          <span>{held() ?? queueHeader({ degraded: (!openCloud && state.connection.kind !== "connected") || deliveryDegraded(), ...queueHold(chatId()!) })}</span>
          <CopyReference from={held()} />
          <Show when={openCloud && (queueHold(chatId()!).paused || conversation(chatId()).paused || first()?.heldReason === "paused-by-person")}>
            <button type="button" class="cmp-text-action" disabled={resuming()} onClick={() => void resume()}>Resume</button>
          </Show>
        </div>
        <div class="cmp-queue-list" ref={list}>
          <For each={rows()}>
            {(row, index) => {
              const editing = () => queueEdit()?.id === row.id;
              const gate = () => row.deliveryGate;
              const primary = () => primaryFor(row);
              return (
                <div
                  class="cmp-queue-row"
                  data-queue-id={row.id}
                  data-editing={(editing()) ? "true" : "false"}
                  data-removing={(!!removing()[row.id]) ? "true" : "false"}
                  data-dragging={(drag()?.from === index()) ? "true" : "false"}
                  data-drop={(!!drag() && drag()!.over === index() && drag()!.from !== index()) ? "true" : "false"}
                  onDragOver={(event) => {
                    if (!drag()) return;
                    event.preventDefault();
                    setDrag({ from: drag()!.from, over: index() });
                  }}
                  onDrop={(event) => {
                    event.preventDefault();
                    const d = drag();
                    setDrag(null);
                    if (d) move(d.from, index());
                  }}
                >
                  <Show when={!editing()} fallback={<span style={{ width: "14px", "flex-shrink": 0 }} />}>
                    <span
                      class="cmp-queue-handle"
                      draggable={rows().length > 1 ? "true" : "false"}
                      tabindex={rows().length > 1 ? 0 : -1}
                      role="button"
                      aria-label={`Reorder: ${queueTitle(row)}. Use Alt+Up and Alt+Down to move.`}
                      onDragStart={(event) => {
                        event.dataTransfer?.setData("text/plain", row.id);
                        setDrag({ from: index(), over: index() });
                      }}
                      onDragEnd={() => setDrag(null)}
                      onKeyDown={(event) => {
                        if (event.altKey && (event.key === "ArrowUp" || event.key === "ArrowDown")) {
                          event.preventDefault();
                          move(index(), index() + (event.key === "ArrowUp" ? -1 : 1), true);
                        }
                      }}
                    >
                      <Icon name="queue-drag-handle" size={13} />
                    </span>
                  </Show>
                  <span class="cmp-queue-text" data-muted={(editing()) ? "true" : "false"} title={editing() ? undefined : queueTitle(row)}>
                    {editing() ? (queueEdit()?.finishing ? "Saving…" : "Editing in composer") : queueTitle(row)}
                  </span>
                  <Show when={row.attachments?.length && !editing()}>
                    <span class="cmp-queue-meta" aria-label={`${row.attachments!.length} attachments`}>
                      <Icon name="queue-paperclip" size={12} /> {row.attachments!.length}
                    </span>
                  </Show>
                  <span class="cmp-queue-actions">
                    <Switch>
                      <Match when={editing()}>
                        <button type="button" class="cmp-queue-action" data-icon="true" aria-label="Save to queue" title="Save to queue" disabled={queueEdit()?.finishing || !queueEdit()?.attachments} onClick={() => commitQueueEdit()}>
                          <Icon name="queue-check" size={13} />
                        </button>
                        <button type="button" class="cmp-queue-action" data-icon="true" aria-label="Cancel" title="Cancel" disabled={queueEdit()?.finishing} onClick={() => cancelQueueEdit()}>
                          <Icon name="queue-close" size={13} />
                        </button>
                      </Match>
                      <Match when={gate()?.kind === "editing"}>
                        <span class="cmp-queue-meta">Editing on {deviceName(gate()!.ownerDeviceId)}</span>
                      </Match>
                      <Match when={gate()?.kind === "reviewRequired"}>
                        <span class="cmp-queue-meta">Needs review</span>
                        {actions(row)}
                      </Match>
                      <Match when={true}>
                        {actions(row)}
                        <button
                          type="button"
                          class="cmp-queue-action"
                          data-primary="true"
                          aria-label={primary() ? PRIMARY_TIP[primary()!] : "Waiting for provider capabilities"}
                          title={primary() ? PRIMARY_TIP[primary()!] : "Waiting for provider capabilities"}
                          disabled={!primary() || (!openCloud && state.connection.kind !== "connected")}
                          onClick={() => {
                            if (primary()) void queueAction("steer", chatId()!, row.id);
                          }}
                        >
                          {primary() ? PRIMARY_LABEL[primary()!] : "Send"}
                        </button>
                      </Match>
                    </Switch>
                  </span>
                </div>
              );
            }}
          </For>
        </div>
      </div>
    </Show>
  );
}

/** Staged chat context shares the tray with attachments and queued messages. */
export function AnnotationRow() {
  const key = () => draftKey();
  return <Show when={draftFor(key()).annotations?.length}>
    <div class="cmp-annotations" aria-label="Annotations to send">
      <For each={draftFor(key()).annotations}>{annotation => <div class="cmp-annotation" title={`${annotation.quote}\n\n${annotation.note}`}>
        <Icon name="pen" size={12} />
        <span>Annotation</span>
        <button type="button" aria-label="Remove annotation" onClick={() => removeDraftAnnotation(key(), annotation.id)}><Icon name="close" size={10} /></button>
      </div>}</For>
    </div>
  </Show>;
}

/** Every tray row for the current composer, in desktop's order. */
export function TrayRows() {
  const spaceId = () => selectedChat()?.spaceId ?? draftSpace()?.id;
  return (
    <>
      <ConnectionRow />
      <TranscriptNotice />
      <ProjectCreationNotice spaceId={spaceId()} />
      <AttachmentsRow />
      <RewindRow />
      <AnnotationRow />
      <SendFailure />
      <DeliveryRow />
      <ProviderRows />
      <GoalRow />
      <QueuePanel />
    </>
  );
}
