// The review loop's controls: the add-menu item, the composer chip and its menu, the reviewer picker, and the transcript row.
import { openChat } from "@/core/view";
import { state } from "@/core/store";
import { Glyph } from "@/features/composer/assets";
import { harnessList, modelList, offeredHarnesses, targetDeviceId } from "@/features/composer/catalog";
import { focusComposer } from "@/features/composer/drafts";
import { agentBrand, agentLabel, harnessIcon } from "@/features/transcript/model";
import { wireHarness } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { ModelSelect, type ModelChoice } from "@/ui/ModelSelect";
import { toast } from "@/ui/primitives";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { Popover } from "@kobalte/core/popover";
import { createMemo, createSignal, For, Show } from "solid-js";
import { canReview, chipLabel, MAX_ROUNDS, roundSummary, type Reviewer, type ReviewLoopSettings, type ReviewRound } from "./model";
import { reviewLoop, setReviewLoop, stopReview } from "./store";
import "./review-loop.css";

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));
const save = (change: Partial<ReviewLoopSettings>) =>
  setReviewLoop(change).catch(error => toast(`Couldn't change the review loop: ${errorText(error)}`, "danger"));

const [menuOpen, setMenuOpen] = createSignal(false);

/** Sits below Plan mode in the composer's add menu. Turning it on opens the chip's menu, where the reviewer is chosen. */
export function ReviewLoopItem() {
  const loop = createMemo(reviewLoop);
  return (
    <DropdownMenu.CheckboxItem
      class="cmp-menu-row"
      data-tall="true"
      closeOnSelect
      checked={loop().enabled}
      disabled={!loop().enabled && !!loop().unavailable}
      onChange={enabled => void save({ enabled }).then(() => enabled && setMenuOpen(reviewLoop().enabled))}
    >
      <Glyph name="git-compare" size={15} style={{ color: "var(--text-muted)" }} />
      <span class="cmp-menu-text">
        <span class="cmp-menu-title">Review loop</span>
        <span class="cmp-menu-desc">{(!loop().enabled && loop().unavailable) || "Another model reviews each change."}</span>
      </span>
      <span class="cmp-menu-check">
        <DropdownMenu.ItemIndicator><Icon name="check" size={14} /></DropdownMenu.ItemIndicator>
      </span>
    </DropdownMenu.CheckboxItem>
  );
}

/** Every agent on `device` that can review, with its models. */
export function ReviewerPicker(props: { device: string | null | undefined; value: Reviewer | undefined; automatic?: Reviewer; width?: number; onChange: (reviewer: Reviewer | undefined) => void }) {
  const options = createMemo<ModelChoice[]>(() => {
    const list = harnessList(props.device);
    const out: ModelChoice[] = [{ key: "", provider: "", providerLabel: "", label: props.automatic ? `Automatic (${agentLabel(props.automatic)})` : "Automatic" }];
    for (const agent of list.status === "ready" ? offeredHarnesses(list.value).filter(agent => canReview(agent.id) && wireHarness(agent.id) === agent.id) : []) {
      const models = modelList(props.device, agent.id);
      for (const model of models.status === "ready" ? models.value : []) out.push({ key: `${agent.id}|${model.id}`, provider: agent.id, providerLabel: agent.name || agent.id, label: model.label });
    }
    const chosen = props.value;
    // The saved choice stays visible while its list loads or no longer has it.
    if (chosen && !out.some(row => row.key === `${chosen.harness}|${chosen.model ?? ""}`))
      out.push({ key: `${chosen.harness}|${chosen.model ?? ""}`, provider: chosen.harness, providerLabel: agentLabel({ harness: chosen.harness }), label: agentLabel(chosen) });
    return out;
  });
  const pick = (key: string) => {
    const [harness, ...model] = key.split("|");
    props.onChange(harness ? { harness, model: model.join("|") || undefined } : undefined);
  };
  return <ModelSelect label="Reviewer" width={props.width} options={options()} value={props.value ? `${props.value.harness}|${props.value.model ?? ""}` : ""} onChange={pick} />;
}

