// Guided tour overlay for the hosted web app (crates/ui/src/tour.rs and shell/first_run.rs).
// Targets mark themselves with data-tour="setup-chat|chats|new-chat|agent|workspace|settings".
import { hostedBrowser } from "@/core/auth";
import { navigate, view } from "@/core/view";
import { setupChat as isSetupChat } from "@/features/composer/cloud";
import { owner, ownerKey } from "@/features/plugins-cloud/account";
import { firstTaskOpen, onboardingFinished, onboardingOpen } from "@/features/plugins-cloud/cloud/onboarding";
import { Icon } from "@/ui/Icon";
import { Portal } from "@solidjs/web";
import { createEffect, createMemo, createRoot, createSignal, For, onCleanup, Show } from "solid-js";
import {
  CARD_HEIGHT_ESTIMATE,
  CARD_WIDTH,
  computeHole,
  createTour,
  currentStep,
  isRectOnScreen,
  nextStep,
  placeCard,
  prevStep,
  readTourCompleted,
  startsAfterOnboarding,
  syncVisibleStep,
  TOUR_ANCHORS,
  tourProgress,
  writeTourCompleted,
  type Rect,
  type StorageLike,
  type TourAnchor,
  type TourState,
  type Viewport,
} from "./model";
import "./tour.css";

export interface StartTourOptions {
  /** Include the setup-chat step first when onboarding opened one. */
  setupChat?: boolean;
  /** Optional starting step index (for visual fixtures). */
  step?: number;
}

type TourSession =
  | { readonly phase: "starting"; readonly setupChat: boolean; readonly startIndex?: number; readonly markOnClose: boolean }
  | { readonly phase: "active"; readonly tour: TourState; readonly markOnClose: boolean };

const FOCUSABLE = 'button:not([disabled]), a[href], input:not([disabled]), [tabindex]:not([tabindex="-1"])';

const [session, setSession] = createSignal<TourSession | null>(null);
// Storage can be unavailable in private windows; this tab still remembers completion.
const [completedHere, setCompletedHere] = createSignal<string[]>([]);

function safeStorage(): StorageLike | null {
  try {
    return typeof localStorage !== "undefined" ? localStorage : null;
  } catch {
    return null;
  }
}

const currentAccountId = () => owner()?.accountId ?? "";

function isCompleted(accountId: string): boolean {
  if (!accountId) return false;
  return completedHere().includes(accountId) || readTourCompleted(accountId, safeStorage());
}

function recordCompleted(accountId: string): void {
  if (!accountId) return;
  writeTourCompleted(accountId, safeStorage());
  setCompletedHere(list => (list.includes(accountId) ? list : [...list, accountId]));
}

/** Whether the guided tour is currently starting or visible. */
export function tourOpen(): boolean {
  return session() !== null;
}

/** Starts or replays the guided tour on the chat screen. */
export function startTour(options?: boolean | StartTourOptions): void {
  // Ignore DOM Event arguments if passed directly as an onClick handler.
  const opts: StartTourOptions = typeof options === "boolean"
    ? { setupChat: options }
    : options && typeof options === "object" && !("preventDefault" in options)
      ? options
      : {};
  if (view.route.kind !== "chat") navigate({ kind: "chat" });
  setSession({
    phase: "starting",
    setupChat: opts.setupChat === true,
    startIndex: opts.step,
    markOnClose: true,
  });
}

// Switching account or workspace closes any open tour without marking the new owner completed.
createRoot(() => {
  let lastOwner = ownerKey(owner());
  createEffect(() => ownerKey(owner()), (nextOwner) => {
    if (nextOwner !== lastOwner) {
      lastOwner = nextOwner;
      if (session()) setSession(null);
    }
  });
});

interface MeasuredTarget {
  readonly element: HTMLElement;
  readonly rect: Rect;
}

interface Measurement {
  readonly viewport: Viewport;
  readonly targets: Partial<Record<TourAnchor, MeasuredTarget>>;
  readonly present: ReadonlySet<TourAnchor>;
}

function readViewport(): Viewport {
  if (typeof window === "undefined") return { width: 0, height: 0 };
  return { width: window.innerWidth, height: window.innerHeight };
}

