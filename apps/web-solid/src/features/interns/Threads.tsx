import { useReport, WorkerUsage } from "@/features/settings/usage/ScopedUsage";
import { finishedThreads, workerRank, workerStatus } from "./threads-model";
import { InternModelPicker, InternSelect } from "./Controls";
import { ACCOUNT_OPTION } from "@/features/composer/catalog";
import { without } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, For, lazy, Show, untrack } from "solid-js";
import { state } from "@/core/store";
import { openChat, view } from "@/core/view";
import { isInternChat } from "@/core/interns";
import type { Intern, InternWorker } from "@/core/intern-types";
import { Button, Dialog, IconButton } from "@/ui/primitives";
import { Chip, Heading } from "./panel-parts";
import {
  act,
  command,
  commandState,
  openThread,
  workerLabel,
  workerMark,
  workerVisible,
} from "./state";
import { ThreadMarkIcon } from "./ThreadMark";
import { THREAD_LOOKS } from "./thread-model";
import type { UsageGroup } from "@/features/settings/usage/state";

function Thread(props: { intern: Intern; id: string; status: string; usage?: UsageGroup; children?: JSX.Element }) {
  const name = () => workerLabel(props.intern, props.id);
  return (
    <div class="zp-thread" data-thread={props.id}>
      <button type="button" class="zp-thread-open" onClick={() => openThread(props.intern, props.id)}>
        <ThreadMarkIcon mark={workerMark(props.intern, props.id)} />
        <span class="zp-thread-lines"><span title={name()}>{name()}</span><small>{props.status}</small></span>
      </button>
      <WorkerUsage summary={props.usage} />
      {props.children}
    </div>
  );
}