/** One to five, as the composer's other small choices look. */
export function RoundsPicker(props: { value: number; onChange: (rounds: number) => void }) {
  const move = (event: KeyboardEvent) => {
    const step = event.key === "ArrowRight" || event.key === "ArrowUp" ? 1 : event.key === "ArrowLeft" || event.key === "ArrowDown" ? -1 : 0;
    const next = Math.min(MAX_ROUNDS, Math.max(1, props.value + step));
    if (!step) return;
    event.preventDefault();
    event.stopPropagation();
    (event.currentTarget as HTMLElement).querySelectorAll("button")[next - 1]?.focus();
    if (next !== props.value) props.onChange(next);
  };
  return (
    <div class="review-rounds" role="radiogroup" aria-label="Rounds" onKeyDown={move}>
      <For each={Array.from({ length: MAX_ROUNDS }, (_, index) => index + 1)}>
        {rounds => (
          <button type="button" role="radio" aria-checked={props.value === rounds ? "true" : "false"} tabindex={props.value === rounds ? 0 : -1} onClick={() => props.onChange(rounds)}>
            {rounds}
          </button>
        )}
      </For>
    </div>
  );
}

/** Beside the plan chip while the loop is on: what it is doing, and its settings. */
export function ReviewChip() {
  const loop = createMemo(reviewLoop);
  const busy = () => loop().phase !== "idle";
  const close = () => { setMenuOpen(false); focusComposer(); };
  return (
    <Show when={loop().enabled}>
      <Popover open={menuOpen()} onOpenChange={setMenuOpen} placement="top-start" gutter={8}>
        <Popover.Trigger class="cmp-chip" data-tone="accent" aria-label={`Review loop: ${chipLabel(loop())}`} title="Review loop">
          <Glyph name="git-compare" size={14} />
          <span class="cmp-chip-text">{chipLabel(loop())}</span>
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Content class="cmp-popover cmp-menu review-menu" aria-label="Review loop">
            <div class="cmp-menu-heading">Review loop</div>
            <div class="review-setting">
              <span>Reviewer</span>
              <ReviewerPicker width={188} device={targetDeviceId()} value={loop().reviewer} automatic={loop().automaticReviewer} onChange={reviewer => void save({ reviewer })} />
            </div>
            <div class="review-setting">
              <span>Rounds</span>
              <RoundsPicker value={loop().maxRounds} onChange={maxRounds => void save({ maxRounds })} />
            </div>
            <div class="cmp-menu-sep" />
            <Show when={busy()}>
              <button type="button" class="cmp-menu-row" onClick={() => { void stopReview().catch(error => toast(`Couldn't stop the review: ${errorText(error)}`, "danger")); close(); }}>Stop this review</button>
            </Show>
            <button type="button" class="cmp-menu-row" onClick={() => { void save({ enabled: false }); close(); }}>Turn off</button>
          </Popover.Content>
        </Popover.Portal>
      </Popover>
    </Show>
  );
}

/** One round in the writer's transcript. */
export function ReviewRow(props: { round: ReviewRound }) {
  const chat = () => state.chats[props.round.reviewerChatId];
  return (
    <div class="t-notice" role={props.round.state === "failed" ? "alert" : undefined}>
      <span class="t-notice-tile"><Icon name={harnessIcon(agentBrand(props.round.reviewer))} size={12} /></span>
      <span class="t-notice-label">Review {props.round.round} of {props.round.maxRounds}</span>
      <span class="t-notice-value" title={roundSummary(props.round)}>{agentLabel(props.round.reviewer)} · {roundSummary(props.round)}</span>
      <Show when={chat() && !chat()!.archived}>
        <button type="button" class="t-notice-action" onClick={() => openChat(props.round.reviewerChatId)}>Open</button>
      </Show>
    </div>
  );
}
