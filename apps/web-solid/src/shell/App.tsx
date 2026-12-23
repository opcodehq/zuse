import { Seam } from "./Seam";
import { internsEnabled } from "@/core/experiments";
import { hiddenInternChat } from "@/core/interns";
import { inComputerFrame, multiMode } from "@/features/connection/multi/model";
// The window frame: sidebar, main pane and optional right panel, matching desktop's layout.
import { narrowLayout, setSidebarVisible, setView, sidebarVisible, view } from "@/core/view";
import { WebOnboarding } from "@/features/connection/WebOnboarding";
import { Composer } from "@/features/composer";
import { ConnectionGate } from "@/features/connection";
import { ErrorScreen, Extras } from "@/features/extras";
import { Sidebar } from "@/features/sidebar";
import { Compare } from "@/features/run-groups/Compare";
import { comparedGroup } from "@/features/run-groups/store";
import { Transcript } from "@/features/transcript";
import { BottomTerminal } from "@/features/workspace/BottomTerminal";
import { RightPanel, TopBar } from "@/features/workspace";
import { ToastRegion } from "@/ui/primitives";
import { dynamic, type JSX } from "@solidjs/web";
import { Errored, Match, Show, Switch, createEffect, createMemo, createSignal, lazy, onCleanup } from "solid-js";
// App-wide effects that must run before Settings is ever opened: session chimes, banners, reduced motion.
// App-wide effects that must run before Settings is ever opened: session chimes, banners, reduced motion.
import "@/features/settings/alerts";
// The composer tray shows project setup progress, so the projects styles load with the frame.
// The composer tray shows project setup progress, so the projects styles load with the frame.
import "@/features/projects/projects.css";

// Routes off the chat screen load on demand and are warmed once the first screen is idle.
const loadSettings = () => import("@/features/settings");
const loadProjects = () => import("@/features/projects");
const loadPlugins = () => import("@/features/plugins-cloud");
const Interns = lazy(() => import("@/features/interns/Page").then(m => ({ default: m.InternPage })));
const InternConfig = lazy(() => import("@/features/interns/Config").then(m => ({ default: m.ConfigPage })));
const Settings = lazy(() => loadSettings().then((m) => ({ default: m.Settings })));
const PullRequests = lazy(() => import("@/features/pull-requests/Page").then(m => ({ default: m.PullRequestsPage })));
const Usage = lazy(() => loadSettings().then((m) => ({ default: m.Usage })));
const CloudTask = lazy(() => loadPlugins().then(m => ({ default: m.CloudTask })));
const Plugins = lazy(() => loadPlugins().then((m) => ({ default: m.Plugins })));
const NewProject = lazy(() => loadProjects().then((m) => ({ default: m.NewProject })));
const ProjectArchive = lazy(() => loadProjects().then((m) => ({ default: m.ProjectArchive })));
if (typeof window !== "undefined") {
  const warm = () => void Promise.all([loadSettings(), loadProjects(), loadPlugins()]).catch(() => {});
  if ("requestIdleCallback" in window) requestIdleCallback(warm, { timeout: 4000 });
  else setTimeout(warm, 2000);
}

export function App() {
  return (
    <Errored fallback={(error, reset) => <Fatal error={error()} reset={reset} />}>
      <ConnectionGate>
        <WebOnboarding><Frame /></WebOnboarding>
      </ConnectionGate>
      <Extras />
      <ToastRegion />
    </Errored>
  );
}

// Desktop panel metrics: crates/ui/src/settings.rs (widths), crates/ui/src/shell/panel_layout.rs (equal split) and
// WidthTween::panel in crates/ui/src/shell.rs (motion).
const SIDEBAR_MIN = 200;
const SIDEBAR_MAX = 300;
const SIDEBAR_DEFAULT = 232;
const RIGHT_MIN = 360;
const CHAT_MIN = 300;
const GUTTER = 4;
/** The titlebar band; seams start below it, like desktop's resize hitboxes. */
const TITLEBAR = 38;

