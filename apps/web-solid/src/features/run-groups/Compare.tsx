// The comparison of a run group: each candidate's status, cost, changes and last message, and the choice between them.
import { state } from "@/core/store";
import { BrandMark } from "@/features/composer/assets";
import { reasoningLabel } from "@/features/composer/catalog";
import { money } from "@/features/settings/usage/format";
import { StatusMark } from "@/features/sidebar/Row";
import type { Indicator } from "@/features/sidebar/model";
import { now } from "@/features/sidebar/util";
import { Markdown } from "@/features/transcript/Markdown";
import { formatElapsed } from "@/features/transcript/model";
import { reviewAgainst } from "@/features/workspace/Changes";
import { DiffStat } from "@/features/workspace/parts";
import { plural } from "@/features/workspace/util";
import { chatProvider } from "@/ui/harness";
import { Button, Dialog } from "@/ui/primitives";
import { createSignal, For, Show } from "solid-js";
import { STATUS_LABELS, stopWarning, type RunGroup, type RunGroupMember, type RunGroupStatus } from "./model";
import { candidateName, choose, openCandidate, runGroups } from "./store";
import "./run-groups.css";

const INDICATOR: Record<RunGroupStatus, Indicator> = { running: "working", needsInput: "awaitingInput", finished: "completed", failed: "errored", stopped: "idle" };

export function Compare(props: { group: RunGroup }) {
  // `undefined`: nothing to confirm; null: keeping none.
  const [asking, setAsking] = createSignal<string | null | undefined>(undefined);
  const members = () => props.group.members.filter(member => state.chats[member.chatId]);
  const busy = () => runGroups.choosing === props.group.id;
  const keep = (winner: string | null) => (stopWarning(props.group, winner) ? setAsking(winner) : void choose(props.group, winner));
  return (
    <div class="rg-scroll">
      <div class="rg-column">
        <header class="rg-head">
          <p class="rg-prompt" title={props.group.prompt}>{props.group.prompt}</p>
          <Button size="sm" variant="ghost" disabled={busy()} onClick={() => keep(null)}>Keep none</Button>
        </header>
        <ul class="rg-list" aria-label="Models">
          <For each={members()} keyed={member => member.chatId}>
            {member => <Candidate member={member()} base={props.group.base} busy={busy()} onKeep={() => keep(member().chatId)} />}
          </For>
        </ul>
      </div>
      <Dialog
        open={asking() !== undefined}
        onOpenChange={open => { if (!open) setAsking(undefined); }}
        title={asking() ? "Keep this one?" : "Keep none?"}
        description={stopWarning(props.group, asking() ?? null) ?? "The other chats will be archived."}
        footer={
          <>
            <Button onClick={() => setAsking(undefined)}>Cancel</Button>
            <Button variant="primary" onClick={() => { const winner = asking() ?? null; setAsking(undefined); void choose(props.group, winner); }}>
              {asking() ? "Keep this one" : "Keep none"}
            </Button>
          </>
        }
      />
    </div>
  );
}

function Candidate(props: { member: RunGroupMember; base: string; busy: boolean; onKeep: () => void }) {
  const session = () => state.sessions[props.member.chatId];
  const running = () => props.member.status === "running";
  /** Finished turns, plus the one running now. */
  const elapsed = () => {
    const started = running() ? Date.parse(String(session()?.startedAt ?? "")) : NaN;
    return (props.member.durationMs ?? 0) + (Number.isFinite(started) ? Math.max(0, now() - started) : 0);
  };
  const facts = () => [
    STATUS_LABELS[props.member.status],
    elapsed() >= 1000 ? formatElapsed(elapsed() / 1000) : null,
    props.member.costUsd == null ? null : money(props.member.costUsd),
  ].filter(Boolean).join(" · ");
  const archived = () => !!state.chats[props.member.chatId]?.archived;
  return (
    <li class="rg-row">
      <div class="rg-line">
        <BrandMark harness={chatProvider(props.member.config) ?? undefined} size={16} />
        <span class="rg-name">{candidateName(props.member.config)}</span>
        <Show when={props.member.config.reasoning}>{level => <span class="rg-muted">{reasoningLabel(String(level()))}</span>}</Show>
        <span class="rg-facts">
          <StatusMark chatId={props.member.chatId} status={INDICATOR[props.member.status]} />
          {facts()}
        </span>
      </div>
      <Show when={props.member.status === "failed" && props.member.error}>{error => <p class="rg-error">{error()}</p>}</Show>
      <Show when={!running() && props.member.message}>
        {message => <div class="t-root rg-message" tabindex={0}><Markdown text={message()} live={false} chatId={props.member.chatId} /></div>}
      </Show>
      <div class="rg-line">
        <Show when={props.member.changes}>
          {changes => (
            <span class="rg-changes">
              {changes().files ? plural(changes().files, "file") : "No changes"}
              <Show when={changes().files}><DiffStat additions={changes().additions} deletions={changes().deletions} /></Show>
            </span>
          )}
        </Show>
        <span class="rg-actions">
          <Button size="sm" variant="ghost" onClick={() => openCandidate(props.member.chatId)}>Open chat</Button>
          <Button size="sm" variant="ghost" disabled={!props.member.changes?.files} onClick={() => { openCandidate(props.member.chatId); reviewAgainst(props.member.chatId, props.base); }}>View changes</Button>
          <Button size="sm" disabled={props.busy || archived()} onClick={() => props.onKeep()}>{archived() ? "Archived" : "Keep this one"}</Button>
        </span>
      </div>
    </li>
  );
}
