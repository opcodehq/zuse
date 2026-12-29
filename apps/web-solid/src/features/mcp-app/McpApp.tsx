// The interactive view an MCP server's tool brought, under its tool call. The page itself runs in the shell's sandbox;
// this component decides when it runs and frames it.
import { createEffect, createSignal, onCleanup, onSettled, Show, untrack } from "solid-js";
import type { MessagePart } from "@/core/protocol";
import { rpc } from "@/core/connection";
import { state } from "@/core/store";
import type { Subscription } from "@/core/rpc";
import { resolvedTheme } from "@/shell/theme";
import { Icon } from "@/ui/Icon";
import { Button, IconButton } from "@/ui/primitives";
import { outputDetail, type ToolPart } from "@/features/transcript/model";
import { blobState, fetchBlob } from "@/features/transcript/resources";
import { OutputLines } from "@/features/transcript/ToolGroup";
import { type DisplayMode, hostContext } from "./context";
import { connectShell } from "./shell";
import { type AppView, shellUrl, watchView } from "./view";
import "./mcp-app.css";

const DEFAULT_HEIGHT = 200;
/** Longer than the shell gives the page, for a shell that never loads. */
const LOAD_TIMEOUT = 45_000;
const MAX_REMEMBERED = 256;
/** Heights of views seen here, so one that was unloaded comes back without moving the chat. */
const heights = new Map<string, number>();
function rememberHeight(id: string, height: number) {
  heights.delete(id);
  heights.set(id, height);
  if (heights.size > MAX_REMEMBERED) heights.delete(heights.keys().next().value!);
}

const credentialless = "credentialless" in HTMLIFrameElement.prototype;

