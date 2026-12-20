import { useReport, WorkerUsage } from "@/features/settings/usage/ScopedUsage";
import { finishedThreads, workerRank, workerStatus } from "./threads-model";
import { InternModelPicker, InternSelect } from "./Controls";
import { ACCOUNT_OPTION } from "@/features/composer/catalog";
import { without } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { createMemo, createSignal, For, Show, untrack } from "solid-js";
import { state } from "@/core/store";
import { openChat } from "@/core/view";
import { isInternChat } from "@/core/interns";
import type { Intern } from "@/core/intern-types";
import { Button, Dialog, Menu } from "@/ui/primitives";
import {
  act,
  command,
  commandState,
  threadTitle,
  workerLabel,
  workerMark,
  workerVisible,
} from "./state";
import { ThreadMarkIcon } from "./ThreadMark";

export function Threads(props: { intern: Intern }) {
  const usage = useReport(() => ({ internId: props.intern.id, targetDeviceId: props.intern.config.homeDeviceId }), () => props.intern.activityRevision);
  const [finishedOpen,setFinishedOpen]=createSignal(false);
  const [mode, setMode] = createSignal<"delegate" | "adopt" | null>(null);
  const [message, setMessage] = createSignal<string | null>(null);
  const [text, setText] = createSignal("");
  const sendMessage = async () => {
    try {
      await command(props.intern.id, {
        type: "messageWorker",
        chatId: message()!,
        text: text().trim(),
        automatic: false,
      });
      setMessage(null);
    } catch {
      /* shared alert */
    }
  };
  return (
    <>
      <div class="zp-section-heading">
        <h3>Worker threads</h3>
        <div>
          <Button size="sm" onClick={() => setMode("adopt")}>
            Adopt thread
          </Button>
          <Button
            size="sm"
            variant="primary"
            onClick={() => setMode("delegate")}
          >
            Delegate
          </Button>
        </div>
      </div>
      <For
        each={props.intern.workers.filter((w) => workerVisible(w.chatId)).sort((a,b)=>workerRank(a)-workerRank(b)||(a.queuePosition ?? 0)-(b.queuePosition ?? 0)||a.chatId.localeCompare(b.chatId))}
        fallback={
          <p class="zp-muted">
            Delegate a task or adopt an existing project conversation.
          </p>
        }
      >
        {(worker) => (
          <div class="zp-card zp-thread">
            <div class="zp-section-heading">
              <button class="zp-link zp-issue-thread" onClick={() => openChat(worker.chatId)}>
                <ThreadMarkIcon mark={workerMark(props.intern, worker.chatId)} />
                {workerLabel(props.intern, worker.chatId)}
              </button>
              <WorkerUsage summary={usage.result()?.byChat.find(row => row.key === worker.chatId)} />
              <Menu
                trigger={(attrs) => (
                  <Button
                    {...attrs}
                    size="sm"
                    aria-label={`Thread actions for ${workerLabel(props.intern, worker.chatId)}`}
                  >
                    <Icon name="more-horizontal" size={14} />
                  </Button>
                )}
                items={[
                  {
                    label: "Message thread",
                    onSelect: () => {
                      setText("");
                      setMessage(worker.chatId);
                    },
                  },
                  {
                    label: "Stop thread",
                    onSelect: () =>
                      act(props.intern.id, {
                        type: "stopWorker",
                        chatId: worker.chatId,
                      }),
                  },
                  {
                    label: "Archive thread",
                    onSelect: () =>
                      act(props.intern.id, {
                        type: "archiveWorker",
                        chatId: worker.chatId,
                      }),
                  },
                  {
                    label: "Release to project",
                    onSelect: () =>
                      act(props.intern.id, {
                        type: "releaseWorker",
                        chatId: worker.chatId,
                      }),
                  },
                ]}
              />
            </div>
            <p>{worker.objective}</p>
            <small class="zp-muted">
              {workerStatus(worker)} ·{" "}
              {state.spaces[worker.spaceId]?.name ||
                state.spaces[worker.spaceId]?.path ||
                "Repository"}{" "}
              · {worker.followups} follow-ups
            </small>
          </div>
        )}
      </For>
      <Show when={finishedThreads(props.intern).length}><button type="button" class="zp-finished-toggle" aria-expanded={finishedOpen()?"true":"false"} onClick={()=>setFinishedOpen(value=>!value)}>Finished · {finishedThreads(props.intern).length}<Icon name={finishedOpen()?"alt-arrow-down":"alt-arrow-right"} size={12} /></button><Show when={finishedOpen()}><For each={finishedThreads(props.intern)}>{id=><button type="button" class="zp-history-row" onClick={()=>openChat(id)}>{workerLabel(props.intern,id)}<WorkerUsage summary={usage.result()?.byChat.find(row => row.key === id)} /><span class="zp-muted">{props.intern.issues.find(issue=>issue.threads.includes(id))?.number ? `ZAP-${props.intern.issues.find(issue=>issue.threads.includes(id))!.number}` : "Finished"}</span></button>}</For></Show></Show>
      <h3>Coordinator conversations</h3>
      <For
        each={[
          props.intern.coordinatorChatId,
          ...props.intern.previousCoordinatorChats,
        ]}
      >
        {(id) => (
          <button class="zp-history-row" onClick={() => openChat(id)}>
            {threadTitle(
              id,
              id === props.intern.coordinatorChatId
                ? "Current coordinator"
                : "Previous coordinator",
            )}
            <span class="zp-muted">
              {id === props.intern.coordinatorChatId ? "Current" : "Previous"}
            </span>
          </button>
        )}
      </For>
      <Show when={mode()}>
        {(value) => (
          <WorkerDialog
            intern={props.intern}
            mode={value()}
            close={() => setMode(null)}
          />
        )}
      </Show>
      <Dialog
        open={!!message()}
        onOpenChange={(open) => {
          if (!open) setMessage(null);
        }}
        title="Message worker"
        footer={
          <Button
            disabled={commandState.busy || !text().trim()}
            onClick={() => void sendMessage()}
          >
            Send
          </Button>
        }
      >
        <Show when={commandState.error}>
          <p class="zp-error" role="alert">
            {commandState.error}
          </p>
        </Show>
        <label class="zp-form">
          Message
          <textarea
            value={text()}
            onInput={(e) => setText(e.currentTarget.value)}
          />
        </label>
      </Dialog>
    </>
  );
}
export function WorkerDialog(props: {
  intern: Intern;
  mode: "delegate" | "adopt";
  close: () => void;
  issueId?: string;
}) {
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
    if (!r || !objective().trim() || (props.mode === "adopt" && !chat())) return;
    const worker = {
      chatId: props.mode === "adopt" ? chat() : "",
      deviceId: r.deviceId,
      spaceId: r.spaceId,
      objective: objective().trim(),
      followups: 0,
    };
    try {
      const result = await command(
        props.intern.id,
        props.mode === "adopt"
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
            (props.mode !== "adopt" || w.chatId === chat()),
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
      title={props.mode === "adopt" ? "Adopt a thread" : "Delegate a task"}
    >
      <form class="zp-form" onSubmit={save}>
        <label>
          Repository
          <InternSelect label="Repository" value={String(repo())}
            options={props.intern.config.repositories.map((r, index) => ({ value: String(index), label: `${state.spaces[r.spaceId]?.name || state.spaces[r.spaceId]?.path || r.spaceId} · ${state.devices[r.deviceId]?.name || "This computer"}`, icon: "folder" }))}
            onChange={value => { setRepo(Number(value)); setChat(""); }} />
        </label>
        <Show when={!props.intern.config.repositories.length}>
          <p>Add a repository in Intern settings before delegating work.</p>
        </Show>
        <Show when={props.mode === "adopt"}>
          <label>
            Existing thread
            <InternSelect label="Existing thread" value={chat()}
              options={[{ value: "", label: "Choose a thread", icon: "chat-round-line" }, ...candidates().map(c => ({ value: c.id, label: c.title || "Untitled thread", icon: "chat-round-line" }))]}
              onChange={setChat} />
          </label>
        </Show>
        <label>
          Objective
          <textarea
            required
            value={objective()}
            onInput={(e) => setObjective(e.currentTarget.value)}
          />
        </label>
        <Show when={props.mode === "delegate"}>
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
          <Button onClick={props.close}>Cancel</Button>
          <Button
            type="submit"
            variant="primary"
            disabled={commandState.busy || !repository()}
          >
            {props.mode === "adopt" ? "Adopt thread" : "Delegate task"}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
