// A setup chat's draft and the image build it starts (crates/ui/src/machine_setup_cards.rs, and the transcript row in
// crates/viewport/src/ui_block/machine_image.rs).
import { state } from "@/core/store";
import { draftFor, focusComposer, setDraft } from "@/features/composer/drafts";
import { draftKey, hasContent, retry } from "@/features/composer/send";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { IconButton } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import { owner, ownerKey } from "../account";
import { Action } from "../ui";
import { buildError, buildFraction, phaseCopy } from "./machine";
import { openCloudPage } from "./pages";
import { buildLive, buildSteps, draftSummary, durationCopy, failedStep, fixMessage, hunks, latestBuild, latestDraft, lineDiff, logTail, proposalStatus, type ProposalView, repositoryChanges, specProposals } from "./proposal-model";
import { applyProposal, discardProposal, dismissBuild, proposals, watchProposals } from "./proposals";
import "../plugins-cloud.css";
import "./settings-pages.css";

const slug = (identity: string) => identity.replace(/^github\.com\//, "");
const SettingsLink = () => <IconButton icon="settings-minimalistic" size="sm" label="Open in Settings" onClick={() => openCloudPage("machine")} />;

/** The newest build these drafts started, and the bar offering Rebuild while the newest draft differs from what's saved. */
export function MachineSetupPanel(props: { proposals: readonly string[]; onFix: (message: string) => void; settingsLink?: boolean }) {
  createEffect(() => [ownerKey(owner()), props.proposals] as const, ([key, ids]) => { if (key) watchProposals(ids); });
  const draft = createMemo(() => latestDraft(props.proposals, proposals.cards));
  const build = createMemo(() => {
    const row = latestBuild(props.proposals, proposals.cards);
    if (!row || buildLive(row.view)) return row;
    // A finished build steps aside once it is dismissed or the chat moved on to a newer draft.
    const newer = props.proposals.some(id => (proposals.cards[id]?.view?.proposal.createdAt ?? 0) > row.view.proposal.createdAt);
    return proposals.dismissed.includes(row.id) || newer ? null : row;
  });
  return (
    <Show when={draft() || build()}>
      <div class="ms-panel">
        <Show when={build()}>{row => <BuildCard id={row().id} view={row().view} onFix={props.onFix} settingsLink={props.settingsLink} />}</Show>
        <Show when={draft()}>
          {row => (
            <div class="ms-card ms-bar" role="group" aria-label="Machine image draft">
              <Icon name="monitor" size={14} />
              <span class="ms-title">Machine changes ready</span>
              <span class="ms-detail" data-error={row().card.error ? "true" : undefined} role={row().card.error ? "alert" : undefined}>{row().card.error ?? draftSummary(row().view.proposal, row().view.machine.recipe.setupScript)}</span>
              <span class="ms-actions">
                <Show when={props.settingsLink}><SettingsLink /></Show>
                <Action disabled={row().card.busy} onClick={() => void discardProposal(row().id)}>Discard</Action>
                <Action primary busy={row().card.busy} onClick={() => void applyProposal(row().id)}>Rebuild</Action>
              </span>
            </div>
          )}
        </Show>
      </div>
    </Show>
  );
}

function BuildCard(props: { id: string; view: ProposalView; onFix: (message: string) => void; settingsLink?: boolean }) {
  const [now, setNow] = createSignal(Date.now());
  const [log, setLog] = createSignal(false);
  const timer = setInterval(() => { if (buildLive(props.view)) setNow(Date.now()); }, 1000);
  onCleanup(() => clearInterval(timer));
  const image = () => ({ ...props.view.machine.image, state: props.view.machine.imageState });
  const status = () => image().state;
  const finished = () => status() === "ready" || status() === "failed";
  const title = () => ({ ready: "Image ready — new cloud chats use it", failed: "Image build failed", queued: "Image build queued" }[status()] ?? "Building your machine image");
  const error = () => buildError(image().error ?? props.view.machine.imageError);
  const repositories = () => props.view.proposal.repositories;
  const took = () => { const { startedAt, builtAt } = image(); return status() === "ready" && startedAt && builtAt && builtAt > startedAt ? `took ${durationCopy(builtAt - startedAt)}` : ""; };
  const steps = () => buildSteps(image(), repositories().length, proposals.seen[props.id] ?? [], now());
  return (
    <div class="ms-card" role="group" aria-label={title()}>
      <div class="ms-bar">
        <Show when={finished()} fallback={<GlyphSpinner box={14} cell={1.5} decorative />}>
          <Icon name={status() === "ready" ? "check-circle" : "danger-triangle"} size={14} class={status() === "ready" ? "pc-ok-text" : "cs-danger"} />
        </Show>
        <span class="ms-title" role="status">{title()}</span>
        <span class="ms-detail">{took()}</span>
        <span class="ms-actions">
          <Show when={props.settingsLink}><SettingsLink /></Show>
          <Show when={finished()}><IconButton icon="close" size="sm" label="Dismiss" onClick={() => dismissBuild(props.id)} /></Show>
        </span>
      </div>
      <Show when={status() !== "ready"}>
        <div class="ms-body">
          <ol class="ms-steps">
            <For each={steps()} keyed={step => step.label}>
              {step => (
                <li data-mark={step().mark} aria-current={step().mark === "current" ? "step" : undefined}>
                  <span class="ms-step">
                    <Show when={step().mark === "current"}><GlyphSpinner box={12} cell={1.25} decorative /></Show>
                    <Show when={step().mark === "done"}><Icon name="check" size={12} label="Done" /></Show>
                    <Show when={step().mark === "failed"}><Icon name="close" size={12} label="Failed" /></Show>
                  </span>
                  <span>{step().label}<Show when={step().label === "Adding repositories"}> · {repositories().map(slug).join(", ")}</Show></span>
                  <Show when={step().elapsed !== null}><time>{durationCopy(step().elapsed!)}</time></Show>
                </li>
              )}
            </For>
          </ol>
          <Show when={status() === "failed"}>
            <span><span class="pc-error-text">{error()}</span> Your previous image keeps serving new chats.</span>
            <Show when={log() && image().logExcerpt}>{text => <pre class="cs-log" tabindex={0}>{logTail(text(), 40)}</pre>}</Show>
            <span class="cs-end">
              <Show when={image().logExcerpt}><Action aria-expanded={log() ? "true" : "false"} onClick={() => setLog(!log())}>{log() ? "Hide log" : "Show log"}</Action></Show>
              <Action primary onClick={() => props.onFix(fixMessage(failedStep(image().error), error(), image().logExcerpt))}>Ask agent to fix</Action>
            </span>
          </Show>
        </div>
      </Show>
    </div>
  );
}

/** Above a cloud chat's composer, for the drafts its transcript shows. */
export function ChatMachineSetup() {
  const ids = createMemo(() => {
    const specs = (state.transcript?.messages ?? []).flatMap(message => message.parts.flatMap(part => (part.kind === "uiBlock" && part.spec.includes("MachineImageProposal") ? [part.spec] : [])));
    return specs.length ? specProposals(specs.join("\n")) : [];
  });
  const fix = (message: string) => {
    if (!hasContent()) return void retry(message);
    // Something is being written: add the request below it instead of replacing or sending it.
    const key = draftKey();
    setDraft(key, { text: `${draftFor(key).text.trimEnd()}\n\n${message}` });
    focusComposer();
  };
  return <Show when={ids().length}><MachineSetupPanel proposals={ids()} onFix={fix} settingsLink /></Show>;
}

const MAX_DIFF_LINES = 60;
/** One draft: what it changes, opening to the notes, the script diff and the repositories. */
export function MachineProposalRow(props: { proposal: string; initiallyOpen?: boolean }) {
  const [open, setOpen] = createSignal(untrack(() => props.initiallyOpen === true));
  const [full, setFull] = createSignal(false);
  createEffect(() => [ownerKey(owner()), props.proposal] as const, ([key, id]) => { if (key) watchProposals([id]); });
  const card = () => proposals.cards[props.proposal] ?? null;
  const view = () => card()?.view ?? null;
  const status = () => (view() ? proposalStatus(view()!, phaseCopy(view()!.machine.image?.phase)) : ["Draft", null] as [string, null]);
  const summary = () => (view() ? draftSummary(view()!.proposal, view()!.proposal.currentSetupScript) : card()?.error ?? (owner() ? "Loading…" : "Sign in to Zuse to review this image change."));
  return (
    <div class="ms-card" role="group" aria-label="Machine image draft">
      <div class="ms-bar">
        <button type="button" class="ms-toggle" disabled={!view()} aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
          <Icon name="monitor" size={13} />
          <span class="ms-title">{status()[0]}</span>
          <span class="ms-detail">{[summary(), status()[1]].filter(Boolean).join(" · ")}</span>
          <Show when={view()}><Icon name={open() ? "alt-arrow-up" : "alt-arrow-down"} size={12} /></Show>
        </button>
      </div>
      <Show when={open() && view()}>{value => <ProposalBody view={value()} full={full()} onFull={() => setFull(!full())} />}</Show>
    </div>
  );
}

function ProposalBody(props: { view: ProposalView; full: boolean; onFull: () => void }) {
  const diff = createMemo(() => lineDiff(props.view.proposal.currentSetupScript, props.view.proposal.setupScript));
  const shown = createMemo(() => (props.full ? diff() : hunks(diff())));
  const hidden = () => (props.full ? 0 : Math.max(0, shown().length - MAX_DIFF_LINES));
  const repositories = createMemo(() => repositoryChanges(props.view.proposal));
  const count = () => props.view.proposal.repositories.length;
  return (
    <div class="ms-body">
      <Show when={props.view.proposal.notes.trim()}>{notes => <p class="ms-notes">{notes()}</p>}</Show>
      <span class="ms-label">Setup script</span>
      <div class="ms-diff">
        <For each={hidden() ? shown().slice(0, MAX_DIFF_LINES) : shown()} fallback={<span>Setup script unchanged</span>}>
          {line => <div data-kind={line?.kind}><span aria-hidden="true">{line?.kind === "added" ? "+" : line?.kind === "removed" ? "−" : ""}</span><span>{line ? line.text : "⋯"}</span></div>}
        </For>
      </div>
      <Show when={props.full || hidden() || shown().length < diff().length}>
        <button type="button" class="pc-link-button" onClick={() => props.onFull()}>{props.full ? "Show changes only" : hidden() ? `Show full script · ${hidden()} more changed lines` : "Show full script"}</button>
      </Show>
      <span class="ms-label">Repositories</span>
      <div class="ms-repos">
        <Show when={!repositories().added.length && !repositories().removed.length}><span class="pc-muted">Unchanged · {count()} {count() === 1 ? "repository" : "repositories"}</span></Show>
        <For each={repositories().added}>{name => <span><span class="pc-ok-text">+</span> {slug(name)}</span>}</For>
        <For each={repositories().removed}>{name => <span><span class="cs-danger">−</span> {slug(name)}</span>}</For>
      </div>
      <Show when={props.view.proposal.state === "applied"}>
        <Show when={props.view.machine.imageState === "building"}><div class="cs-meter"><span style={{ width: `${buildFraction(props.view.machine.image?.phase) * 100}%` }} /></div></Show>
        <span>{({ queued: "Computers keep using your previous image until this build is verified.", building: "Computers keep using your previous image until this build is verified.", ready: "New computers start from this image.", failed: "Computers keep using your last working image." } as Record<string, string>)[props.view.machine.imageState] ?? ""}</span>
      </Show>
    </div>
  );
}