function clipByAncestors(element: HTMLElement, rect: Rect): Rect {
  let left = rect.x;
  let top = rect.y;
  let right = rect.x + rect.width;
  let bottom = rect.y + rect.height;
  let parent = element.parentElement;
  while (parent && parent !== document.documentElement) {
    const style = getComputedStyle(parent);
    const clipX = style.overflowX === "hidden" || style.overflowX === "clip";
    const clipY = style.overflowY === "hidden" || style.overflowY === "clip";
    if (clipX || clipY) {
      const box = parent.getBoundingClientRect();
      if (clipX) {
        left = Math.max(left, box.left);
        right = Math.min(right, box.right);
      }
      if (clipY) {
        top = Math.max(top, box.top);
        bottom = Math.min(bottom, box.bottom);
      }
    }
    parent = parent.parentElement;
  }
  return { x: left, y: top, width: Math.max(0, right - left), height: Math.max(0, bottom - top) };
}

function findVisibleTarget(anchor: TourAnchor, viewport: Viewport): MeasuredTarget | null {
  if (typeof document === "undefined") return null;
  const nodes = document.querySelectorAll<HTMLElement>(`[data-tour="${anchor}"]`);
  for (const el of nodes) {
    if (el.closest("[inert], [aria-hidden='true']")) continue;
    const style = getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden" || Number.parseFloat(style.opacity) <= 0) continue;
    const raw = el.getBoundingClientRect();
    const clipped = clipByAncestors(el, { x: raw.left, y: raw.top, width: raw.width, height: raw.height });
    if (isRectOnScreen(clipped, viewport)) return { element: el, rect: clipped };
  }
  return null;
}

function measureAll(): Measurement {
  const viewport = readViewport();
  const targets: Partial<Record<TourAnchor, MeasuredTarget>> = {};
  const present = new Set<TourAnchor>();
  for (const anchor of TOUR_ANCHORS) {
    const found = findVisibleTarget(anchor, viewport);
    if (found) {
      targets[anchor] = found;
      present.add(anchor);
    }
  }
  return { viewport, targets, present };
}

function trapTab(container: HTMLElement, event: KeyboardEvent): void {
  const items = [...container.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(el => el.offsetParent !== null);
  if (!items.length) {
    event.preventDefault();
    container.focus({ preventScroll: true });
    return;
  }
  const first = items[0]!;
  const last = items[items.length - 1]!;
  if (event.shiftKey && (document.activeElement === first || !container.contains(document.activeElement))) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && (document.activeElement === last || !container.contains(document.activeElement))) {
    event.preventDefault();
    first.focus();
  }
}

