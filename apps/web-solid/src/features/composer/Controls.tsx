// Toolbar controls: add menu, agent access, plan chip, plugins, context usage, and the send/stop key.
import { state } from "@/core/store";
import { navigate } from "@/core/view";
import { t } from "@/features/settings/i18n";
import { Icon } from "@/ui/Icon";
import { toast } from "@/ui/primitives";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { Popover } from "@kobalte/core/popover";
import { createMemo, createSignal, For, Show } from "solid-js";
import { Glyph } from "./assets";
import { automaticReviewSupported, catalog, changeConfig, fixedSettings, planAvailable, resolve, SANDBOXES, selectedChat, type Sandbox } from "./catalog";
import { cloudTarget, openCloud } from "./cloudCatalog";
import { focusComposer } from "./drafts";

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));
const apply = (change: Parameters<typeof changeConfig>[0]) =>
  changeConfig(change).catch((error) => toast(`Couldn't change chat settings: ${errorText(error)}`, "danger"));

// Menus that changed a setting hand the caret back to the prompt when they close.
let picked = false;
const markPicked = () => (picked = true);
const closeFocus = (event: Event) => {
  if (!picked) return;
  picked = false;
  event.preventDefault();
  // Focus may already be in a picker the user opened since; leave it there.
  const active = document.activeElement;
  const menu = event.currentTarget instanceof Element ? event.currentTarget : null;
  if (active && active !== document.body && !menu?.contains(active) && !active.closest(".cmp-card")) return;
  focusComposer();
};

/** crates/protocol/src/presentation.rs access_details. */
export const ACCESS: Record<Sandbox, { label: string; description: string; icon: string }> = {
  "workspace-write": { label: "Ask for approval", description: "Asks before restricted actions.", icon: "access-ask" },
  auto: { label: "Approve for me", description: "Reviews actions, asks when needed.", icon: "access-auto" },
  "danger-full-access": { label: "Full access", description: "Runs actions without approval.", icon: "access-full" },
};