export function McpApp(props: { chatId: string; part: Extract<MessagePart, { kind: "mcpApp" }>; tool?: ToolPart }) {
  let dialog!: HTMLDialogElement;
  let shell: ReturnType<typeof connectShell> | undefined;
  // Never changes for a mounted row.
  const { chatId, id } = untrack(() => ({ chatId: props.chatId, id: props.part.id }));
  const [near, setNear] = createSignal(false);
  const [loaded, setLoaded] = createSignal(false);
  const [view, setView] = createSignal<AppView | null>(null);
  const [live, setLive] = createSignal<boolean | null>(null);
  const [started, setStarted] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const [mode, setMode] = createSignal<DisplayMode>("inline");
  const [canExpand, setCanExpand] = createSignal(true);
  const [height, setHeight] = createSignal(heights.get(id) ?? DEFAULT_HEIGHT);
  const connected = () => state.connection.kind === "connected";

  onSettled(() => {
    // One screen above and below what is visible. The scroller clips, so it has to be the root.
    const observer = new IntersectionObserver(([entry]) => setNear(entry!.isIntersecting), { root: dialog.closest(".t-scroller"), rootMargin: "100% 0px" });
    observer.observe(dialog.parentElement!);
    return () => observer.disconnect();
  });

  const unload = () => {
    setLoaded(false);
    setStarted(false);
    setView(null);
    setLive(null);
  };
  createEffect(() => near() || mode() === "fullscreen", wanted => {
    if (wanted) setLoaded(true);
    // The page may finish what it is doing first; `onClosed` unloads it.
    else if (shell && untrack(started)) shell.close();
    else unload();
  });

  createEffect(() => loaded() && !failed() && connected() && state.epoch, open => {
    if (open === false) return;
    let subscription: Subscription | undefined = watchView(chatId, id, {
      // A reconnect sends the same view again: the page that runs stays.
      onView: next => { if (!untrack(view)) setView(next); },
      onLive: setLive,
      onEnd: () => {
        subscription = undefined;
        setLive(false);
        if (rpc.connected && !untrack(view)) setFailed(true);
      },
    });
    return () => subscription?.cancel();
  });

  const giveUp = () => {
    setFailed(true);
    show("inline");
    unload();
  };
  createEffect(() => !!view() && !started(), waiting => {
    if (!waiting) return;
    const timer = setTimeout(giveUp, LOAD_TIMEOUT);
    return () => clearTimeout(timer);
  });

  const context = () => {
    const style = getComputedStyle(dialog);
    return hostContext(untrack(resolvedTheme), untrack(mode), token => style.getPropertyValue(token));
  };
  // The theme's own effect changes the tokens in the same flush, so read them after it.
  createEffect(() => [resolvedTheme(), mode()] as const, () => queueMicrotask(() => shell?.context()));

  const show = (next: DisplayMode) => {
    if (next === untrack(mode)) return;
    // A modal dialog leaves the frame where it is in the document, so the page keeps running.
    if (next === "fullscreen") {
      dialog.removeAttribute("open");
      dialog.showModal();
    } else {
      dialog.close();
      dialog.setAttribute("open", "");
    }
    setMode(next);
  };

  const Frame = (frameProps: { view: AppView }) => {
    onCleanup(() => {
      shell?.disconnect();
      shell = undefined;
    });
    return (
      <iframe
        ref={(frame: HTMLIFrameElement) => {
          shell = connectShell({
            frame, chatId, partId: id, view: untrack(() => frameProps.view), height: untrack(height), context,
            events: {
              onStarted: () => setStarted(true),
              onFailed: giveUp,
              onClosed: () => {
                unload();
                // Scrolled back while it was closing.
                if (untrack(near)) queueMicrotask(() => setLoaded(true));
              },
              onHeight: next => { setHeight(next); rememberHeight(id, next); },
              onFullscreen: setCanExpand,
              onDisplay: show,
            },
          });
        }}
        title={props.part.title}
        // No allow-same-origin: even the page around the view has none of the app's access.
        sandbox="allow-scripts allow-forms"
        referrerpolicy="no-referrer"
        src={shellUrl(untrack(() => frameProps.view.domains), import.meta.env.BASE_URL, credentialless)}
        data-started={started() ? "true" : undefined}
      />
    );
  };

  return (
    <div class="mcp-app-place">
      <dialog ref={dialog} open class="mcp-app" role={mode() === "fullscreen" ? "dialog" : "region"} aria-label={`${props.part.title}, from ${props.part.server}`} onCancel={event => { event.preventDefault(); show("inline"); }}>
        <div class="mcp-app-head">
          <span class="mcp-app-title">{props.part.title}</span>
          <span class="mcp-app-server">{props.part.server}</span>
          <Show when={!failed() && (live() === false || (view() && !connected()))}>
            <span class="mcp-app-ended" title={connected() ? "The agent's session has ended. This is the last result." : "Waiting for the connection. This is the last result."}>Not live</span>
          </Show>
          <Show when={!failed() && canExpand()}>
            <IconButton size="sm" icon={mode() === "fullscreen" ? "collapse-arrows" : "expand-arrows"} iconSize={13} label={mode() === "fullscreen" ? "Exit full screen" : "Full screen"} disabled={!started()} onClick={() => show(mode() === "fullscreen" ? "inline" : "fullscreen")} />
          </Show>
        </div>
        <Show when={!failed()} fallback={<PlainResult tool={props.tool} onRetry={() => setFailed(false)} />}>
          <div class="mcp-app-stage" data-border={view()?.border === false ? undefined : "true"} style={{ height: `${height()}px` }}>
            <Show when={view()}>{value => <Frame view={value()} />}</Show>
            <Show when={!started()}>
              <div class="mcp-app-note" role="status">{connected() || view() ? "Loading view…" : "Waiting for the connection…"}</div>
            </Show>
          </div>
        </Show>
      </dialog>
    </div>
  );
}

function PlainResult(props: { tool?: ToolPart; onRetry: () => void }) {
  createEffect(() => props.tool?.outputRef, ref => { if (ref) void fetchBlob(ref); });
  const output = () => {
    const ref = props.tool?.outputRef;
    const blob = ref ? blobState(ref) : undefined;
    return outputDetail(blob?.status === "ready" ? blob.text : props.tool?.output);
  };
  return (
    <div class="mcp-app-failed">
      <div class="mcp-app-failed-head" role="status">
        <Icon name="danger-triangle" size={13} />
        <span>This view couldn't be shown.{output() ? " Here is the tool's result." : ""}</span>
        <Button size="sm" variant="ghost" onClick={() => props.onRetry()}>Try again</Button>
      </div>
      <Show when={output()}>{detail => <OutputLines detail={detail()} wrap />}</Show>
    </div>
  );
}