export function Tour() {
  const [measurement, setMeasurement] = createSignal<Measurement>({
    viewport: readViewport(),
    targets: {},
    present: new Set<TourAnchor>(),
  });
  const [cardHeight, setCardHeight] = createSignal(CARD_HEIGHT_ESTIMATE);
  const [ready, setReady] = createSignal(false);

  let cardRef: HTMLDivElement | undefined;
  let layerRef: HTMLDivElement | undefined;
  let previousFocus: HTMLElement | null = null;

  // Auto-start once per account immediately after hosted onboarding finishes.
  let onboardingAccount = "";
  let sawOnboarding = false;
  let autoStartedFor = "";
  createEffect(
    () => [hostedBrowser(), currentAccountId(), onboardingOpen() || firstTaskOpen(), onboardingFinished()] as const,
    ([hosted, id, inOnboarding, finished]) => {
      if (id !== onboardingAccount) {
        onboardingAccount = id;
        sawOnboarding = false;
        autoStartedFor = "";
      }
      if (!hosted || !id) return;
      if (inOnboarding) {
        sawOnboarding = true;
        return;
      }
      if (sawOnboarding && finished && autoStartedFor !== id) {
        autoStartedFor = id;
        if (!tourOpen() && startsAfterOnboarding(isCompleted(id))) {
          startTour({ setupChat: isSetupChat() });
        }
      }
    },
  );

  const active = createMemo(() => {
    const current = session();
    return current?.phase === "active" ? current : null;
  });

  const closeTour = (markCompleted: boolean) => {
    const id = currentAccountId();
    if (markCompleted && id) recordCompleted(id);
    setSession(null);
  };

  // Resolve "starting" once the chat route has rendered and targets can be measured.
  createEffect(() => [session(), view.route.kind] as const, ([current, routeKind]) => {
    if (!current || current.phase !== "starting" || routeKind !== "chat") return;
    let cancelled = false;
    let frame1 = 0;
    let frame2 = 0;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;

    const resolve = (allowRetry: boolean) => {
      if (cancelled) return;
      const latest = session();
      if (!latest || latest.phase !== "starting") return;
      const measured = measureAll();
      const tour = createTour(latest.setupChat, measured.present, {
        hosted: hostedBrowser(),
        startIndex: latest.startIndex,
      });
      if (tour) {
        setReady(false);
        setMeasurement(measured);
        setSession({ phase: "active", tour, markOnClose: latest.markOnClose });
        return;
      }
      if (allowRetry) {
        retryTimer = setTimeout(() => resolve(false), 120);
      } else {
        // Zero targets are on screen: close without consuming the one-time completion flag.
        setSession(null);
      }
    };

    frame1 = requestAnimationFrame(() => {
      frame2 = requestAnimationFrame(() => resolve(true));
    });
    return () => {
      cancelled = true;
      cancelAnimationFrame(frame1);
      cancelAnimationFrame(frame2);
      if (retryTimer !== undefined) clearTimeout(retryTimer);
    };
  });

  // Close cleanly if navigation leaves the chat screen while the tour is active.
  createEffect(() => [active() !== null, view.route.kind] as const, ([isActive, routeKind]) => {
    if (isActive && routeKind !== "chat") closeTour(false);
  });

  // Track viewport resizes, scrolling, and target/card geometry while active.
  createEffect(() => {
    const current = active();
    if (!current) return null;
    return currentStep(current.tour).anchor;
  }, (anchor) => {
    if (!anchor) {
      setReady(false);
      return;
    }
    let raf = 0;
    const readyFrame = requestAnimationFrame(() => setReady(true));
    const sync = () => {
      const current = active();
      if (!current) return;
      const measured = measureAll();
      setMeasurement(measured);
      if (cardRef) {
        const h = cardRef.getBoundingClientRect().height;
        if (h > 0) setCardHeight(h);
      }
      const next = syncVisibleStep(current.tour, measured.present);
      if (!next) {
        closeTour(false);
      } else if (next.index !== current.tour.index) {
        setSession({ phase: "active", tour: next, markOnClose: current.markOnClose });
      }
    };
    const schedule = () => {
      if (raf) return;
      raf = requestAnimationFrame(() => {
        raf = 0;
        sync();
      });
    };

    window.addEventListener("resize", schedule, { passive: true });
    window.addEventListener("scroll", schedule, { passive: true, capture: true });
    let observer: ResizeObserver | undefined;
    if (typeof ResizeObserver !== "undefined") {
      observer = new ResizeObserver(schedule);
      observer.observe(document.documentElement);
      const targetEl = measurement().targets[anchor]?.element;
      if (targetEl) observer.observe(targetEl);
      if (cardRef) observer.observe(cardRef);
    }
    schedule();
    return () => {
      cancelAnimationFrame(readyFrame);
      if (raf) cancelAnimationFrame(raf);
      window.removeEventListener("resize", schedule);
      window.removeEventListener("scroll", schedule, true);
      observer?.disconnect();
    };
  });

  const goNext = () => {
    const current = active();
    if (!current) return;
    const measured = measureAll();
    setMeasurement(measured);
    const next = nextStep(current.tour, measured.present);
    if (!next) {
      closeTour(current.markOnClose);
    } else {
      setSession({ phase: "active", tour: next, markOnClose: current.markOnClose });
    }
  };

  const goBack = () => {
    const current = active();
    if (!current) return;
    const measured = measureAll();
    setMeasurement(measured);
    const prev = prevStep(current.tour, measured.present);
    if (prev.index !== current.tour.index) {
      setSession({ phase: "active", tour: prev, markOnClose: current.markOnClose });
    }
  };

  const skip = () => {
    const current = active();
    if (!current) return;
    closeTour(current.markOnClose);
  };

  const restoreFocus = () => {
    if (!previousFocus) return;
    const restore = previousFocus;
    previousFocus = null;
    const currentFocus = document.activeElement;
    const lost = !currentFocus || currentFocus === document.body || !!layerRef?.contains(currentFocus);
    if (lost && restore.isConnected) restore.focus({ preventScroll: true });
  };

  // Focus enters the tour card when it opens and returns to the previous element afterwards.
  createEffect(() => active() !== null, (open) => {
    if (open) {
      previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      queueMicrotask(() => cardRef?.focus({ preventScroll: true }));
    } else {
      restoreFocus();
    }
  }, { defer: true });
  onCleanup(restoreFocus);

  // Keep focus inside the card when Back or Skip tour unmounts on step changes.
  createEffect(() => active()?.tour.index ?? -1, (stepIndex) => {
    if (stepIndex < 0) return;
    queueMicrotask(() => {
      if (cardRef && !cardRef.contains(document.activeElement)) {
        cardRef.focus({ preventScroll: true });
      }
      if (cardRef) {
        const h = cardRef.getBoundingClientRect().height;
        if (h > 0) setCardHeight(h);
      }
    });
  });

  // Keyboard navigation while open: Escape skips, Left/Right move, Tab stays inside the card.
  createEffect(() => active() !== null, (open) => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        skip();
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        event.stopPropagation();
        goNext();
      } else if (event.key === "ArrowLeft") {
        event.preventDefault();
        event.stopPropagation();
        goBack();
      } else if (event.key === "Enter" && event.target === cardRef) {
        event.preventDefault();
        event.stopPropagation();
        goNext();
      } else if (event.key === "Tab" && cardRef) {
        trapTab(cardRef, event);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  });

  const viewModel = createMemo(() => {
    const current = active();
    if (!current) return null;
    const step = currentStep(current.tour);
    const measured = measurement();
    const target = measured.targets[step.anchor];
    const hole = target ? computeHole(target.rect, measured.viewport) : null;
    const card = placeCard(hole, measured.viewport, { width: CARD_WIDTH, height: cardHeight() });
    const progress = tourProgress(current.tour, measured.present);
    return { step, hole, card, progress, viewport: measured.viewport };
  });

  return (
    <Show when={viewModel()}>
      {vm => {
        const dotIndices = () => Array.from({ length: vm().progress.count }, (_, i) => i);
        return (
          <Portal>
            <div ref={layerRef} class="tour-layer" data-ready={ready() ? "true" : undefined}>
              <Show
                when={vm().hole}
                fallback={
                  <div class="tour-shade" style={{ left: "0px", top: "0px", width: "100vw", height: "100vh" }} />
                }
              >
                {hole => {
                  const vw = () => vm().viewport.width;
                  const vh = () => vm().viewport.height;
                  return (
                    <>
                      <div class="tour-shade" style={{ left: "0px", top: "0px", width: `${vw()}px`, height: `${Math.max(0, hole().y)}px` }} />
                      <div class="tour-shade" style={{ left: "0px", top: `${hole().y + hole().height}px`, width: `${vw()}px`, height: `${Math.max(0, vh() - hole().y - hole().height)}px` }} />
                      <div class="tour-shade" style={{ left: "0px", top: `${hole().y}px`, width: `${Math.max(0, hole().x)}px`, height: `${hole().height}px` }} />
                      <div class="tour-shade" style={{ left: `${hole().x + hole().width}px`, top: `${hole().y}px`, width: `${Math.max(0, vw() - hole().x - hole().width)}px`, height: `${hole().height}px` }} />
                      <div
                        class="tour-halo"
                        aria-hidden="true"
                        style={{
                          left: `${hole().x - 3}px`,
                          top: `${hole().y - 3}px`,
                          width: `${hole().width + 6}px`,
                          height: `${hole().height + 6}px`,
                        }}
                      />
                      <div
                        class="tour-ring"
                        aria-hidden="true"
                        style={{
                          left: `${hole().x}px`,
                          top: `${hole().y}px`,
                          width: `${hole().width}px`,
                          height: `${hole().height}px`,
                        }}
                      />
                    </>
                  );
                }}
              </Show>
              <div
                ref={cardRef}
                class="tour-card"
                role="dialog"
                aria-modal="true"
                aria-label={`Tour: ${vm().step.title}`}
                aria-describedby="tour-step-body"
                tabindex={-1}
                style={{
                  left: `${vm().card.x}px`,
                  top: `${vm().card.y}px`,
                  width: `${vm().card.width}px`,
                }}
              >
                <div class="tour-head">
                  <span class="tour-count">{`${vm().progress.index + 1} of ${vm().progress.count}`}</span>
                  <button type="button" class="tour-close" aria-label="Skip the tour" onClick={skip}>
                    <Icon name="close" size={12} />
                  </button>
                </div>
                <h2 class="tour-title">{vm().step.title}</h2>
                <p id="tour-step-body" class="tour-body">{vm().step.body}</p>
                <div class="tour-foot">
                  <div class="tour-dots" aria-hidden="true">
                    <For each={dotIndices()}>
                      {i => <span class="tour-dot" data-active={i === vm().progress.index ? "true" : undefined} />}
                    </For>
                  </div>
                  <div class="tour-actions">
                    <Show when={!vm().progress.isLast}>
                      <button type="button" class="tour-btn" onClick={skip}>Skip tour</button>
                    </Show>
                    <Show when={vm().progress.hasBack}>
                      <button type="button" class="tour-btn" onClick={goBack}>Back</button>
                    </Show>
                    <button type="button" class="tour-btn" data-primary="true" onClick={goNext}>
                      {vm().progress.isLast ? "Done" : "Next"}
                    </button>
                  </div>
                </div>
              </div>
            </div>
          </Portal>
        );
      }}
    </Show>
  );
}
