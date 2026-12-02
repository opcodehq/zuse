import { useReport, WorkerUsage } from "@/features/settings/usage/ScopedUsage";
import { finishedThreads, workerRank, workerStatus } from "./threads-model";
import { ZapperModelPicker } from "./Controls";
import { ACCOUNT_OPTION } from "@/features/composer/catalog";
import { CONNECTION } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { createMemo, createSignal, For, Show, untrack } from "solid-js";
import { state } from "@/core/store";
import { openChat } from "@/core/view";
import { isZapperChat } from "@/core/zappers";
import type { Zapper, ZapperModel } from "@/core/zapper-types";
import { Button, Dialog, Menu } from "@/ui/primitives";
import {
  act,
  command,
  commandState,
  threadTitle,
  workerVisible,
} from "./state";

export function Threads(props: { zapper: Zapper }) {
  const usage = useReport(() => ({ zapperId: props.zapper.id, targetDeviceId: props.zapper.config.homeDeviceId }), () => props.zapper.activityRevision);
  const [finishedOpen,setFinishedOpen]=createSignal(false);
  const [mode, setMode] = createSignal<"delegate" | "adopt" | null>(null);
  const [message, setMessage] = createSignal<string | null>(null);
  const [text, setText] = createSignal("");
  const sendMessage = async () => {
    try {
      await command(props.zapper.id, {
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
        each={props.zapper.workers.filter((w) => workerVisible(w.chatId)).sort((a,b)=>workerRank(a)-workerRank(b)||(a.queuePosition ?? 0)-(b.queuePosition ?? 0)||a.chatId.localeCompare(b.chatId))}
        fallback={
          <p class="zp-muted">
            Delegate a task or adopt an existing project conversation.
          </p>
        }
      >
        {(worker) => (
          <div class="zp-card zp-thread">
            <div class="zp-section-heading">
              <button class="zp-link" onClick={() => openChat(worker.chatId)}>
                {threadTitle(worker.chatId, worker.objective)}
              </button>
              <WorkerUsage summary={usage.result()?.byChat.find(row => row.key === worker.chatId)} />
              <Menu
                trigger={(attrs) => (
                  <Button
                    {...attrs}
                    size="sm"
                    aria-label={`Thread actions for ${threadTitle(worker.chatId, worker.objective)}`}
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
                      act(props.zapper.id, {
                        type: "stopWorker",
                        chatId: worker.chatId,
                      }),
                  },
                  {
                    label: "Archive thread",
                    onSelect: () =>
                      act(props.zapper.id, {
                        type: "archiveWorker",
                        chatId: worker.chatId,
                      }),
                  },
                  {
                    label: "Release to project",
                    onSelect: () =>
                      act(props.zapper.id, {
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
      <Show when={finishedThreads(props.zapper).length}><button type="button" class="zp-finished-toggle" aria-expanded={finishedOpen()?"true":"false"} onClick={()=>setFinishedOpen(value=>!value)}>Finished · {finishedThreads(props.zapper).length}<Icon name={finishedOpen()?"alt-arrow-down":"alt-arrow-right"} size={12} /></button><Show when={finishedOpen()}><For each={finishedThreads(props.zapper)}>{id=><button type="button" class="zp-history-row" onClick={()=>openChat(id)}>{threadTitle(id)}<WorkerUsage summary={usage.result()?.byChat.find(row => row.key === id)} /><span class="zp-muted">{props.zapper.issues.find(issue=>issue.threads.includes(id))?.number ? `ZAP-${props.zapper.issues.find(issue=>issue.threads.includes(id))!.number}` : "Finished"}</span></button>}</For></Show></Show>
      <h3>Coordinator conversations</h3>
      <For
        each={[
          props.zapper.coordinatorChatId,
          ...props.zapper.previousCoordinatorChats,
        ]}
      >
        {(id) => (
          <button class="zp-history-row" onClick={() => openChat(id)}>
            {threadTitle(
              id,
              id === props.zapper.coordinatorChatId
                ? "Current coordinator"
                : "Previous coordinator",
            )}
            <span class="zp-muted">
              {id === props.zapper.coordinatorChatId ? "Current" : "Previous"}
            </span>
          </button>
        )}
      </For>
      <Show when={mode()}>
        {(value) => (
          <WorkerDialog
            zapper={props.zapper}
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
function elsewhere(model: ZapperModel): ZapperModel {
  const { [ACCOUNT_OPTION]: account, ...options } = model.modelOptions ?? {};
  if (account === undefined) return model;
  return { ...model, modelOptions: model.harness === "claude-code" ? { ...options, [CONNECTION]: "computer" } : options };
}
export function WorkerDialog(props: {
  zapper: Zapper;
  mode: "delegate" | "adopt";
  close: () => void;
  issueId?: string;
}) {
  const [repo, setRepo] = createSignal(0);
  const [objective, setObjective] = createSignal(() =>
    untrack(() =>
      props.issueId
        ? (props.zapper.issues.find((i) => i.id === props.issueId)?.details
            .title ?? "")
        : "",
    ),
  );
  const [chat, setChat] = createSignal("");
  const [base, setBase] = createSignal("HEAD");
  const [model, setModel] = createSignal(() =>
    untrack(() => props.zapper.config.coordinatorModel),
  );
  const repository = () => props.zapper.config.repositories[repo()];
  const candidates = createMemo(() =>
    Object.values(state.chats).filter(
      (c) =>
        !c.archived &&
        !c.parentChatId &&
        !isZapperChat(c.id) &&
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
        props.zapper.id,
        props.mode === "adopt"
          ? { type: "adoptWorker", worker }
          : {
              type: "delegate",
              worker,
              issueId: props.issueId,
              model: r.deviceId === props.zapper.config.homeDeviceId ? model() : elsewhere(model()),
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
          <select
            required
            value={repo()}
            onChange={(e) => {
              setRepo(Number(e.currentTarget.value));
              setChat("");
            }}
          >
            <For each={props.zapper.config.repositories}>
              {(r, i) => (
                <option value={i()}>
                  {state.spaces[r.spaceId]?.name ||
                    state.spaces[r.spaceId]?.path ||
                    r.spaceId}{" "}
                  · {state.devices[r.deviceId]?.name || "This computer"}
                </option>
              )}
            </For>
          </select>
        </label>
        <Show when={!props.zapper.config.repositories.length}>
          <p>Add a repository in Zapper settings before delegating work.</p>
        </Show>
        <Show when={props.mode === "adopt"}>
          <label>
            Existing thread
            <select
              required
              value={chat()}
              onChange={(e) => setChat(e.currentTarget.value)}
            >
              <option value="">Choose a thread</option>
              <For each={candidates()}>
                {(c) => (
                  <option value={c.id}>{c.title || "Untitled thread"}</option>
                )}
              </For>
            </select>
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
          <label>Agent and model<ZapperModelPicker label="Worker model" deviceId={repository()?.deviceId ?? props.zapper.config.workerDeviceId} value={model()} onChange={setModel} /></label>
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
