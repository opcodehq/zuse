// Agent, model and effort picker: the toolbar's model pill and its popover.
// The popover mirrors crates/ui/src/pickers/model_menu.rs with crates/viewport/src/model_picker_style.rs (provider rail,
// search, grouped rows), plus the separate detail card from crates/ui/src/pickers/model_detail.rs.
import { navigate, setView, view } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { Spinner, toast } from "@/ui/primitives";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { Popover } from "@kobalte/core/popover";
import { Tooltip as KTooltip } from "@kobalte/core/tooltip";
import { type JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, onSettled, Show, untrack } from "solid-js";
import { BrandMark } from "./assets";
import { PreviewSlider } from "./PreviewSlider";
import { pickerLabels, pickerLabelKey, setPickerLabel, ACCOUNT_OPTION, accountList, accountLabel, type ChatAccount, catalog, changeConfig, changeModelMemory, defaults, effortOption, fastModeValues, harnessList, modelList, offeredHarnesses, pinnedDefault, reasoningLabel, rememberHarness, resolve, resolveRow, revalidateCatalog, selectedChat, setCatalog, targetDeviceId, updateDefaults, type HarnessInfo, type Model, type ModelOption, type Resolved, } from "./catalog";
import { CLOUD_DEVICE, openCloud } from "./cloudCatalog";
import { isCreditModel } from "./cloudLaunch";
import { focusComposer } from "./drafts";
import { MAX_CANDIDATES } from "@/features/run-groups/model";
import { canCompare, comparedPicks, flipPick, groupPicks, isPicked, setComparing, settlePicks } from "@/features/run-groups/picks";

const mac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));
const CLAUDE = "claude-code";
const PROXY = "cliproxyapi";
/** CLIProxyAPI is one more way to run Claude Code's models, so the picker names it under Claude Code. */
export const PROXY_ENTRY_NAME = "Claude Code · CLIProxyAPI";
export const ADD_PROXY_LABEL = "Claude Code · Add CLIProxyAPI address";
const harnessName = (h: HarnessInfo) => (h.id === PROXY ? PROXY_ENTRY_NAME : h.name || h.id);
/** Settings → Providers on `device`, opened at Claude Code's CLIProxyAPI. */
export const openProxySettings = (device?: string | null) => navigate({ kind: "settings", section: "providers", device: device ?? undefined, focus: PROXY });
const accountName = (account: ChatAccount) => account.displayName?.trim() || account.email?.split("@")[0] || account.organization || "Account";
const savedLabel = (key: string) => {const labels=pickerLabels(targetDeviceId());return labels?.status === "ready" ? labels.value[key] : undefined;};
// Labels are words now ("Work"); a rail badge fits their first letters.
const badgeText = (label: string) => [...label].length <= 2 ? label : label.split(/[\s._-]+/).filter(Boolean).slice(0, 2).map(part => [...part][0]!.toUpperCase()).join("");
const accountBadge = (account: ChatAccount) => { const saved = savedLabel(pickerLabelKey(account.harness,account.id)); return saved ? badgeText(saved) : accountName(account).split(/[\s._-]+/).filter(Boolean).slice(0, 2).map(part => part[0]!.toUpperCase()).join(""); };
interface ProviderChoice { key: string; harness: HarnessInfo; account?: ChatAccount; name: string }
const choiceKey = (harness: string, account?: ChatAccount) => account ? `${harness}|${account.id}` : harness;
const rowKey = (row: Row) => choiceKey(row.harness.id, row.account);

/** One model row; `selectedOnly` is the chat's model when the fresh catalog no longer lists it. */
interface Row { account?: ChatAccount; harness: HarnessInfo; model: Model; selectedOnly?: boolean; favoriteSection?: boolean }

const [open, setOpen] = createSignal(false);
let focusModelSearch = () => {};
// A pick or Escape hands the caret back to the prompt; clicking elsewhere leaves focus there.
let returnFocus = false;
/** Open the picker from a shortcut, a slash command or the palette. */
export const openModelPicker = () => { returnFocus = false; setOpen(true); };

function apply(change: Parameters<typeof changeConfig>[0]) {
  changeConfig(change).catch((error) => toast(`Couldn't change chat settings: ${errorText(error)}`, "danger"));
}

/** The effort slider's stops: the reasoning ladder, else an option shaped like one, so every model with an effort gets the same slider. */
interface Effort { labels: string[]; selected: number; pick: (index: number) => void }
function effortOf(r: Resolved, change: typeof apply = apply): Effort | null {
  if (r.ladder.length) {
    const ladder = r.ladder;
    return {
      labels: ladder.map(reasoningLabel),
      selected: Math.max(0, r.reasoning ? ladder.indexOf(r.reasoning) : 0),
      pick: (index) => ladder[index] && ladder[index] !== r.reasoning && change({ reasoning: ladder[index] }),
    };
  }
  const option = r.model && effortOption(r.model);
  if (!option) return null;
  const current = r.options[option.id] ?? option.defaultChoice;
  const at = option.choices.findIndex((c) => c.id === current);
  const selected = at >= 0 ? at : Math.max(0, option.choices.findIndex((c) => c.id === option.defaultChoice));
  return {
    labels: option.choices.map((c) => c.label),
    selected,
    pick: (index) => {
      const choice = option.choices[index];
      if (choice && index !== selected) change({ option: { id: option.id, value: choice.id, isDefault: choice.id === option.defaultChoice } });
    },
  };
}