export function AddMenu(props: { onAttach: () => void; disabled?: boolean }) {
  const r = createMemo(resolve);
  const planOk = () => planAvailable(r().harness);
  return (
    <DropdownMenu placement="top-start" gutter={8} modal={false}>
      <DropdownMenu.Trigger class="cmp-key" aria-label="Add to message" title="Add to message" disabled={props.disabled}>
        <Icon name="plus" size={14} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="cmp-popover cmp-menu" style={{ width: "260px" }} onCloseAutoFocus={closeFocus}>
          <DropdownMenu.Item class="cmp-menu-row" data-tall="true" onSelect={() => props.onAttach()}>
            <Icon name="plus" size={15} style={{ color: "var(--text-muted)" }} />
            <span class="cmp-menu-text"><span class="cmp-menu-title">Attach images or files</span></span>
            <span class="cmp-menu-check" />
          </DropdownMenu.Item>
          <DropdownMenu.CheckboxItem
            class="cmp-menu-row"
            data-tall="true"
            closeOnSelect
            checked={r().plan}
            disabled={!r().plan && !planOk()}
            onSelect={markPicked}
            onChange={(checked) => apply({ plan: checked })}
          >
            <Glyph name="access-read-only" size={15} style={{ color: "var(--text-muted)" }} />
            <span class="cmp-menu-text">
              <span class="cmp-menu-title">Plan mode</span>
              <span class="cmp-menu-desc">{planOk() || r().plan ? "Inspects and proposes without changing files." : openCloud || cloudTarget() ? "Not available in cloud chats" : "Not available for this agent"}</span>
            </span>
            <span class="cmp-menu-check">
              <DropdownMenu.ItemIndicator><Icon name="check" size={14} /></DropdownMenu.ItemIndicator>
            </span>
          </DropdownMenu.CheckboxItem>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

export function PlanChip() {
  return (
    <Show when={resolve().plan}>
      <button
        type="button"
        class="cmp-chip"
        data-tone="accent"
        aria-label="Exit plan mode"
        title="Exit plan mode"
        onClick={() => {
          apply({ plan: false });
          focusComposer();
        }}
      >
        <Glyph name="access-read-only" size={14} />
        <span class="cmp-chip-text">Plan</span>
      </button>
    </Show>
  );
}

export function AccessPicker() {
  const r = createMemo(resolve);
  const saving = () => !!selectedChat() && !!catalog.saving[selectedChat()!.id];
  const details = () => ACCESS[r().sandbox];
  const fixed = () => fixedSettings().includes("access");
  const unavailable = (level: Sandbox) => (level === "auto" && !automaticReviewSupported(r().harness) ? "Not available for this agent" : null);
  return (
    <DropdownMenu placement="top-start" gutter={8} modal={false}>
      <DropdownMenu.Trigger
        class="cmp-key"
        data-tone={r().sandbox === "danger-full-access" ? "warning" : r().sandbox === "auto" ? "accent" : undefined}
        aria-label={`Permission mode: ${details().label}`}
        title={saving() ? "Saving…" : fixed() ? `${details().label} (set for this Intern)` : details().label}
        disabled={saving() || fixed()}
      >
        <Glyph name={details().icon} size={15} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="cmp-popover cmp-menu" style={{ width: "260px" }} onCloseAutoFocus={closeFocus}>
          <DropdownMenu.Group>
            <DropdownMenu.GroupLabel class="cmp-menu-heading">Agent access</DropdownMenu.GroupLabel>
            <DropdownMenu.RadioGroup value={r().sandbox} onChange={(value) => apply({ sandbox: value as Sandbox })}>
              <For each={SANDBOXES}>
                {(level) => (
                  <DropdownMenu.RadioItem value={level} class="cmp-menu-row" data-tall="true" closeOnSelect disabled={!!unavailable(level)} onSelect={markPicked}>
                    <Glyph name={ACCESS[level].icon} size={16} style={{ color: r().sandbox === level ? "var(--text)" : "var(--text-muted)" }} />
                    <span class="cmp-menu-text">
                      <span class="cmp-menu-title">{ACCESS[level].label}</span>
                      <span class="cmp-menu-desc">{unavailable(level) ?? ACCESS[level].description}</span>
                    </span>
                    <span class="cmp-menu-check">
                      <DropdownMenu.ItemIndicator><Icon name="check" size={14} /></DropdownMenu.ItemIndicator>
                    </span>
                  </DropdownMenu.RadioItem>
                )}
              </For>
            </DropdownMenu.RadioGroup>
          </DropdownMenu.Group>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

export function PluginsButton() {
  return (
    <button type="button" class="cmp-key" aria-label="Plugins" title="Plugins" onClick={() => navigate({ kind: "plugins" })}>
      <Icon name="settings-plugins" size={14} />
    </button>
  );
}

/** Compact token counts: 999, 241.4K, 1M, 1.2M. */
export function formatTokens(count: number) {
  const compact = (value: number, suffix: string) => {
    const rounded = Math.round(value * 10) / 10;
    return `${Number.isInteger(rounded) ? rounded.toFixed(0) : rounded.toFixed(1)}${suffix}`;
  };
  if (count < 1000) return String(count);
  if (count < 999_950) return compact(count / 1000, "K");
  return compact(count / 1_000_000, "M");
}

const contextUsage = () => state.transcript?.contextUsage as { tokens?: number | null; used?: number | null; window?: number | null } | null | undefined;

/** The selected chat's context occupancy as reported by the host. */
export function contextReading() {
  const usage = contextUsage();
  const window = usage?.window;
  if (!usage || !window || window <= 0) return null;
  const tokens = usage.tokens ?? usage.used ?? null;
  if (tokens === null || tokens === undefined) return { header: formatTokens(window), fraction: null, available: null };
  return {
    header: `${formatTokens(tokens)} / ${formatTokens(window)}`,
    fraction: Math.min(1, Math.max(0, tokens / window)),
    available: formatTokens(Math.max(0, window - tokens)),
  };
}

interface CompactOffer {
  blocked: boolean;
  run: () => void;
}

/** How full the chat is. With `compact`, a long chat that Claude no longer has cached: its card offers to compact it. */
export function ContextRing(props: { compact?: CompactOffer | undefined }) {
  const reading = createMemo(contextReading);
  const [open, setOpen] = createSignal(false);
  const fraction = () => reading()?.fraction ?? null;
  const high = () => (fraction() ?? 0) >= 0.9;
  const C = 2 * Math.PI * 5.5;
  return (
    <Show when={reading() || props.compact}>
      <Popover open={open()} onOpenChange={setOpen} placement="top-end" gutter={8}>
        <Popover.Trigger
          class={props.compact ? "cmp-model cmp-compact cmp-ring" : "cmp-key cmp-ring"}
          data-high={high() ? "true" : "false"}
          aria-label={props.compact ? undefined : `Context: ${reading()?.header}${fraction() !== null ? `, ${Math.round(fraction()! * 100)}% used` : ""}`}
        >
          <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
            <circle cx="7" cy="7" r="5.5" fill="none" stroke-width="2" class="cmp-ring-track" />
            <circle
              cx="7"
              cy="7"
              r="5.5"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-dasharray={`${C * (fraction() ?? 0)} ${C}`}
              transform="rotate(-90 7 7)"
            />
          </svg>
          <Show when={props.compact}>
            <span class="cmp-compact-label">{t("native-compact_offer", "Compact")}</span>
            <Show when={contextUsage()?.tokens}>{(count) => <span class="cmp-model-suffix">{formatTokens(count())}</span>}</Show>
          </Show>
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Content class="cmp-popover cmp-usage-card" data-compact={props.compact ? "true" : undefined}>
            <Show when={reading()}>
              {(r) => (
                <>
                  <div class="cmp-usage-head">
                    <span class="cmp-usage-title">Context</span>
                    <span class="cmp-usage-value">{r().header}</span>
                  </div>
                  <Show when={r().fraction !== null}>
                    <div class="cmp-meter" data-high={high() ? "true" : "false"} role="meter" aria-label="Window used" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(r().fraction! * 100)}>
                      <span style={{ width: `${r().fraction! * 100}%` }} />
                    </div>
                    <div class="cmp-usage-head">
                      <span>Window used</span>
                      <span class="cmp-usage-value">{Math.round(r().fraction! * 100)}%</span>
                    </div>
                    <div class="cmp-usage-head">
                      <span>Available</span>
                      <span class="cmp-usage-value">{r().available}</span>
                    </div>
                  </Show>
                </>
              )}
            </Show>
            <Show when={props.compact}>
              {(offer) => (
                <div class="cmp-compact-ask">
                  <span class="cmp-usage-title">{t("native-compact_confirm", "Compact this chat?")}</span>
                  <p>{t("native-compact_confirm_detail", "Claude no longer has it cached, so your next message would read all of it again. Compacting keeps a summary instead, and uses some of your plan. Your messages stay here.")}</p>
                  <button type="button" class="btn" data-variant="primary" data-size="sm" disabled={offer().blocked} onClick={() => (setOpen(false), offer().run())}>
                    {t("native-compact_offer", "Compact")}
                  </button>
                </div>
              )}
            </Show>
          </Popover.Content>
        </Popover.Portal>
      </Popover>
    </Show>
  );
}

export type SendMode = "send" | "queue" | "stop";

export function SendKey(props: { mode: SendMode; blocked: boolean; empty: boolean; stopping: boolean; onSend: () => void; onStop: () => void; label: string }) {
  return (
    <Show
      when={props.mode !== "stop"}
      fallback={
        <button
          type="button"
          class="cmp-stop"
          aria-label="Stop"
          title="Stop"
          disabled={props.stopping}
          onClick={() => props.onStop()}
        >
          <span class="cmp-stop-square" />
        </button>
      }
    >
      <button
        type="button"
        class="cmp-send"
        aria-label={props.label}
        title={props.label}
        aria-disabled={(props.blocked || props.empty) ? "true" : "false"}
        onClick={() => !props.blocked && props.onSend()}
      >
        <Icon name="arrow-up" size={14} />
      </button>
    </Show>
  );
}
