import { workerRank, workerStatus } from "./threads-model";
import { createMemo, createSignal, For, Show } from "solid-js";
import { state } from "@/core/store";
import { navigate, openChat, setView, view } from "@/core/view";
import { internForChat } from "@/core/interns";
import { Icon } from "@/ui/Icon";
import { Menu } from "@/ui/primitives";
import { Avatar, avatarOf, moodOf } from "./Avatar";
import { moodLabel } from "./mascot-motion";
import { now } from "@/features/sidebar/util";
import {
  act,
  openIntern,
  statusLabel,
  threadActive,
  workerLabel,
  workerMark,
  workerVisible,
} from "./state";
import { ThreadMarkIcon } from "./ThreadMark";
import { cloudInterns, hostedInterns, openCloudIntern } from "./cloud";
import { cloudMood, computerLabel, needsCount, needsLabel, type CloudIntern } from "./cloud-model";
import { DeleteCloudIntern } from "./CloudIntern";
import "./interns.css";

/** The account's cloud Interns, beside its cloud chats. */
function CloudRows() {
  const [removing, setRemoving] = createSignal<CloudIntern | null>(null);
  return (
    <>
      <For each={cloudInterns.rows.filter(row => row.intern.status !== "archived")}>
        {row => {
          const needs = () => needsCount(row.intern);
          const name = () => row.intern.config.name;
          return (
            <div class="zp-sidebar-row" data-intern-id={row.intern.id} data-selected={view.route.kind === "interns" && view.route.internId === row.intern.id ? "true" : undefined}>
              <button type="button" class="zp-sidebar-open" aria-label={`Open Intern ${name()}`} title={computerLabel(row.status)} onClick={() => openCloudIntern(row.intern.id)}>
                <Avatar avatar={avatarOf(row.intern)} image={row.intern.config.avatarImage} size={17} mood={cloudMood(row)} />
                <span>{name()}</span>
                <Show when={needs()}>{count => <span class="zp-badge" title={needsLabel(count())}>{count()}</span>}</Show>
                <Show when={row.intern.status !== "active"}><span class="zp-status-dot" title={statusLabel(row.intern.status)} /></Show>
              </button>
              <Menu
                trigger={attrs => <button {...attrs} type="button" class="zp-icon zp-sidebar-more" aria-label={`Actions for ${name()}`}><Icon name="menu-dots" size={13} /></button>}
                items={[
                  { label: "Open Intern", onSelect: () => openCloudIntern(row.intern.id) },
                  { label: "Delete Intern", danger: true, onSelect: () => setRemoving(row) },
                ]}
              />
            </div>
          );
        }}
      </For>
      <Show when={cloudInterns.error && !cloudInterns.rows.length}><p class="zp-error">Interns unavailable: {cloudInterns.error}</p></Show>
      <Show when={removing()}>{row => <DeleteCloudIntern row={row()} onClose={() => setRemoving(null)} />}</Show>
    </>
  );
}

export function InternSidebar() {
  const interns = createMemo(() =>
    state.interns.filter((z) => z.status !== "archived"),
  );
  const owner = () => internForChat(view.selectedChatId);
  const hosted = hostedInterns();
  return (
    <Show when={state.internsSupported !== false}>
      <section class="zp-sidebar" aria-label="Interns">
        <div class="zp-sidebar-heading">
          <button
            type="button"
            onClick={() => {
              setView((d) => {
                d.selectedChatId = null;
              });
              navigate({ kind: "interns", internId: "" });
            }}
          >
            Interns
          </button>
          <button
            type="button"
            class="zp-icon"
            aria-label="New Intern"
            title="New Intern"
            onClick={() => navigate({ kind: "newIntern" })}
          >
            <Icon name="plus" size={13} />
          </button>
        </div>
        <Show when={hosted}><CloudRows /></Show>
        <Show when={state.internsError}>
          <p class="zp-error">Interns unavailable: {state.internsError}</p>
        </Show>
        <For each={interns()}>
          {(intern) => {
            const waiting = () =>
              intern.decisions.filter((d) => d.answer === null).length;
            const mood = createMemo(() => moodOf(intern, now()));
            const workers = createMemo(() =>
              intern.workers.filter(
                (w) => workerVisible(w.chatId) && (w.queuePosition !== undefined || threadActive(w.chatId)),
              ).sort((a,b)=>workerRank(a)-workerRank(b)||(a.queuePosition ?? 0)-(b.queuePosition ?? 0)||a.chatId.localeCompare(b.chatId)),
            );
            return (
              <div class="zp-sidebar-group" data-intern-id={intern.id}>
                <div
                  class="zp-sidebar-row"
                  data-selected={owner()?.id === intern.id ? "true" : undefined}
                >
                  <button
                    type="button"
                    class="zp-sidebar-open"
                    aria-label={`Open Intern ${intern.config.name}`}
                    aria-describedby={`zp-mood-${intern.id}`}
                    title={moodLabel[mood()]}
                    onClick={() => openIntern(intern)}
                  >
                    <Avatar avatar={avatarOf(intern)} image={intern.config.avatarImage} size={17} mood={mood()} />
                    <span id={`zp-mood-${intern.id}`} hidden>{moodLabel[mood()]}</span>
                    <span>{intern.config.name}</span>
                    <Show when={waiting()}>
                      <span class="zp-badge" title="Decisions waiting for you">
                        {waiting()}
                      </span>
                    </Show>
                    <Show when={intern.status !== "active"}>
                      <span
                        class="zp-status-dot"
                        title={statusLabel(intern.status)}
                      />
                    </Show>
                  </button>
                  <Menu
                    trigger={(attrs) => (
                      <button
                        {...attrs}
                        type="button"
                        class="zp-icon zp-sidebar-more"
                        aria-label={`Actions for ${intern.config.name}`}
                      >
                        <Icon name="menu-dots" size={13} />
                      </button>
                    )}
                    items={[
                      {
                        label: "Intern settings",
                        icon: "settings",
                        onSelect: () =>
                          navigate({ kind: "newIntern", internId: intern.id }),
                      },
                      {
                        label: intern.status === "active" ? "Pause" : "Resume",
                        onSelect: () =>
                          act(intern.id, {
                            type: "setStatus",
                            status:
                              intern.status === "active" ? "paused" : "active",
                          }),
                      },
                      { label: "Open Intern", onSelect: () => openIntern(intern) },
                    ]}
                  />
                </div>
                <For each={workers()}>
                  {(worker) => (
                    <div class="zp-sidebar-worker">
                      <button
                        type="button"
                        data-selected={
                          view.selectedChatId === worker.chatId
                            ? "true"
                            : undefined
                        }
                        title={workerStatus(worker)}
                        onClick={() => openChat(worker.chatId)}
                      >
                        <ThreadMarkIcon mark={workerMark(intern, worker.chatId)} />
                        <span class="zp-sidebar-worker-label">
                          {workerLabel(intern, worker.chatId)}
                        </span><Show when={worker.queuePosition !== undefined}><small class="zp-queued-badge">Queued</small></Show>
                      </button>
                      <button
                        type="button"
                        class="zp-icon"
                        aria-label={`Archive ${workerLabel(intern, worker.chatId)}`}
                        onClick={() =>
                          act(intern.id, {
                            type: "archiveWorker",
                            chatId: worker.chatId,
                          })
                        }
                      >
                        <Icon name="archive-minimalistic" size={12} />
                      </button>
                    </div>
                  )}
                </For>
              </div>
            );
          }}
        </For>
      </section>
    </Show>
  );
}