/** The model's fast-mode option, its on/off values and whether it is on. */
function fastOf(r: Resolved, change: typeof apply = apply) {
  const option = r.model?.options?.find((o) => fastModeValues(o));
  const values = option && fastModeValues(option);
  if (!option || !values) return null;
  const on = (r.options[option.id] ?? option.defaultChoice) === values.on;
  return { option, on, flip: () => change({ option: { id: option.id, value: on ? values.off : values.on, isDefault: (on ? values.off : values.on) === option.defaultChoice } }) };
}

/** Alt+T: step through the selected model's effort, wrapping back to the lowest. */
export function cycleReasoning() {
  const effort = effortOf(resolve());
  if (!effort || effort.labels.length < 2) return;
  effort.pick((effort.selected + 1) % effort.labels.length);
}

/** Alt+O: flip the model's fast-mode option, when it has one. */
export function toggleFastMode() {
  fastOf(resolve())?.flip();
}

export function ModelPill() {
  const r = createMemo(resolve);
  const selectedAccount = () => {
    const list = accountList(targetDeviceId());
    const id = r().options[ACCOUNT_OPTION];
    const account = list.status === "ready" ? list.value.find(a => a.harness === r().harness && (id ? a.id === id : a.active)) : undefined;
    return account;
  };
  const selectedAccountLabel = () => selectedAccount() ? accountLabel(selectedAccount()!) : r().options[ACCOUNT_OPTION] ? "Account unavailable" : undefined;
  const fast = () => !!fastOf(r())?.on;
  // Several picks read as their number; each model's own settings show in the picker.
  const several = () => groupPicks()?.length;
  const label = () => several() ? `${several()} models` : r().modelLabel ?? r().harnessInfo?.name ?? (r().noAgents ? "No agents available" : undefined);
  // The label and reasoning level are hidden on a narrow card, so the tooltip carries them.
  const summary = () => several() ? label() : [label(), r().reasoning && r().ladder.length ? reasoningLabel(r().reasoning!) : undefined, selectedAccountLabel()].filter(Boolean).join(" · ");
  return (
    <Popover open={open()} onOpenChange={next => { if (next) returnFocus = false; else settlePicks(); setOpen(next); }} placement="top-end" gutter={8}>
      <Popover.Trigger
        class="cmp-model"
        data-tour="agent"
        aria-label={label() ? several() ? `Models: ${label()}` : `Model: ${label()}${selectedAccountLabel() ? `, ${selectedAccountLabel()}` : ""}${r().reasoning ? `, ${reasoningLabel(r().reasoning!)} reasoning` : ""}` : "Choose a model"}
        title={`${summary() ? `${summary()} · ` : ""}Switch model (${mac ? "⌥P" : "Alt+P"})`}
      >
        <Show when={r().harness} fallback={<Show when={!r().noAgents}><Spinner label="Loading agents" /></Show>}>
          <span class="cmp-account-mark">
            <BrandMark harness={groupPicks()?.[0]?.harness ?? r().harness} size={12} />
            <Show when={!several() && selectedAccount()}>{account => <span class="cmp-account-badge">{accountBadge(account())}</span>}</Show>
          </span>
        </Show>
        <Show when={label()} fallback={<span class="cmp-ghost-bar skeleton" />}>
          <span class="cmp-model-label">{label()}</span>
        </Show>
        <Show when={!several() && fast()}>
          <Icon name="fast-tier-bold" size={12} label="Fast mode" />
        </Show>
        <Show when={!several() && r().reasoning && r().ladder.length}>
          <span class="cmp-model-suffix">{reasoningLabel(r().reasoning!)}</span>
        </Show>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          class="cmp-popover cmp-models"
          aria-label="Model picker"
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            focusModelSearch();
            // Untracked: this runs inside the focus scope's effect, which would remount on every catalog change.
            untrack(revalidateCatalog);
          }}
          onEscapeKeyDown={() => { returnFocus = true; settlePicks(); setOpen(false); requestAnimationFrame(focusComposer); }}
          onCloseAutoFocus={(event) => {
            if (!returnFocus) return;
            event.preventDefault();
            focusComposer();
          }}
        >
          <PickerBody close={() => setOpen(false)} />
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}

/** Explicit new-chat default, independent of the active chat and recent picks. */
const isDefaultModel = (harness: string, model: string) => view.preferences.defaultModel?.provider === harness && view.preferences.defaultModel?.model === model;
function makeDefault(row: Row) {
  setView(draft => { draft.preferences.defaultModel = pinnedDefault(row.harness.id, row.model.id, row.model.label); });
  const r = resolve();
  // On the new-chat canvas the current pick stays put while the default moves.
  if (!selectedChat() && r.harness) setCatalog(draft => { Object.assign(draft["draft"]!, { harness: r.harness, model: r.modelId }); });
  updateDefaults((d) => {
    rememberHarness(d, row.harness.id);
    d.models[row.harness.id] = { id: row.model.id, label: row.model.label };
  });
}