/** A column moving `distance` px: 180ms up to the sidebar's width, growing with the square root of the distance to 240ms. */
const panelDuration = (distance: number) => 180 * Math.min(4 / 3, Math.max(1, Math.sqrt(distance / SIDEBAR_DEFAULT)));
/** Desktop's dialog entrance curve (motion::EASE): eases in gently and lands without overshoot. */
const PANEL_EASE = "cubic-bezier(0.25, 0.1, 0.25, 1)";
// Settings → Reduce motion resolves the system preference into this attribute (features/settings/alerts.ts).
const reducedMotion = () => document.documentElement.dataset.reduceMotion === "on";
const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

/**
 * Eases an element's width to `to` from whatever it paints now, so a toggle mid-flight reverses from the visible
 * width. `direct` (dragging, window resizing, first paint) and reduced motion apply the width at once.
 */
function widthMotion() {
  let running: Animation | undefined;
  return (el: HTMLElement, to: number, options: { direct?: boolean; done?: () => void } = {}) => {
    const from = el.getBoundingClientRect().width;
    running?.cancel();
    running = undefined;
    el.style.width = `${to}px`;
    if (options.direct || reducedMotion() || Math.abs(to - from) < 0.5 || typeof el.animate !== "function") {
      options.done?.();
      return;
    }
    const animation = el.animate([{ width: `${from}px` }, { width: `${to}px` }], { duration: panelDuration(Math.abs(to - from)), easing: PANEL_EASE });
    running = animation;
    animation.onfinish = () => {
      if (running === animation) running = undefined;
      options.done?.();
    };
  };
}

