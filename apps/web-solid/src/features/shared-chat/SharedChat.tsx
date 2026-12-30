// What a chat link opens: the chat as it happens, to read and nothing else.
import type { SessionMessageEntry } from "@/core/protocol";
import { setViewOnly } from "@/core/shared-view";
import { setState, state } from "@/core/store";
import { applyTranscriptFrame } from "@/core/transcript";
import { Transcript } from "@/features/transcript";
import { Icon } from "@/ui/Icon";
import { chatProvider, harnessIcon } from "@/ui/harness";
import { Button } from "@/ui/primitives";
import { createSignal, flush, onCleanup, Show, type StoreSetter } from "solid-js";
import { parseLink, type About, type Frame } from "./open";
import { AskName, Notice } from "./Notice";
import { leaveToSignIn } from "./return";
import { away, note, steady, type Situation } from "./situation";
import { StartOwn } from "./StartOwn";
import { watch } from "./watch";
import "./shared-chat.css";

const setMessages: StoreSetter<SessionMessageEntry[]> = update => {
  setState(draft => { if (draft.transcript) update(draft.transcript.messages); });
};

/** What this browser's person was called last time, to fill in, and in this tab, so a reload doesn't ask again. */
const NAME = "zuse.sharedChat.name";

export function SharedChat() {
  const link = parseLink(location.pathname, location.hash);
  const [about, setAbout] = createSignal<About | null>(null);
  const [cut, setCut] = createSignal(false);
  let latest: Situation = { connected: null, online: false, current: false, shown: false, over: link ? undefined : { type: "ended" } };
  /** What the page says of it, which lets a short gap pass. */
  const [situation, setSituation] = createSignal<Situation>(latest);
  const told = steady(now => {
    setSituation(now);
    flush();
    if (link && state.transcript) markWorking(link.share);
  });
  onCleanup(told.stop);
  const change = (next: Partial<Situation>) => { latest = { ...latest, ...next }; told.update(latest); };
  setViewOnly(true);

  /** Nobody is known to work on a chat that isn't shown as it is now, whatever its last message says. */
  const markWorking = (chatId: string) => {
    const working = situation().current && state.transcript?.messages.at(-1)?.status === "streaming";
    setState(draft => { draft.sessions[chatId] = { chatId, status: working ? "working" : "idle" }; });
  };
  /** What is on screen stops being from now at this moment, unless the relay knows an earlier one. */
  const settle = (next: { online: boolean; current: boolean; asOf?: number }) => {
    const { current, asOf } = latest;
    change({ online: next.online, current: next.current, asOf: next.asOf ?? (current ? Date.now() : asOf) });
  };
  const show = (chatId: string, frame: Frame) => {
    const { chat, cut: older, ...body } = frame.body;
    if (chat) {
      setAbout(chat);
      document.title = `${chat.title || "Shared chat"} · Zuse`;
    }
    if (frame.kind === "snapshot") setCut(older === true);
    if (state.transcript?.chatId !== chatId) {
      setState(draft => { draft.transcript = { chatId, ready: true, messages: [], contextUsage: null, notice: null }; });
      flush();
    }
    applyTranscriptFrame(setMessages, state.transcript!.messages, body);
    change({ shown: true });
    flush();
    markWorking(chatId);
  };

  // The whole link pasted after a cut one differs only past the #, which doesn't load the page again.
  const reload = () => location.reload();
  window.addEventListener("hashchange", reload);
  onCleanup(() => window.removeEventListener("hashchange", reload));

  const thisTab = `${NAME}:${link?.share}`;
  let name = sessionStorage.getItem(thisTab);
  let stop: (() => void) | undefined;
  let turn = 0;
  const start = () => {
    if (!link) return;
    const mine = ++turn;
    stop?.();
    stop = undefined;
    void watch(location.origin, link.share, link.secret, name, {
      frame: frame => show(link.share, frame),
      state: settle,
      connected: connected => {
        if (!connected) settle({ online: false, current: false });
        change({ connected });
      },
      refused: over => {
        settle({ online: false, current: false });
        // What was watched so far stays, unless it isn't this person's to see anymore.
        if (over.type === "busy") return change({ over });
        setState(draft => { draft.transcript = null; });
        setAbout(null);
        document.title = "Shared chat · Zuse";
        change({ over, shown: false });
      },
    }).then(done => { if (mine === turn) stop = done; else done(); }, () => change({ over: { type: "unsupported" } }));
  };
  onCleanup(() => { turn++; stop?.(); });
  start();
  const again = () => { change({ over: undefined, connected: null }); start(); };
  const join = (as: string) => {
    localStorage.setItem(NAME, as);
    sessionStorage.setItem(thisTab, as);
    name = as;
    again();
  };

  const said = () => note(situation());
  const over = () => situation().over?.type;
  const asking = () => over() === "name";
  const icon = () => { const agent = chatProvider({ harness: about()?.agent ?? "" }); return agent ? harnessIcon(agent) : null; };
  return (
    <div class="shared-chat">
      <header class="shared-chat-bar">
        <Show when={about()} fallback={<h1 class="shared-chat-title">Shared chat</h1>}>
          <Show when={icon()}>{name => <Icon name={name()} size={16} />}</Show>
          <h1 class="shared-chat-title" title={about()!.title}>{about()!.title || "Untitled chat"}</h1>
        </Show>
        <span class="shared-chat-state" role="status" data-live={said().live ? "true" : undefined}>{said().label}</span>
        <div class="shared-chat-actions">
          <a class="btn" data-variant={situation().shown ? "primary" : "outline"} href="https://www.zuse.sh/download" target="_blank" rel="noopener noreferrer">Get Zuse</a>
        </div>
      </header>
      <main class="shared-chat-body">
        <Show when={asking()}><AskName name={localStorage.getItem(NAME) ?? ""} onName={join} /></Show>
        <Show when={!asking() && !situation().shown}>
          <Notice heading={said().heading} detail={said().detail} busy={!over()}>
            <Show when={over() === "signIn" || over() === "notInvited"}>
              <div class="shared-chat-choices">
                <Button variant="primary" onClick={() => void leaveToSignIn(over() === "notInvited")}>{over() === "signIn" ? "Sign in or create an account" : "Use another account"}</Button>
              </div>
            </Show>
            <Show when={over() === "expired"}>
              <div class="shared-chat-choices"><Button onClick={again}>Try again</Button></div>
            </Show>
          </Notice>
        </Show>
        <Show when={situation().shown}>
          <Show when={cut()}><p class="shared-chat-cut">This chat is long, so its earliest messages aren't shown.</p></Show>
          <Transcript showTabs={false} />
          <StartOwn away={away(situation())} />
        </Show>
      </main>
    </div>
  );
}