function PickerBody(props: { close: () => void }) {
  const r = createMemo(resolve);
  const device = () => targetDeviceId();
  const list = () => harnessList(device());
  const locked = () => r().locked;
  // The rail: agents on offer, plus the chat's own agent when it is installed but switched off. A locked chat keeps its own.
  const providers = createMemo(() => {
    const l = list();
    if (l.status !== "ready") return [];
    const offered = offeredHarnesses(l.value);
    const current = r().harness;
    const own = current && !offered.some((h) => h.id === current) ? l.value.find((h) => h.id === current && h.installed !== false) : undefined;
    const all = own ? [own, ...offered] : offered;
    const shown = locked() ? all.filter((h) => h.id === current) : all;
    // CLIProxyAPI sits right after Claude Code's own tabs.
    const proxy = shown.find((h) => h.id === PROXY);
    if (!proxy || !shown.some((h) => h.id === CLAUDE)) return shown;
    const rest = shown.filter((h) => h !== proxy);
    rest.splice(rest.findIndex((h) => h.id === CLAUDE) + 1, 0, proxy);
    return rest;
  });
  // A computer without a CLIProxyAPI yet offers its setup beside Claude Code (one that is set up but off stays hidden).
  const offersProxySetup = () => {
    const l = list();
    return l.status === "ready" && !openCloud && device() !== CLOUD_DEVICE && !locked() && providers().some((h) => h.id === CLAUDE) && !l.value.some((h) => h.id === PROXY);
  };
  const choices = createMemo<ProviderChoice[]>(() => {
    const accounts = accountList(device());
    return providers().flatMap(harness => {
      const saved = accounts.status === "ready" && (device() === CLOUD_DEVICE || ["codex", "claude-code"].includes(harness.id))
        ? accounts.value.filter(a => a.harness === harness.id && a.switchable !== false) : [];
      return saved.length ? saved.map(account => ({ key: choiceKey(harness.id, account), harness, account, name: `${harnessName(harness)} · ${accountName(account)}` }))
        : [{ key: harness.id, harness, name: harnessName(harness) }];
    });
  });
  const [scope, setScope] = createSignal<string | null | undefined>(undefined);
  const selectedScope = () => {
    if (scope() !== undefined) return scope();
    const own = choices().filter(choice => choice.harness.id === r().harness);
    if (own.length < 2) return null;
    return own.find(choice => choice.account?.id === r().options[ACCOUNT_OPTION])?.key
      ?? own.find(choice => choice.account?.active)?.key ?? own[0]?.key ?? null;
  };
  const [query, setQuery] = createSignal("");
  const [active, setActive] = createSignal(0);
  // The keyboard cursor only shows once the keyboard moves it; the pointer has its own hover wash.
  const [keyboard, setKeyboard] = createSignal(false);
  let search: HTMLInputElement | undefined;
  let listEl: HTMLDivElement | undefined;
  const needle = () => query().trim().toLowerCase();
  const grouped = () => selectedScope() === null && !needle();
  // All, unsearched, leads with the current agent; a tab shows one agent; a search spans the tab it runs on.
  const inScope = createMemo(() => {
    const list = choices().filter(choice => needle() || selectedScope() === null || choice.key === selectedScope());
    if (!grouped()) return list;
    return [...list.filter(choice => choice.harness.id === r().harness), ...list.filter(choice => choice.harness.id !== r().harness)];
  });
  const catalogs = createMemo(() => inScope().map(choice => ({ ...choice, models: modelList(device(), choice.harness.id) })));
  const rows = createMemo<Row[]>(() => {
    const q = needle();
    const match = (id: string, label: string) => !q || id.toLowerCase().includes(q) || label.toLowerCase().includes(q);
    const out: Row[] = [];
    for (const { harness, account, name, models } of catalogs()) {
      if (models.status !== "ready") continue;
      const accountMatches = !!q && (name.toLowerCase().includes(q) || !!account && accountLabel(account).toLowerCase().includes(q));
      for (const model of models.value) if (match(model.id, model.label) || accountMatches) out.push({ harness, account, model });
      const id = r().modelId;
      if (harness.id === r().harness && id && !models.value.some(m => m.id === id)) {
        const label = r().modelLabel ?? id;
        if (match(id, label) || accountMatches) out.push({ harness, account, model: { id, label }, selectedOnly: true });
      }
    }
    if (grouped()) return [...out.filter(row => defaults().favorites.includes(`${row.harness.id}|${row.model.id}`)).map(row => ({ ...row, favoriteSection: true })), ...out];
    return out;
  });
  const loading = () => list().status === "loading" || catalogs().some((c) => c.models.status === "loading");
  // A provider's failure belongs to its own tab, and to All while it is the current pick; All keeps listing the healthy ones.
  const failed = () => {
    const entry = catalogs().find((c) => c.models.status === "error" && (selectedScope() !== null || c.harness.id === r().harness));
    return entry && { harness: entry.harness, message: (entry.models as { message: string }).message };
  };
  const isSelected = (row: Row) => row.harness.id === r().harness && row.model.id === r().modelId && (row.account ? row.account.id === r().options[ACCOUNT_OPTION] || (!r().options[ACCOUNT_OPTION] && row.account.active) : !r().options[ACCOUNT_OPTION]);
  const comparing = () => !!comparedPicks();
  const pickOf = (row: Row) => ({ harness: row.harness.id, model: row.model.id, accountId: row.account?.id ?? (row.harness.id === r().harness ? r().options[ACCOUNT_OPTION] : undefined) });
  const chosen = (row: Row) => (comparing() ? isPicked(pickOf(row)) : isSelected(row));
  const full = () => (comparedPicks()?.length ?? 0) >= MAX_CANDIDATES;
  const label = () => {
    const n = rows().length;
    if (grouped()) return "MODELS";
    const choice = choices().find(choice => choice.key === selectedScope());
    if (!needle() && choice?.account) return choice.name;
    return `${n} ${selectedScope() === null ? (n === 1 ? "MATCH" : "MATCHES") : n === 1 ? "MODEL" : "MODELS"}`;
  };

  createEffect(rows, (list) => { void (setActive(Math.max(0, list.findIndex(isSelected)))); });
  createEffect(active, (index) => { void (keyboard() && listEl?.querySelector(`[data-index="${index}"]`)?.scrollIntoView({ block: "nearest" })); });
  focusModelSearch = () => search?.focus();
  queueMicrotask(() => search?.focus());

  const pick = (row: Row | undefined) => {
    if (!row || row.selectedOnly) return;
    if (comparing()) return flipPick(pickOf(row));
    if (locked() && row.harness.id !== r().harness) return;
    apply({ harness: row.harness.id, model: row.model.id, accountId: row.account?.id ?? (row.harness.id === r().harness ? r().options[ACCOUNT_OPTION] ?? null : null) });
    returnFocus = true;
    props.close();
    requestAnimationFrame(focusComposer);
  };
  const chooseScope = (next: string | null) => {
    setScope(next);
    setKeyboard(false);
    search?.focus();
  };

  const onKeyDown = (event: KeyboardEvent) => {
    const total = rows().length;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      setKeyboard(true);
      if (total) setActive((i) => (i + (event.key === "ArrowDown" ? 1 : -1) + total) % total);
    } else if (event.key === "Enter" && (event.target === search || event.target === document.body)) {
      event.preventDefault();
      pick(rows()[active()]);
    } else if ((mac ? event.metaKey : event.ctrlKey) && /^[1-9]$/.test(event.key)) {
      event.preventDefault();
      pick(rows()[Number(event.key) - 1]);
    }
  };

  // Catalog refreshes can replace the focused field while the popover is
  // opening. Keep keyboard actions with this picker during that brief gap.
  onSettled(() => {
    const recover = (event: KeyboardEvent) => {
      if (event.target !== document.body) return;
      if (event.key === "Escape") {
        returnFocus = true;
        props.close();
        requestAnimationFrame(focusComposer);
      } else {
        search?.focus();
        onKeyDown(event);
      }
    };
    window.addEventListener("keydown", recover);
    return () => window.removeEventListener("keydown", recover);
  });
  return (
    <div class="cmp-models-frame" onKeyDown={onKeyDown}>
      <div class="cmp-model-list-card"><Show
        when={list().status !== "error"}
        fallback={
          <div class="cmp-models-body">
            <RetryNote message={(list() as { message: string }).message} onRetry={() => harnessList(device(), true)} />
          </div>
        }
      >
        <Show when={list().status === "loading" || providers().length} fallback={<NoAgents close={props.close} />}>
          <div class="cmp-models-rail" role="tablist" aria-label="Agents" aria-orientation="vertical">
            <button type="button" role="tab" class="cmp-rail-tab" aria-label="All models" aria-selected={(selectedScope() === null) ? "true" : "false"} onClick={() => chooseScope(null)}>
              All
            </button>
            <For each={choices()}>
              {(choice, index) => (<>
                <EditableRailLabel enabled={device() !== CLOUD_DEVICE && !openCloud && (!!choice.account || choice.harness.id === PROXY)} labelKey={pickerLabelKey(choice.harness.id,choice.account?.id)} badge={choice.account ? accountBadge(choice.account) : savedLabel(choice.harness.id) ?? ""}>
                <button
                  type="button"
                  role="tab"
                  class="cmp-rail-tab"
                  aria-selected={(selectedScope() === choice.key) ? "true" : "false"}
                  aria-label={`${choice.name} models`}
                  title={choice.account ? `${choice.name} (${accountLabel(choice.account)})` : choice.name}
                  onClick={() => chooseScope(choice.key)}
                >
                  <BrandMark harness={choice.harness.id} size={16} />
                  <Show when={choice.account && choices().filter(other => other.harness.id === choice.harness.id).length > 1}>
                    <span class="cmp-account-badge">{accountBadge(choice.account!)}</span>
                  </Show>
                  <Show when={choice.harness.id === PROXY}>
                    <span class="cmp-proxy-badge" aria-hidden="true"><Show when={savedLabel(PROXY)} fallback={<Icon name="link" size={8} />}>{badgeText(savedLabel(PROXY) ?? "")}</Show></span>
                  </Show>
                </button>
                </EditableRailLabel>
                <Show when={offersProxySetup() && choice.harness.id === CLAUDE && choices()[index() + 1]?.harness.id !== CLAUDE}>
                  <button
                    type="button"
                    class="cmp-rail-tab cmp-add-proxy"
                    aria-label={ADD_PROXY_LABEL}
                    title={ADD_PROXY_LABEL}
                    onClick={() => { props.close(); openProxySettings(device()); }}
                  >
                    <BrandMark harness={CLAUDE} size={16} />
                    <span class="cmp-proxy-badge" aria-hidden="true">+</span>
                  </button>
                </Show>
              </>)}
            </For>
          </div>
          <div class="cmp-models-body">
            <div class="cmp-models-search">
              <label class="cmp-models-field">
                <Icon name="magnifer" size={14} />
                <input
                  ref={element => { search = element; queueMicrotask(() => element.focus()); }}
                  value={query()}
                  placeholder="Search models…"
                  aria-label="Search models"
                  aria-controls="cmp-model-list"
                  aria-activedescendant={rows().length ? `cmp-model-${active()}` : undefined}
                  onInput={(event) => {
                    setQuery(event.currentTarget.value);
                    // A query shows which row Enter will pick.
                    setKeyboard(!!event.currentTarget.value.trim());
                    queueMicrotask(() => search?.focus());
                  }}
                />
              </label>
            </div>
            <Show when={accountList(device()).status === "error"}>
              <RetryNote message="Couldn't load accounts for this device." onRetry={() => accountList(device(), true)} />
            </Show>
            <Show when={failed()}>
              {(f) => (
                <RetryNote message={catalogNotice(f().message)} onRetry={() => modelList(device(), f().harness.id, true)}>
                  <Show when={f().harness.id === PROXY}>
                    <button type="button" class="cmp-text-action" onClick={() => { props.close(); openProxySettings(device()); }}>Settings</button>
                  </Show>
                </RetryNote>
              )}
            </Show>
            <div class="cmp-models-list" id="cmp-model-list" role="listbox" aria-label="Models" aria-multiselectable={comparing() ? "true" : undefined} aria-busy={loading() ? "true" : "false"} ref={listEl}>
              <Show
                when={rows().length}
                fallback={<Show when={!failed()}><div class="cmp-models-note">{loading() ? "Checking available agents…" : "No models match your search."}</div></Show>}
              >
                <Show when={!grouped()}><div class="cmp-models-label" aria-hidden="true">{label()}</div></Show>
                <For each={rows()}>
                  {(row, index) => {
                    const first = () => grouped() && (index() === 0 || (rows()[index() - 1]!.favoriteSection !== row.favoriteSection || (!row.favoriteSection && rowKey(rows()[index() - 1]!) !== rowKey(row))));
                    const last = () => index() === rows().length - 1 || (grouped() && (rows()[index() + 1]!.favoriteSection !== row.favoriteSection || (!row.favoriteSection && rowKey(rows()[index() + 1]!) !== rowKey(row))));
                    const isDefault = () => isDefaultModel(row.harness.id, row.model.id);
                    return (
                      <>
                        <Show when={first()}>
                          <div class="cmp-models-group" role="presentation">
                            <div class="cmp-models-group-head">
                              {row.favoriteSection ? <Icon name="bookmark" size={14} /> : <BrandMark harness={row.harness.id} size={14} />}
                              <span class="cmp-models-group-name">{row.favoriteSection ? "Favorites" : row.account ? `${harnessName(row.harness)} · ${accountName(row.account)}` : harnessName(row.harness)}</span>

                            </div>
                          </div>
                        </Show>
                        <div
                          id={`cmp-model-${index()}`}
                          role="option"
                          class="cmp-model-row"
                          data-index={index()}
                          data-gap={last() ? (grouped() ? "group" : "end") : undefined}
                          aria-selected={(chosen(row)) ? "true" : "false"}
                          aria-disabled={row.selectedOnly || (full() && !chosen(row)) ? "true" : undefined}
                          data-active={(keyboard() && active() === index()) ? "true" : "false"}
                          title={row.selectedOnly ? "Selected in this chat; absent from the current model list" : undefined}
                          onMouseMove={() => {
                            setKeyboard(false);
                            setActive(index());
                          }}
                          onClick={() => pick(row)}
                        >
                          <span class="cmp-model-glyph"><BrandMark harness={row.harness.id} size={16} /></span>
                          <div class="cmp-model-text">
                            <span class="cmp-model-name">{row.model.label}</span>
                            <Show when={row.account && (needle() || row.favoriteSection)}><span class="cmp-row-account" title={accountLabel(row.account!)}>{accountBadge(row.account!)}</span></Show>

                          </div>
                          <Show when={row.harness.id === "zuse" && isCreditModel(row.model.id)}><span class="cmp-model-credits">Credits</span></Show>
                          <Show when={isDefault()}><span class="cmp-model-default">Default</span></Show>
                          <Show when={chosen(row)}>
                            <Icon name="check" size={14} class="cmp-model-check" />
                          </Show>
                          <Show when={index() < 9}>
                            <span class="cmp-kbd" aria-hidden="true">{index() + 1}</span>
                          </Show>
                        </div>
                      </>
                    );
                  }}
                </For>
              </Show>
            </div>
            <Show when={canCompare()}>
              <div class="cmp-compare-row">
                <button type="button" role="switch" class="cmp-setting-row cmp-compare" aria-label="Send to several models" aria-checked={comparing() ? "true" : "false"} disabled={!comparing() && !r().modelId} onClick={() => setComparing(!comparing())}>
                  <span class="cmp-setting-label">Send to several models</span>
                  <Show when={comparing()}><span class="cmp-setting-value">{comparedPicks()!.length} of {MAX_CANDIDATES}</span></Show>
                  <span class="toggle" data-on={comparing() ? "true" : "false"} aria-hidden="true" />
                </button>
              </div>
            </Show>
          </div>
        </Show>
      </Show>
      </div><Show when={rows()[active()]}>{row => <ModelDetail row={row()} selected={chosen(row())} />}</Show>
    </div>
  );
}

