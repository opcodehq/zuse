import { workerRank, workerStatus } from "./threads-model";
import { createMemo, createSignal, For, Show } from "solid-js";
import { state } from "@/core/store";
import { navigate, openChat, setView, view } from "@/core/view";
import { zapperForChat } from "@/core/zappers";
import { Icon } from "@/ui/Icon";
import { Menu } from "@/ui/primitives";
import { Avatar, avatarOf, moodOf } from "./Avatar";
import { moodLabel } from "./mascot-motion";
import { now } from "@/features/sidebar/util";
import {
  act,
  openZapper,
  statusLabel,
  threadActive,
  workerLabel,
  workerMark,
  workerVisible,
} from "./state";
import { ThreadMarkIcon } from "./ThreadMark";
import { cloudZappers, hostedZappers, openCloudZapper } from "./cloud";
import { cloudMood, computerLabel, needsCount, needsLabel, type CloudZapper } from "./cloud-model";
import { DeleteCloudZapper } from "./CloudZapper";
import "./zappers.css";

/** The account's cloud Zappers, beside its cloud chats. */
function CloudRows() {
  const [removing, setRemoving] = createSignal<CloudZapper | null>(null);
  return (
    <>
      <For each={cloudZappers.rows.filter(row => row.zapper.status !== "archived")}>
        {row => {
          const needs = () => needsCount(row.zapper);
          const name = () => row.zapper.config.name;
          return (
            <div class="zp-sidebar-row" data-zapper-id={row.zapper.id} data-selected={view.route.kind === "zappers" && view.route.zapperId === row.zapper.id ? "true" : undefined}>
              <button type="button" class="zp-sidebar-open" aria-label={`Open Zapper ${name()}`} title={computerLabel(row.status)} onClick={() => openCloudZapper(row.zapper.id)}>
                <Avatar avatar={avatarOf(row.zapper)} image={row.zapper.config.avatarImage} size={17} mood={cloudMood(row)} />
                <span>{name()}</span>
                <Show when={needs()}>{count => <span class="zp-badge" title={needsLabel(count())}>{count()}</span>}</Show>
                <Show when={row.zapper.status !== "active"}><span class="zp-status-dot" title={statusLabel(row.zapper.status)} /></Show>
              </button>
              <Menu
                trigger={attrs => <button {...attrs} type="button" class="zp-icon zp-sidebar-more" aria-label={`Actions for ${name()}`}><Icon name="menu-dots" size={13} /></button>}
                items={[
                  { label: "Open Zapper", onSelect: () => openCloudZapper(row.zapper.id) },
                  { label: "Delete Zapper", danger: true, onSelect: () => setRemoving(row) },
                ]}
              />
            </div>
          );
        }}
      </For>
      <Show when={cloudZappers.error && !cloudZappers.rows.length}><p class="zp-error">Zappers unavailable: {cloudZappers.error}</p></Show>
      <Show when={removing()}>{row => <DeleteCloudZapper row={row()} onClose={() => setRemoving(null)} />}</Show>
    </>
  );
}

export function ZapperSidebar() {
  const zappers = createMemo(() =>
    state.zappers.filter((z) => z.status !== "archived"),
  );
  const owner = () => zapperForChat(view.selectedChatId);
  const hosted = hostedZappers();
  return (
    <Show when={state.zappersSupported !== false}>
      <section class="zp-sidebar" aria-label="Zappers">
        <div class="zp-sidebar-heading">
          <button
            type="button"
            onClick={() => {
              setView((d) => {
                d.selectedChatId = null;
              });
              navigate({ kind: "zappers", zapperId: "" });
            }}
          >
            Zappers
          </button>
          <button
            type="button"
            class="zp-icon"
            aria-label="New Zapper"
            title="New Zapper"
            onClick={() => navigate({ kind: "newZapper" })}
          >
            <Icon name="plus" size={13} />
          </button>
        </div>
        <Show when={hosted}><CloudRows /></Show>
        <Show when={state.zappersError}>
          <p class="zp-error">Zappers unavailable: {state.zappersError}</p>
        </Show>
        <For each={zappers()}>
          {(zapper) => {
            const waiting = () =>
              zapper.decisions.filter((d) => d.answer === null).length;
            const mood = createMemo(() => moodOf(zapper, now()));
            const workers = createMemo(() =>
              zapper.workers.filter(
                (w) => workerVisible(w.chatId) && (w.queuePosition !== undefined || threadActive(w.chatId)),
              ).sort((a,b)=>workerRank(a)-workerRank(b)||(a.queuePosition ?? 0)-(b.queuePosition ?? 0)||a.chatId.localeCompare(b.chatId)),
            );
            return (
              <div class="zp-sidebar-group" data-zapper-id={zapper.id}>
                <div
                  class="zp-sidebar-row"
                  data-selected={owner()?.id === zapper.id ? "true" : undefined}
                >
                  <button
                    type="button"
                    class="zp-sidebar-open"
                    aria-label={`Open Zapper ${zapper.config.name}`}
                    aria-describedby={`zp-mood-${zapper.id}`}
                    title={moodLabel[mood()]}
                    onClick={() => openZapper(zapper)}
                  >
                    <Avatar avatar={avatarOf(zapper)} image={zapper.config.avatarImage} size={17} mood={mood()} />
                    <span id={`zp-mood-${zapper.id}`} hidden>{moodLabel[mood()]}</span>
                    <span>{zapper.config.name}</span>
                    <Show when={waiting()}>
                      <span class="zp-badge" title="Decisions waiting for you">
                        {waiting()}
                      </span>
                    </Show>
                    <Show when={zapper.status !== "active"}>
                      <span
                        class="zp-status-dot"
                        title={statusLabel(zapper.status)}
                      />
                    </Show>
                  </button>
                  <Menu
                    trigger={(attrs) => (
                      <button
                        {...attrs}
                        type="button"
                        class="zp-icon zp-sidebar-more"
                        aria-label={`Actions for ${zapper.config.name}`}
                      >
                        <Icon name="menu-dots" size={13} />
                      </button>
                    )}
                    items={[
                      {
                        label: "Zapper settings",
                        icon: "settings",
                        onSelect: () =>
                          navigate({ kind: "newZapper", zapperId: zapper.id }),
                      },
                      {
                        label: zapper.status === "active" ? "Pause" : "Resume",
                        onSelect: () =>
                          act(zapper.id, {
                            type: "setStatus",
                            status:
                              zapper.status === "active" ? "paused" : "active",
                          }),
                      },
                      { label: "Open Zapper", onSelect: () => openZapper(zapper) },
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
                        <ThreadMarkIcon mark={workerMark(zapper, worker.chatId)} />
                        <span class="zp-sidebar-worker-label">
                          {workerLabel(zapper, worker.chatId)}
                        </span><Show when={worker.queuePosition !== undefined}><small class="zp-queued-badge">Queued</small></Show>
                      </button>
                      <button
                        type="button"
                        class="zp-icon"
                        aria-label={`Archive ${workerLabel(zapper, worker.chatId)}`}
                        onClick={() =>
                          act(zapper.id, {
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