function Frame() {
  const [dragging, setDragging] = createSignal(false);
  const [windowWidth, setWindowWidth] = createSignal(window.innerWidth);
  // Set around writes that follow the window edge or a key press, so the columns move with them at once.
  let snap = false;
  const direct = () => snap || dragging();

  // Memos, so the effects below run when the answer changes. The computers list is rewritten on every snapshot
  // (typing in the composer marks the snapshot dirty), and a plain function would re-run them each time.
  const sidebarShown = createMemo(() => !inComputerFrame() && !multiMode() && sidebarVisible() && !narrowLayout());
  const sidebarWidth = () => clamp(view.preferences.sidebarWidth, SIDEBAR_MIN, SIDEBAR_MAX);
  const rightOpen = createMemo(() => (view.route.kind === "chat" || view.route.kind === "interns") && !!view.rightPanel && !comparedGroup());
  // The width app-main shares between its cards once the sidebar settles: the window less the sidebar and three gutters.
  const space = () => windowWidth() - (sidebarShown() ? sidebarWidth() : 0) - 3 * GUTTER;
  const rightMax = () => Math.max(RIGHT_MIN, space() - CHAT_MIN);
  const rightWidth = () => clamp(view.preferences.rightPanelWidth, RIGHT_MIN, rightMax());
  // Desktop's content_split: equal halves, the panel keeping its minimum and the conversation as much of its own as fits.
  const resplit = () => setView(draft => { draft["preferences"]!["rightPanelWidth"] = Math.round(clamp(space() / 2, RIGHT_MIN, rightMax())); });
  const snapTo = (write: () => void) => {
    snap = true;
    (write)();
    snap = false;
  };

  // Keep the sidebar mounted when closed to preserve its scroll position.
  // The right column stays mounted while it closes. `enter` marks a mount caused by opening;
  // anything already open on first paint (a reload, crossing the narrow breakpoint) appears at its width.
  const [rightMounted, setRightMounted] = createSignal(rightOpen() && !narrowLayout());
  const enter = { right: false };
  const take = (key: keyof typeof enter) => {
    const value = enter[key];
    enter[key] = false;
    return value;
  };
  createEffect(sidebarShown, () => {
    // Opening or closing a column re-splits the conversation and the panel, like desktop; both ease together.
    if (rightOpen() && !narrowLayout()) resplit();
  }, { defer: true });
  createEffect(rightOpen, (open) => {
    if (narrowLayout()) return;
    if (open) {
      if (!view.preferences.rightPanelSized) resplit();
      if (!rightMounted()) {
        enter.right = true;
        setRightMounted(true);
      }
    }
  }, { defer: true });
  createEffect(narrowLayout, (narrow) => {
    setRightMounted(rightOpen() && !narrow);
  }, { defer: true });
  const onResize = () =>
    // eslint-disable-next-line solid/reactivity -- runs from the window's resize event
    snapTo(() => {
      setWindowWidth(window.innerWidth);
      // Desktop keeps the halves equal while the window changes size; a dragged seam holds until then.
      if (rightOpen() && !narrowLayout()) resplit();
    });
  window.addEventListener("resize", onResize);
  onCleanup(() => window.removeEventListener("resize", onResize));

  // The drawer takes focus when it opens and gives it back to whatever opened it.
  let drawer: HTMLElement | undefined;
  let opener: HTMLElement | null = null;
  // Store updates must not repeat the focus transfer while the drawer stays open.
  const drawerOpen = createMemo(() => !inComputerFrame() && !multiMode() && narrowLayout() && view.drawerOpen);
  createEffect(drawerOpen, (open) => {
    if (open) {
      opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      queueMicrotask(() => drawer?.focus());
    } else {
      // Closing by Escape or the scrim drops focus with the drawer; a pick that moved focus elsewhere keeps it.
      const lost = !document.activeElement || document.activeElement === document.body || !!drawer?.contains(document.activeElement);
      if (lost && opener?.isConnected) opener.focus();
      opener = null;
    }
  }, { defer: true });
  return (
    <div class="app" data-narrow={narrowLayout() ? "true" : undefined} data-resizing={dragging() ? "true" : undefined}>
      <Show
        when={narrowLayout()}
        fallback={
          <>
            <Column
              tag="aside"
              class="app-sidebar"
              label="Sidebar"
              open={sidebarShown()}
              width={sidebarWidth()}
              direct={direct}
              enter={false}
            >
              <div class="app-sidebar-inner" style={{ width: `${sidebarWidth()}px` }}>
                <Sidebar />
              </div>
            </Column>
            <Show when={sidebarShown()}>
              <Seam
                label="Resize sidebar"
                value={sidebarWidth()}
                style={{ left: `${sidebarWidth() + GUTTER / 2 - 10}px`, top: `${TITLEBAR}px` }}
                onActive={setDragging}
                onDrag={(x) => setView(draft => { draft["preferences"]!["sidebarWidth"] = clamp(Math.round(x - GUTTER / 2), SIDEBAR_MIN, SIDEBAR_MAX); })}
                onKey={(delta) => snapTo(() => setView(draft => { draft["preferences"]!["sidebarWidth"] = clamp(sidebarWidth() + delta, SIDEBAR_MIN, SIDEBAR_MAX); }))}
                onReset={() => (() => {
                  setView(draft => { draft["preferences"]!["sidebarWidth"] = SIDEBAR_DEFAULT; });
                  if (rightOpen()) resplit();
                })()}
              />
            </Show>
          </>
        }
      >
        <Show when={sidebarVisible()}>
          <button type="button" class="app-scrim" aria-label="Close sidebar" tabindex={-1} onClick={() => setSidebarVisible(false)} />
        </Show>
        <aside
          ref={drawer}
          inert={!sidebarVisible()}
          aria-hidden={sidebarVisible() ? undefined : "true"}
          style={{ visibility: sidebarVisible() ? undefined : "hidden" }}
          class="app-sidebar"
          aria-label="Sidebar"
          tabindex={-1}
          onKeyDown={(event) => {
            if (event.key === "Escape" && !event.defaultPrevented) {
              event.preventDefault();
              setSidebarVisible(false);
            }
          }}
        >
          <div class="app-sidebar-inner">
            <Sidebar />
          </div>
        </aside>
      </Show>
      <div class="app-main">
        <main class="app-pane">
          <Errored fallback={(error, reset) => <Fatal error={error()} reset={reset} />}>
            <Switch>
              <Match when={!location.hash.startsWith("#cloud=") && view.route.kind === "cloudTask"}><CloudTask /></Match>
              <Match when={view.route.kind === "interns" && internsEnabled()}><Interns /></Match>
              <Match when={view.route.kind === "newIntern" && internsEnabled()}><InternConfig /></Match>
              <Match when={view.route.kind === "settings"}><Settings /></Match>
              <Match when={view.route.kind === "usage"}><Usage /></Match>
              <Match when={view.route.kind === "pullRequests"}><PullRequests /></Match>
              <Match when={view.route.kind === "plugins"}><Plugins /></Match>
              <Match when={view.route.kind === "newProject"}><NewProject /></Match>
              <Match when={view.route.kind === "archive"}><ProjectArchive /></Match>
              <Match when={view.route.kind === "chat" && !hiddenInternChat(view.selectedChatId)}>
                <TopBar />
                <div class="app-chat">
                  <Show when={comparedGroup()} fallback={<><Transcript showTabs={false} /><Composer /></>}>
                    {group => <Compare group={group()} />}
                  </Show>
                </div>
                {/* Hidden with its chat; unmounting would end the shell. */}
                <div hidden={!!comparedGroup()} style={{ display: comparedGroup() ? "none" : "contents" }}><BottomTerminal /></div>
              </Match>
            </Switch>
          </Errored>
        </main>
        <Show
          when={!narrowLayout()}
          fallback={
            <Show when={rightOpen()}>
              <section class="app-right" aria-label="Workspace panel">
                <RightPanel />
              </section>
            </Show>
          }
        >
          <Show when={rightMounted()}>
            {/* The column includes the gutter before the card and eases its width; the card inside keeps its final
                width and stays anchored right, so opening uncovers it rather than reflowing it (desktop's mask). */}
            <Column
              tag="div"
              class="app-right-slot"
              open={rightOpen()}
              width={rightWidth() + GUTTER}
              direct={() => direct() || (view.route.kind !== "chat" && view.route.kind !== "interns")}
              enter={take("right")}
              onClosed={() => setRightMounted(false)}
            >
              <section class="app-right" style={{ width: `${rightWidth()}px` }} aria-label="Workspace panel">
                <RightPanel />
              </section>
            </Column>
            <Show when={rightOpen()}>
              <Seam
                label="Resize panel"
                value={rightWidth()}
                style={{ right: `${GUTTER + rightWidth() + GUTTER / 2 - 10}px`, top: `${TITLEBAR}px` }}
                onActive={setDragging}
                onDrag={(x) => setView(draft => { draft["preferences"]!["rightPanelWidth"] = clamp(Math.round(windowWidth() - 1.5 * GUTTER - x), RIGHT_MIN, rightMax()); draft["preferences"]!["rightPanelSized"] = true; })}
                // eslint-disable-next-line solid/reactivity -- a key handler
                onKey={(delta) => snapTo(() => setView(draft => { draft["preferences"]!["rightPanelWidth"] = clamp(rightWidth() - delta, RIGHT_MIN, rightMax()); draft["preferences"]!["rightPanelSized"] = true; }))}
                onReset={() => {
                  setView(draft => { draft["preferences"]!.rightPanelSized = false; });
                  resplit();
                }}
              />
            </Show>
          </Show>
        </Show>
      </div>
    </div>
  );
}