function catalogNotice(message: string) {
  return message.trim() ? `Couldn't load models: ${message}` : "Couldn't load models";
}

function RetryNote(props: { message: string; onRetry: () => void; children?: JSX.Element }) {
  return (
    <div class="cmp-models-retry" role="alert">
      <Icon name="alert-circle" size={14} />
      <span class="cmp-models-retry-text">{props.message}</span>
      {props.children}
      <button type="button" class="cmp-text-action" onClick={() => props.onRetry()}>Retry</button>
    </div>
  );
}

function NoAgents(props: { close: () => void }) {
  return (
    <div class="cmp-models-empty">
      <Icon name="terminal" size={20} />
      <strong>No agents available</strong>
      <span>Enable an installed agent in Settings → Providers, or install an agent CLI.</span>
      <button
        type="button"
        class="cmp-text-action"
        onClick={() => {
          props.close();
          navigate({ kind: "settings", section: "providers" });
        }}
      >
        Open settings
      </button>
    </div>
  );
}

/** A two-choice option that reads as a switch (on/off, true/false, fast, or a context size), as desktop's model_option_switch_values. */
function switchValues(option: ModelOption): { on: string; off: string } | null {
  if (option.choices.length !== 2) return null;
  const [a, b] = option.choices.map((c) => c.id) as [string, string];
  const has = (value: string) => [a, b].some((c) => c.toLowerCase() === value);
  const boolean = (has("on") && has("off")) || (has("true") && has("false"));
  if (!boolean && !has("fast") && !option.id.toLowerCase().includes("context")) return null;
  const enabled = (value: string) => ["on", "true", "fast"].includes(value.toLowerCase());
  const size = (value: string) => {
    const match = /^([\d.]+)([km])$/i.exec(value);
    return match ? Number(match[1]) * (match[2]!.toLowerCase() === "m" ? 1e6 : 1e3) : NaN;
  };
  return enabled(a) || (!enabled(b) && size(a) > size(b)) ? { on: a, off: b } : { on: b, off: a };
}