/** The Threads tab: what this Intern runs, what it has finished, and its earlier conversations. */
export function Threads(props: { intern: Intern }) {
  const usage = useReport(() => ({ internId: props.intern.id, targetDeviceId: props.intern.config.homeDeviceId }), () => props.intern.activityRevision);
  const cost = (id: string) => usage.result()?.byChat.find(row => row.key === id);
  const [finishedOpen, setFinishedOpen] = createSignal(false);
  const [starting, setStarting] = createSignal(false);
  const [message, setMessage] = createSignal<string | null>(null);
  const [text, setText] = createSignal("");
  const workers = createMemo(() => props.intern.workers.filter(w => workerVisible(w.chatId))
    .sort((a, b) => workerRank(a) - workerRank(b) || (a.queuePosition ?? 0) - (b.queuePosition ?? 0) || a.chatId.localeCompare(b.chatId)));
  const finished = createMemo(() => finishedThreads(props.intern));
  const status = (worker: InternWorker) => (worker.queuePosition !== undefined ? workerStatus(worker) : THREAD_LOOKS[workerMark(props.intern, worker.chatId)].label);
  const issueCode = (id: string) => { const issue = props.intern.issues.find(i => i.threads.includes(id)); return issue ? `ZAP-${issue.number}` : "Finished"; };
  const run = (type: "stopWorker" | "releaseWorker" | "archiveWorker", chatId: string) => act(props.intern.id, { type, chatId });
  const send = async (event: SubmitEvent) => {
    event.preventDefault();
    if (!text().trim()) return;
    try {
      await command(props.intern.id, { type: "messageWorker", chatId: message()!, text: text().trim(), automatic: false });
      setMessage(null);
    } catch {
      /* shared alert */
    }
  };
  return (
    <div class="zp-threads">
      <Heading title={`Threads · ${workers().length}`}><Chip icon="plus" label="New thread" onClick={() => setStarting(true)} /></Heading>
      <Show when={workers().length} fallback={<p class="zp-hint">Threads this Intern starts or adopts appear here.</p>}><div class="zp-box"><For each={workers()}>
        {worker => (
          <Thread intern={props.intern} id={worker.chatId} status={status(worker)} usage={cost(worker.chatId)}>
            <span class="zp-thread-actions">
              <IconButton size="sm" icon="chat-round-line" iconSize={13} label="Send a message" onClick={() => { setText(""); setMessage(worker.chatId); }} />
              <IconButton size="sm" icon="stop" iconSize={13} label="Stop" onClick={() => run("stopWorker", worker.chatId)} />
              <IconButton size="sm" icon="arrow-up-right" iconSize={13} label="Release from Intern" onClick={() => run("releaseWorker", worker.chatId)} />
              <IconButton size="sm" icon="archive-minimalistic" iconSize={13} label="Archive" onClick={() => run("archiveWorker", worker.chatId)} />
            </span>
          </Thread>
        )}
      </For></div></Show>
      <Show when={finished().length}>
        <button type="button" class="zp-disclosure" aria-expanded={finishedOpen() ? "true" : "false"} onClick={() => setFinishedOpen(open => !open)}>Finished · {finished().length}<Icon name={finishedOpen() ? "alt-arrow-down" : "alt-arrow-right"} size={11} /></button>
        <Show when={finishedOpen()}><div class="zp-box"><For each={finished()}>{id => <Thread intern={props.intern} id={id} status={issueCode(id)} usage={cost(id)} />}</For></div></Show>
      </Show>
      {/* The current conversation is already open beside this panel. */}
      <Show when={props.intern.previousCoordinatorChats.length}>
        <Heading title="Conversations" />
        <div class="zp-box"><For each={[props.intern.coordinatorChatId, ...props.intern.previousCoordinatorChats]}>
          {(id, index) => (
            <button type="button" class="zp-line" aria-current={view.selectedChatId === id ? "page" : undefined} onClick={() => openChat(id)}>
              <Icon name="chat-round-line" size={13} /><span class="zp-line-title">{index() ? `Conversation ${index()}` : "Current conversation"}</span>
            </button>
          )}
        </For></div>
      </Show>
      <Show when={starting()}><WorkerDialog intern={props.intern} mode="delegate" close={() => setStarting(false)} /></Show>
      <Dialog open={!!message()} onOpenChange={open => { if (!open) setMessage(null); }} title="Send a message">
        <form class="zp-form" onSubmit={event => void send(event)}>
          <Show when={commandState.error}><p class="zp-error" role="alert">{commandState.error}</p></Show>
          <label>Message<textarea required value={text()} onInput={e => setText(e.currentTarget.value)} /></label>
          <div class="zp-form-actions"><Button type="button" onClick={() => setMessage(null)}>Cancel</Button><Button type="submit" variant="primary" disabled={commandState.busy || !text().trim()}>Send</Button></div>
        </form>
      </Dialog>
    </div>
  );
}

const Agents = lazy(() => import("@/features/workspace/AgentsPanel").then(module => ({ default: module.Agents })));

/** A thread's transcript, read beside the conversation that started it. */
export function ThreadPage(props: { intern: Intern; chatId: string; active: boolean }) {
  const waiting = () => {
    const worker = props.intern.workers.find(w => w.chatId === props.chatId);
    return worker && (worker.queuePosition !== undefined || !state.chats[props.chatId]) ? worker : undefined;
  };
  return (
    <Show when={waiting()} fallback={<Agents chatId={props.chatId} docId={props.chatId} active={props.active} alone />}>
      {worker => (
        <div class="zp-thread-placeholder" role="status">
          <Icon name="clock-circle" size={24} />
          <h2>{worker().queuePosition !== undefined ? workerStatus(worker()) : "Thread is starting…"}</h2>
          <p>{worker().objective}</p>
          <Show when={worker().queuePosition !== undefined}><span>It starts by itself when one of this Intern’s threads finishes.</span></Show>
        </div>
      )}
    </Show>
  );
}