/** A column that eases its width open and closed (see `widthMotion`). */
function Column(props: {
  tag: "aside" | "div";
  class: string;
  label?: string;
  open: boolean;
  width: number;
  direct: () => boolean;
  enter: boolean;
  onClosed?: () => void;
  children: JSX.Element;
}) {
  let el!: HTMLElement;
  const Tag = dynamic(() => props.tag);
  const move = widthMotion();
  // eslint-disable-next-line solid/reactivity -- seed the initial visibility; the effect owns later changes
  const [closed, setClosed] = createSignal(!props.open);
  // eslint-disable-next-line solid/reactivity -- read once: whether this mount eases in
  const enter = props.enter;
  let first = true;
  createEffect(() => [props.open, props.width, props.direct()] as const, ([open, width, immediate]) => {
    const direct = (first && !enter) || immediate;
    first = false;
    if (open) setClosed(false);
    move(el, open ? width : 0, { direct, done: open ? undefined : () => {
      setClosed(true);
      props.onClosed?.();
    } });
  });
  return (
    <Tag ref={(node: HTMLElement) => { el = node; if (enter) node.style.width = "0px"; }} class={props.class} aria-label={props.label}
      inert={!props.open} aria-hidden={props.open ? undefined : "true"} style={{ visibility: closed() ? "hidden" : undefined }}>
      {props.children}
    </Tag>
  );
}

function Fatal(props: { error: unknown; reset: () => void }) {
  return <ErrorScreen error={props.error} reset={props.reset} />;
}