interface Group {
  option: ModelOption;
  selected: string;
  choices: { id: string; label: string; isDefault: boolean }[];
  toggle: { on: string; off: string } | null;
}

/** The selected model's other settings; effort and fast mode have their own controls in the footer. */
function Settings(props: { resolved: Resolved; change: typeof apply }) {
  const r = () => props.resolved;
  const groups = createMemo<Group[]>(() => {
    const model = r().model;
    if (!model) return [];
    const effort = !r().ladder.length ? effortOption(model)?.id : undefined;
    const fast = model.options?.find((o) => fastModeValues(o))?.id;
    return (model.options ?? [])
      .filter((option) => option.choices.length && option.id !== effort && option.id !== fast && option.id !== contextOf(model, r().options)?.option.id)
      .map((option) => ({
        option,
        selected: r().options[option.id] ?? option.defaultChoice,
        choices: option.choices.map((c) => ({ id: c.id, label: c.label, isDefault: c.id === option.defaultChoice })),
        toggle: switchValues(option),
      }));
  });
  const saving = () => !!selectedChat() && !!catalog.saving[selectedChat()!.id];
  const choose = (group: Group, value: string) => props.change({ option: { id: group.option.id, value, isDefault: value === group.option.defaultChoice } });
  const valueLabel = (group: Group) => group.choices.find((c) => c.id === group.selected)?.label ?? "Agent default";
  return (
    <Show when={groups().length}>
      <div class="cmp-models-tray" aria-busy={(saving()) ? "true" : "false"}>
        {/* By position, so a revalidated catalog updates rows in place instead of remounting an open menu. */}
        <For keyed={false} each={groups()}>
          {(group) => (
            <Show
              when={group().toggle}
              fallback={
                <DropdownMenu placement="right-end" gutter={8} modal={false}>
                  <DropdownMenu.Trigger class="cmp-setting-row" aria-label={`${group().option.label}: ${valueLabel(group())}`}>
                    <span class="cmp-setting-label">{group().option.label}</span>
                    <span class="cmp-setting-value">{valueLabel(group())}</span>
                    <Icon name="alt-arrow-right" size={12} class="cmp-setting-chevron" />
                  </DropdownMenu.Trigger>
                  <DropdownMenu.Portal>
                    <DropdownMenu.Content class="cmp-popover cmp-menu cmp-setting-menu">
                      <DropdownMenu.RadioGroup value={group().selected} onChange={(value) => choose(group(), value)}>
                        <For each={group().choices}>
                          {(choice) => (
                            <DropdownMenu.RadioItem value={choice.id} class="cmp-menu-row cmp-setting-choice" closeOnSelect>
                              <span class="cmp-setting-label">{choice.label}</span>
                              <Show when={choice.isDefault}><span class="cmp-setting-default">Default</span></Show>
                              <span class="cmp-menu-check">
                                <DropdownMenu.ItemIndicator><Icon name="check" size={14} /></DropdownMenu.ItemIndicator>
                              </span>
                            </DropdownMenu.RadioItem>
                          )}
                        </For>
                      </DropdownMenu.RadioGroup>
                    </DropdownMenu.Content>
                  </DropdownMenu.Portal>
                </DropdownMenu>
              }
            >
              {(values) => (
                <button
                  type="button"
                  role="switch"
                  class="cmp-setting-row"
                  aria-label={group().option.label}
                  aria-checked={(group().selected === values().on) ? "true" : "false"}
                  onClick={() => choose(group(), group().selected === values().on ? values().off : values().on)}
                >
                  <span class="cmp-setting-label">{group().option.label}</span>
                  <span class="cmp-setting-value">{valueLabel(group())}</span>
                  <span class="toggle" data-on={(group().selected === values().on) ? "true" : "false"} aria-hidden="true" />
                </button>
              )}
            </Show>
          )}
        </For>
      </div>
    </Show>
  );
}