export function WorkerDialog(props: {
  intern: Intern;
  mode: "delegate" | "adopt";
  close: () => void;
  issueId?: string;
}) {
  const [mode, setMode] = createSignal(untrack(() => props.mode));
  const [repo, setRepo] = createSignal(0);
  const [objective, setObjective] = createSignal(() =>
    untrack(() =>
      props.issueId
        ? (props.intern.issues.find((i) => i.id === props.issueId)?.details
            .title ?? "")
        : "",
    ),
  );
  const [chat, setChat] = createSignal("");
  const [base, setBase] = createSignal("HEAD");
  const [model, setModel] = createSignal(() =>
    untrack(() => props.intern.config.coordinatorModel),
  );
  const repository = () => props.intern.config.repositories[repo()];
  const candidates = createMemo(() =>
    Object.values(state.chats).filter(
      (c) =>
        !c.archived &&
        !c.parentChatId &&
        !isInternChat(c.id) &&
        c.spaceId === repository()?.spaceId &&
        c.deviceId === repository()?.deviceId,
    ),
  );
  const save = async (event: SubmitEvent) => {
    event.preventDefault();
    const r = repository();
    if (!r || !objective().trim() || (mode() === "adopt" && !chat())) return;
    const worker = {
      chatId: mode() === "adopt" ? chat() : "",
      deviceId: r.deviceId,
      spaceId: r.spaceId,
      objective: objective().trim(),
      followups: 0,
    };
    try {
      const result = await command(
        props.intern.id,
        mode() === "adopt"
          ? { type: "adoptWorker", worker }
          : {
              type: "delegate",
              worker,
              issueId: props.issueId,
              model: r.deviceId === props.intern.config.homeDeviceId ? model() : { ...model(), modelOptions: without(model().modelOptions ?? {}, ACCOUNT_OPTION) },
              base: base(),
            },
      );
      props.close();
      if (result) {
        await Promise.resolve();
        const added = result.workers.find(
          (w) =>
            w.objective === worker.objective &&
            (mode() !== "adopt" || w.chatId === chat()),
        );
        if (added) openChat(added.chatId);
      }
    } catch {
      /* shared alert */
    }
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) props.close();
      }}
      title={mode() === "adopt" ? "Adopt a thread" : "New thread"}
    >
      <form class="zp-form" onSubmit={save}>
        <label>
          Repository
          <InternSelect label="Repository" value={String(repo())}
            options={props.intern.config.repositories.map((r, index) => ({ value: String(index), label: `${state.spaces[r.spaceId]?.name || state.spaces[r.spaceId]?.path || r.spaceId} · ${state.devices[r.deviceId]?.name || "This computer"}`, icon: "folder" }))}
            onChange={value => { setRepo(Number(value)); setChat(""); }} />
        </label>
        <Show when={!props.intern.config.repositories.length}>
          <p>Add a repository to this Intern first, in its settings.</p>
        </Show>
        <Show when={mode() === "adopt"}>
          <label>
            Existing thread
            <InternSelect label="Existing thread" value={chat()}
              options={[{ value: "", label: "Choose a thread", icon: "chat-round-line" }, ...candidates().map(c => ({ value: c.id, label: c.title || "Untitled thread", icon: "chat-round-line" }))]}
              onChange={setChat} />
          </label>
        </Show>
        <label>
          {mode() === "adopt" ? "Objective" : "What should this thread do?"}
          <textarea
            required
            value={objective()}
            onInput={(e) => setObjective(e.currentTarget.value)}
          />
        </label>
        <Show when={mode() === "delegate"}>
          <label>Agent and model<InternModelPicker label="Worker model" deviceId={repository()?.deviceId ?? props.intern.config.workerDeviceId} value={model()} onChange={setModel} /></label>
          <label>
            Base branch or commit
            <input
              required
              value={base()}
              onInput={(e) => setBase(e.currentTarget.value)}
            />
          </label>
        </Show>
        <Show when={commandState.error}>
          <p class="zp-error" role="alert">
            {commandState.error}
          </p>
        </Show>
        <div class="zp-form-actions">
          <Show when={!props.issueId}>
            <button type="button" class="zp-link zp-form-other" onClick={() => setMode(m => (m === "adopt" ? "delegate" : "adopt"))}>{mode() === "adopt" ? "Start a new one instead" : "Adopt an existing thread"}</button>
          </Show>
          <Button type="button" onClick={props.close}>Cancel</Button>
          <Button
            type="submit"
            variant="primary"
            disabled={commandState.busy || !repository()}
          >
            {mode() === "adopt" ? "Adopt thread" : "Start thread"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