/** Desktop's text tooltip, with line breaks kept. */
function Tip(props: { content: string; children: JSX.Element }) {
  return (
    <KTooltip openDelay={400} gutter={6} placement="top">
      <KTooltip.Trigger as="div" class="cmp-tip-anchor">{props.children}</KTooltip.Trigger>
      <KTooltip.Portal>
        <KTooltip.Content class="tooltip cmp-tip">{props.content}</KTooltip.Content>
      </KTooltip.Portal>
    </KTooltip>
  );
}

/** Desktop model_detail.rs: one compact card follows the hovered or keyboard row. */
function contextOf(model: Model, options: Record<string,string>) {
  for (const option of model.options ?? []) {
    if (!option.id.toLowerCase().includes("context")) continue;
    const values = switchValues(option);
    if (!values) continue;
    const count = (value: string) => { const match = /^([\d.]+)([km])$/i.exec(value); return match ? Number(match[1]) * (match[2]!.toLowerCase() === "m" ? 1e6 : 1e3) : 0; };
    if (count(values.on) < 1e6 || count(values.off) >= 1e6) continue;
    return {option, ...values, selected: options[option.id] ?? option.defaultChoice};
  }
  return null;
}
function ModelDetail(props: { row: Row; selected: boolean }) {
  const resolved = createMemo<Resolved>(() => resolveRow(props.row.harness, props.row.model, props.row.account?.id));
  const change: typeof apply = value => {
    if (!props.selected) return;
    const current = resolve();
    if (current.harness === props.row.harness.id && current.modelId === props.row.model.id) apply(value);
    else changeModelMemory(props.row.harness.id, props.row.model.id, value);
  };
  const effort = createMemo(() => effortOf(resolved(), change));
  const fast = createMemo(() => fastOf(resolved(), change));
  const context = createMemo(() => contextOf(props.row.model,resolved().options));
  const favorite = () => defaults().favorites.includes(`${props.row.harness.id}|${props.row.model.id}`);
  const toggleFavorite = () => { const key=`${props.row.harness.id}|${props.row.model.id}`; updateDefaults(draft => { draft.favorites = draft.favorites.includes(key) ? draft.favorites.filter(item=>item!==key) : [...draft.favorites,key]; }); };
  const toggleDefault = () => {
    if (!isDefaultModel(props.row.harness.id,props.row.model.id)) return makeDefault(props.row);
    const current = resolve();
    if (!selectedChat()) setCatalog(draft => { Object.assign(draft.draft,{harness:current.harness,model:current.modelId}); });
    setView(draft => { draft.preferences.defaultModel=null; });
    const harness = props.row.harness.id;
    updateDefaults(draft => { delete draft.harness; delete draft.models[harness]; });
  };
  return <aside class="cmp-model-detail" aria-label="Model details">
    <header class="cmp-detail-header"><BrandMark harness={props.row.harness.id} size={16} /><strong>{props.row.model.label}</strong><span title={props.row.account ? accountLabel(props.row.account) : undefined}>{props.row.account ? accountName(props.row.account) : harnessName(props.row.harness)}</span></header>
    <div class="cmp-detail-body">
      <Show when={!props.selected}><p class="cmp-detail-reasoning">Select this model to change its settings.</p></Show>
      <Show when={props.selected && effort()}>{e => <><div class="cmp-detail-reasoning"><span>Reasoning</span></div><PreviewSlider labels={e().labels} selected={e().selected} onChange={i=>e().pick(i)} /></>}</Show>
      <Show when={props.selected && fast()}>{f => <button type="button" class="cmp-fast-switch" role="switch" aria-label="Fast mode" aria-checked={f().on ? "true" : "false"} onClick={()=>f().flip()}>
        <span>Fast mode</span><span class="toggle" data-on={f().on ? "true" : "false"} aria-hidden="true" />
      </button>}</Show>
      <div class="cmp-detail-controls">
        <Tip content={isDefaultModel(props.row.harness.id,props.row.model.id) ? "Default model · New chats start here" : "Set as default"}><button type="button" class="cmp-detail-default" aria-label="Default model" aria-pressed={isDefaultModel(props.row.harness.id,props.row.model.id)?"true":"false"} onClick={toggleDefault}><Icon name="flag" size={14} /><span>{isDefaultModel(props.row.harness.id,props.row.model.id) ? "Default model" : "Use as default"}</span></button></Tip>
        <Show when={props.selected && context()}>{c => <div class="cmp-detail-context" role="radiogroup" aria-label="Context window" onKeyDown={event => { const value = ({ArrowLeft:c().off,ArrowRight:c().on,Home:c().off,End:c().on} as Record<string,string>)[event.key]; if (value) { event.preventDefault(); event.stopPropagation(); change({option:{id:c().option.id,value,isDefault:value===c().option.defaultChoice}}); } }}><For each={[c().off,c().on]}>{value=><button type="button" role="radio" aria-checked={c().selected===value?"true":"false"} onClick={()=>change({option:{id:c().option.id,value,isDefault:value===c().option.defaultChoice}})}>{c().option.choices.find(choice=>choice.id===value)?.label ?? value.toUpperCase()}</button>}</For></div>}</Show>
      </div>
      <Show when={props.selected}><Settings resolved={resolved()} change={change} /></Show>
      <button type="button" class="cmp-favorite-action" aria-label="Favorite" aria-pressed={favorite()?"true":"false"} onClick={toggleFavorite}><Icon name="bookmark" size={16}/><span>{favorite()?"Favorited":"Favorite"}</span></button>
    </div>
  </aside>;
}

function EditableRailLabel(props: {enabled: boolean; labelKey: string; badge: string; children: JSX.Element}) {
  const [editing,setEditing] = createSignal(false);
  const [label,setLabel] = createSignal("");
  const [error,setError] = createSignal("");
  const [saving,setSaving] = createSignal(false);
  let anchor!: HTMLDivElement;
  const edit = () => {if(!props.enabled) return;setLabel(props.badge);setError("");setEditing(true);};
  const save = async () => {
    if(saving()) return;
    setSaving(true);setError("");
    try {await setPickerLabel(props.labelKey,label());setEditing(false);}
    catch(error) {setError(errorText(error));}
    finally {setSaving(false);}
  };
  return <Popover open={editing()} onOpenChange={setEditing} placement="right-start" gutter={8} modal={false}>
    <Popover.Anchor ref={anchor} class="cmp-rail-label-anchor"
      onContextMenu={(e: MouseEvent)=>{e.preventDefault();edit();}}
      onKeyDown={(e: KeyboardEvent)=>{if(e.key === "F2"){e.preventDefault();e.stopPropagation();edit();}}}>{props.children}</Popover.Anchor>
    <Popover.Portal><Popover.Content class="cmp-popover cmp-account-label-popup" aria-label="Edit account label" onCloseAutoFocus={e=>{e.preventDefault();anchor?.querySelector('button')?.focus();}}>
      <form class="cmp-account-editor" onSubmit={e=>{e.preventDefault();void save();}} onKeyDown={e=>e.stopPropagation()}>
        <label>Account label<input ref={element=>queueMicrotask(()=>element.focus())} aria-label="Account label" value={label()} onInput={e=>setLabel(e.currentTarget.value)} placeholder="Work, Personal…" /></label>
        <Show when={error()}><p role="alert">{error()}</p></Show>
        <div><button type="submit" disabled={saving()}>Save</button><button type="button" onClick={()=>setEditing(false)}>Cancel</button></div>
      </form>
    </Popover.Content></Popover.Portal>
  </Popover>;
}
