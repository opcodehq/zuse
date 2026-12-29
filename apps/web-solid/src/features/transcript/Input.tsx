// The docked answer surface for the agent's open request: a permission card, a question tray or a secret prompt.
// Desktop shows these in place of the composer; here they dock at the transcript's foot, above the composer.
import type { MessagePart } from "@/core/protocol";
import { state } from "@/core/store";
import { holdsReference } from "@/core/secretReference";
import { view } from "@/core/view";
import { ReferenceCheck, referenceRefusal } from "@/features/settings/ReferenceCheck";
import { Icon } from "@/ui/Icon";
import { attachmentsFor } from "@/features/composer/drafts";
import { answerFiles, MAX_ANSWER_FILES, questionSlot, releaseFiles, requestsWithFiles } from "@/features/composer/questionFiles";
import { stageFiles, uploading } from "@/features/composer/send";
import { AttachmentsRow } from "@/features/composer/Tray";
import { Menu, toast } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, createStore, For, onCleanup, Show, snapshot, untrack } from "solid-js";
import { isAnswered, respondInput, submitSecret } from "./actions";
import { Markdown } from "./Markdown";
import { answerLabels, canAnswer, choose } from "./question-answer";

type InputPart = Extract<MessagePart, { kind: "input" }>;

type Action = { kind: "fileWrite"; path: string } | { kind: "command"; command: string } | { kind: "network"; url: string } | { kind: "other"; tool: string; summary: string };

/** What a lasting answer covers; its labels are options of the question. */
interface GrantChoice { label: string; chatLabel: string; projectLabel: string }

interface Question {
  id: string;
  header: string;
  question: string;
  options: string[];
  multiSelect?: boolean;
  prefill?: string | null;
  multiline?: boolean;
  /** Files can be given with the answer, or as it. */
  takesFiles?: boolean;
  approvalPrompt?: { persistentAllowed?: boolean; action: Action; allowLabel: string; denyLabel: string; choices?: GrantChoice[] } | null;
  approval?: { tool: string; input: unknown; allowLabel: string; denyLabel: string } | null;
}

/** An older engine sends no choices and saves only the exact action. */
const EXACT: GrantChoice = { label: "Only this one", chatLabel: "Always allow in this chat", projectLabel: "Always allow in project" };
const SECRET = "private-secret:";

/** The newest unresolved request in the open chat's transcript. */
export function pendingInput(): InputPart | null {
  const messages = state.transcript?.messages ?? [];
  for (let i = messages.length - 1; i >= Math.max(0, messages.length - 12); i--) {
    const parts = messages[i]!.parts;
    for (let j = parts.length - 1; j >= 0; j--) {
      const part = parts[j]!;
      if (part.kind === "input" && !part.resolved && !isAnswered(part.requestId)) return part;
    }
  }
  return null;
}

/** Whether the open chat's history has this request answered with files. */
const answeredWithFiles = (requestId: string) =>
  (state.transcript?.messages ?? []).some(entry => entry.parts.some(part => part.kind === "input" && part.requestId === requestId && part.answers?.some(answer => answer.attachments?.length)));

/** Every file of a question is ready to go with its answer. */
const filesReady = (slot: string) => !uploading(slot) && !attachmentsFor(slot).some(file => file.error);

/** What was typed and picked in an answer that did not go, for the card that comes back. */
const unsent = new Map<string, { page: number; picked: number[][]; typed: string[] }>();

export function InputDock(props: { chatId: string }) {
  const part = createMemo(pendingInput);
  // Once the history is here, it says which questions are still open.
  createEffect(() => {
    const loaded = state.transcript?.chatId === props.chatId && !!state.transcript.messages.length;
    return { chatId: props.chatId, closed: loaded ? requestsWithFiles(props.chatId).filter(id => id !== part()?.requestId) : [] };
  }, ({ chatId, closed }) => {
    for (const requestId of closed) releaseFiles(chatId, requestId, answeredWithFiles(requestId));
  });
  return (
    <Show when={part()} keyed>
      {(p) => <InputPanel chatId={props.chatId} part={p} />}
    </Show>
  );
}

function InputPanel(props: { chatId: string; part: InputPart }) {
  const questions = () => props.part.questions as Question[];
  const before = untrack(() => unsent.get(props.part.requestId));
  const [page, setPage] = createSignal(before?.page ?? 0);
  const [picked, setPicked] = createStore<number[][]>(before?.picked ?? questions().map(() => []));
  const [typed, setTyped] = createStore<string[]>(before?.typed ?? questions().map((q) => q.prefill ?? ""));
  const slot = (ix: number) => questionSlot(props.chatId, props.part.requestId, ix);
  const current = () => questions()[page()];
  // Store writes commit on the next microtask, so a pick made in this tick is passed in as `choice`, not read back.
  const finish = (choice?: { page: number; option: number }) => {
    const answers = questions().map((q, ix) => {
      if (choice?.page === ix) return { questionId: q.id, labels: [q.options[choice.option]!] };
      return { questionId: q.id, labels: answerLabels(q, typed[ix] ?? "", picked[ix] ?? []) };
    });
    const requestId = props.part.requestId;
    unsent.set(requestId, { page: page(), picked: questions().map((_, ix) => (choice?.page === ix ? [choice.option] : [...(picked[ix] ?? [])])), typed: snapshot(typed) });
    void respondInput(props.chatId, requestId, answers).then(taken => { if (taken) unsent.delete(requestId); });
  };
  const advance = (option?: number) =>
    page() + 1 < questions().length ? setPage(page() + 1) : finish(option === undefined ? undefined : { page: page(), option });
  const answerWith = (label: string) => {
    const q = current();
    if (!q) return;
    const ix = q.options.indexOf(label);
    if (ix < 0) return;
    setPicked(draft => { draft[page()] = [ix]; });
    setTyped(draft => { draft[page()] = ""; });
    advance(ix);
  };
  return (
    <div class="t-dock">
      <Show when={current()}>
        {(q) => (
          <Show
            when={!q().approvalPrompt}
            fallback={<Permission question={q()} remaining={questions().length - page()} onAnswer={answerWith} />}
          >
            <Show
              when={!q().id.startsWith(SECRET)}
              fallback={<Secret question={q()} device={state.chats[props.chatId]?.deviceId} onSubmit={(value, decline) => submitSecret(props.chatId, props.part.requestId, q().id.slice(SECRET.length), value, decline)} />}
            >
              <QuestionTray
                question={q()}
                page={page()}
                count={questions().length}
                picked={picked[page()] ?? []}
                typed={typed[page()] ?? ""}
                slot={slot(page())}
                onFiles={(files) => {
                  const held = answerFiles(props.chatId, props.part.requestId, questions().length).flat().length;
                  const room = Math.max(0, MAX_ANSWER_FILES - held);
                  if (files.length > room) toast(`An answer takes up to ${MAX_ANSWER_FILES} files.`, "danger");
                  stageFiles(files.slice(0, room), slot(page()));
                }}
                onPick={(ix) => {
                  const choice = choose(q(), typed[page()] ?? "", picked[page()] ?? [], ix);
                  setPicked(draft => { draft[page()] = choice.picked; });
                  if (choice.answers && filesReady(slot(page()))) advance(ix);
                }}
                onType={(text) => setTyped(draft => { draft[page()] = text; })}
                onBack={() => setPage(Math.max(0, page() - 1))}
                onSubmit={advance}
              />
            </Show>
          </Show>
        )}
      </Show>
    </div>
  );
}

/** The card's title and body, as desktop's `PermissionAction::card`: an agent's own words stay unless they are the raw call. */
function cardText(question: Question): [string, string] {
  const action = question.approvalPrompt!.action;
  switch (action.kind) {
    case "fileWrite": return ["Edit this file?", action.path];
    case "command": return ["Run this command?", action.command];
    case "network": return ["Open this page?", action.url];
  }
  let call: Record<string, unknown> | null = null;
  try { call = JSON.parse(question.question.slice(question.question.indexOf("\n\n") + 2)); } catch { /* Not a call, or one that was cut off. */ }
  if (!call || typeof call !== "object" || Array.isArray(call)) return [question.header, question.question];
  const { tool, summary } = action;
  if (/^(read|read file|read image|notebookread)$/i.test(tool) && summary !== tool) return ["Read this file?", summary];
  const show = (value: unknown) => typeof value === "string" ? value : JSON.stringify(value);
  const fields = Object.entries(call);
  const body = fields.length === 1 ? show(fields[0]![1]) : fields.map(([name, value]) => `${name.replaceAll("_", " ")}: ${show(value)}`).join("\n");
  return [/^(glob|grep|ls|find)$/i.test(tool) ? "Search files?" : `Use ${tool}?`, body];
}

const isPlanTool = (tool: string | undefined) => !!tool && /exitplanmode|exit_plan/i.test(tool);

function Permission(props: { question: Question; remaining: number; onAnswer: (label: string) => void }) {
  let card!: HTMLDivElement;
  const prompt = () => props.question.approvalPrompt!;
  const text = () => (plan() ? ["Approve plan?", ""] as const : cardText(props.question));
  // What "This chat" and "Always" cover: the suggested choice until another is picked.
  const [chosen, setChosen] = createSignal<{ id: string; index: number } | null>(null);
  const has = (label: string) => !!prompt().persistentAllowed && props.question.options.includes(label);
  const choices = () => (prompt().choices?.length ? prompt().choices! : [EXACT]).filter(choice => has(choice.chatLabel) || has(choice.projectLabel));
  const choice = () => choices()[chosen()?.id === props.question.id ? chosen()!.index : 0];
  // A plan approval carries the plan; show it rendered so the user approves what they read. The wire keeps
  // only the provider's preview (`…Allow this action?\n\n{json}`), so read the plan out of that.
  const plan = () => {
    const action = prompt().action;
    const tool = props.question.approval?.tool ?? (action.kind === "other" ? action.tool : undefined);
    if (!isPlanTool(tool)) return null;
    const input = props.question.approval?.input as { plan?: unknown; input?: { plan?: unknown } } | undefined;
    const direct = input?.plan ?? input?.input?.plan;
    if (typeof direct === "string") return direct;
    const preview = props.question.question.slice(props.question.question.indexOf("\n\n") + 2);
    try {
      const parsed = JSON.parse(preview) as { plan?: unknown };
      return typeof parsed.plan === "string" ? parsed.plan : null;
    } catch {
      return null;
    }
  };
  // Desktop permission_prompt: take focus only from the composer (or nowhere), never from the terminal, an editor or settings.
  createEffect(() => props.question.id, () => {
    const focused = document.activeElement;
    if (focused && card.contains(focused)) return;
    if (!focused || focused === document.body || focused.closest(".cmp-input")) card.focus();
  });
  // Answered: the card unmounts with focus inside it, so hand focus back to the composer instead of the page.
  onCleanup(() => {
    if (!card.contains(document.activeElement)) return;
    queueMicrotask(() => {
      if (document.activeElement && document.activeElement !== document.body) return;
      document.querySelector<HTMLElement>(".cmp-input")?.focus();
    });
  });
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Escape") props.onAnswer(prompt().denyLabel);
    else if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) props.onAnswer(prompt().allowLabel);
    else return;
    event.preventDefault();
    event.stopPropagation();
  };
  return (
    <div ref={card} class="t-permission" role="group" aria-label={text()[0]} tabindex={-1} onKeyDown={onKey}>
      <Show when={view.route.kind === "interns"}><div class="zp-kicker">Needs your OK</div></Show>
      <div class="t-permission-head">
        <span class="t-permission-title">{text()[0]}</span>
        <Show when={props.remaining > 1}><span class="t-badge">+{props.remaining - 1} more</span></Show>
      </div>
      <Show when={plan()} fallback={<Show when={text()[1]}><div class="t-permission-detail" tabindex={0}>{text()[1]}</div></Show>}>
        {(markdown) => (
          <div class="t-permission-plan" tabindex={0} aria-label="Plan">
            <Markdown text={markdown()} live={false} />
          </div>
        )}
      </Show>
      <div class="t-permission-actions">
        <Show when={choices().length > 1}>
          <Menu
            placement="top-start"
            items={choices().map((option, index) => ({
              label: option.label,
              glyph: () => <span class="t-permission-check"><Show when={option === choice()}><Icon name="check" size={14} /></Show></span>,
              onSelect: () => setChosen({ id: props.question.id, index }),
            }))}
            trigger={triggerProps => (
              <button type="button" {...triggerProps} class="t-permission-scope" title="What “This chat” and “Always” allow">
                <span>{choice()?.label}</span><Icon name="alt-arrow-down" size={12} />
              </button>
            )}
          />
        </Show>
        <button type="button" class="t-ghost t-permission-deny" aria-label="Deny this action" title="Escape" onClick={() => props.onAnswer(prompt().denyLabel)}>Deny</button>
        <div class="t-permission-allow">
          <button type="button" class="t-primary" title="⌘ / Ctrl + Enter" onClick={() => props.onAnswer(prompt().allowLabel)}>Allow once</button>
          <Show when={choice()}>
            {(option) => (
              <>
                <Show when={has(option().chatLabel)}><button type="button" class="t-ghost" title={`Allow in this chat: ${option().label}`} onClick={() => props.onAnswer(option().chatLabel)}>This chat</button></Show>
                <Show when={has(option().projectLabel)}><button type="button" class="t-ghost" title={`Always allow in this project: ${option().label}`} onClick={() => props.onAnswer(option().projectLabel)}>Always</button></Show>
              </>
            )}
          </Show>
        </div>
      </div>
    </div>
  );
}

function QuestionTray(props: {
  question: Question;
  page: number;
  count: number;
  picked: number[];
  typed: string;
  /** The draft slot of this question's files. */
  slot: string;
  onFiles: (files: File[]) => void;
  onPick: (ix: number) => void;
  onType: (text: string) => void;
  onBack: () => void;
  onSubmit: () => void;
}) {
  let editor!: HTMLTextAreaElement;
  let picker!: HTMLInputElement;
  let panel!: HTMLDivElement;
  const inline = () => view.route.kind === "interns";
  const [custom, setCustom] = createSignal<number | null>(null);
  const optional = () => inline() && !!props.question.options.length;
  const keycap = (ix: number) => inline() && ix < 26 ? String.fromCharCode(65 + ix) : ix + 1;
  const editing = () => !optional() || custom() === props.page || !!props.typed || !!attachmentsFor(props.slot).length;
  createEffect(() => [props.page, editing()] as const, ([, edit]) => {
    const focused = document.activeElement;
    if (inline() && focused && focused !== document.body && !panel.contains(focused)) return;
    if (edit) editor.focus();
    else panel.focus();
  });
  const canSubmit = () => filesReady(props.slot) && canAnswer(props.question, props.typed, props.picked, attachmentsFor(props.slot).length);
  const takeFiles = (event: Event, from: DataTransfer | null) => {
    const given = Array.from(from?.files ?? []);
    if (!props.question.takesFiles || !given.length) return;
    event.preventDefault();
    // The page hands files pasted outside a text box to the message box.
    event.stopPropagation();
    props.onFiles(given);
    editor.focus();
  };
  const last = () => props.page + 1 === props.count;
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Enter" && !event.shiftKey && !props.question.multiline) {
      event.preventDefault();
      if (canSubmit()) props.onSubmit();
    }
  };
  // Desktop `on_wizard_key`: a bare digit picks while the answer is empty, Escape steps back a page.
  const onPanelKey = (event: KeyboardEvent) => {
    const inInput = event.target === editor;
    const empty = !props.typed;
    const modified = event.metaKey || event.ctrlKey || event.altKey;
    if (inline() && (event.isComposing || event.repeat || (inInput && event.key !== "Escape"))) return;
    if (inline() && !modified && /^[a-z]$/i.test(event.key)) {
      const ix = event.key.toUpperCase().charCodeAt(0) - 65;
      if (ix < props.question.options.length) props.onPick(ix);
      else if (optional() && ix === props.question.options.length) setCustom(props.page);
      else return;
      event.preventDefault();
    } else if (/^[1-9]$/.test(event.key) && !modified && (!inInput || empty)) {
      if (Number(event.key) > props.question.options.length) return;
      event.preventDefault();
      props.onPick(Number(event.key) - 1);
    } else if (event.key === "Escape" && (!inInput || empty)) {
      event.preventDefault();
      props.onBack();
    }
  };
  const titleId = () => `question-${props.question.id}`;
  return (
    <div ref={panel} class="t-question" tabindex={-1} role="group" aria-labelledby={titleId()} onKeyDown={onPanelKey}
      onDragOver={(event) => { if (props.question.takesFiles && event.dataTransfer?.types.includes("Files")) event.preventDefault(); }}
      onPaste={(event) => takeFiles(event, event.clipboardData)}
      onDrop={(event) => takeFiles(event, event.dataTransfer)}>
      <div class="t-question-tray">
        <div class="t-question-head">
          <div id={titleId()} class="t-question-text">{props.question.question}</div>
          <Show when={props.count > 1}>
            <div class="t-question-pager">
              <button type="button" class="t-ghost t-icon" aria-label="Previous question" disabled={props.page === 0} onClick={() => props.onBack()}>
                <Icon name="alt-arrow-left" size={12} />
              </button>
              <span>{props.page + 1} of {props.count}</span>
            </div>
          </Show>
        </div>
        <Show when={props.question.multiSelect}>
          <div class="t-question-hint">Choose all that apply</div>
        </Show>
        <Show when={props.question.options.length}>
          <div class="t-question-options" role={props.question.multiSelect ? "group" : "radiogroup"} aria-labelledby={titleId()}>
            <For each={props.question.options}>
              {(option, ix) => {
                const on = () => props.picked.includes(ix());
                return (
                  <button
                    type="button"
                    class="t-option"
                    role={props.question.multiSelect ? "checkbox" : "radio"}
                    aria-checked={(on()) ? "true" : "false"}
                    data-picked={on() ? "true" : undefined}
                    onClick={() => props.onPick(ix())}
                  >
                    <span class="t-option-key" aria-hidden="true">{on() ? "✓" : keycap(ix())}</span>
                    <span class="t-option-label">{option}</span>
                  </button>
                );
              }}
            </For>
          </div>
        </Show>
        <Show when={optional() && !editing()}>
          <button type="button" class="t-option zp-custom" onClick={() => setCustom(props.page)}>
            <span class="t-option-key" aria-hidden="true">{keycap(props.question.options.length)}</span>
            Something else
          </button>
        </Show>
      </div>
      <div class="t-question-composer" hidden={!editing() && !props.question.multiSelect}>
        <Show when={props.question.takesFiles}><AttachmentsRow slot={props.slot} onRemoved={() => editor.focus()} /></Show>
        <textarea
          ref={editor}
          hidden={!editing()}
          class="t-question-input"
          rows={props.question.multiline ? 4 : 2}
          placeholder="Type an answer…"
          aria-label="Your answer"
          value={props.typed}
          onInput={(e) => props.onType(e.currentTarget.value)}
          onKeyDown={onKey}
        />
        <div class="t-question-foot">
          <Show when={props.question.takesFiles}>
            <input
              ref={picker}
              type="file"
              multiple
              hidden
              aria-label="Attach images or files"
              onChange={(e) => {
                const picked = Array.from(e.currentTarget.files ?? []);
                e.currentTarget.value = "";
                if (picked.length) props.onFiles(picked);
                editor.focus();
              }}
            />
            <button type="button" class="t-ghost t-icon" aria-label="Attach images or files" title="Attach images or files" onClick={() => picker.click()}><Icon name="plus" size={14} /></button>
          </Show>
          <Show when={!inline()}><span>{props.question.options.length ? "Type an answer or choose an option above" : ""}</span></Show>
          <button type="button" class="t-primary" disabled={!canSubmit()} onClick={() => props.onSubmit()}>
            {last() ? inline() ? "Send" : "Submit answer" : "Continue"}
          </button>
        </div>
      </div>
    </div>
  );
}

function Secret(props: { question: Question; device?: string; onSubmit: (value: string, decline: boolean) => Promise<string | null> }) {
  const [value, setValue] = createSignal("");
  const [reading, setReading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const reference = () => holdsReference(value());
  const submit = async () => {
    if (!value() || reading()) return;
    const refused = referenceRefusal([value()], props.device);
    setError(refused);
    if (refused) return;
    setReading(reference());
    setError(await props.onSubmit(value(), false));
    setReading(false);
  };
  let input!: HTMLInputElement;
  createEffect(() => props.question.id, () => input.focus());
  return (
    <form
      class="t-question"
      aria-label={props.question.header || "Secret"}
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <div class="t-question-tray">
        <div class="t-question-head">
          <div class="t-question-text">{props.question.question}</div>
        </div>
      </div>
      <div class="t-question-composer">
        <input ref={input} class="t-question-input" type={reference() ? "text" : "password"} autocomplete="off" spellcheck="false" placeholder="Enter a secret or a 1Password reference…" aria-label="Secret value" value={value()} onInput={(e) => { setValue(e.currentTarget.value); setError(null); }} />
        <Show when={error()} fallback={<ReferenceCheck values={[value()]} device={props.device} />}>
          {(text) => <div class="t-question-error" role="alert">{text()}</div>}
        </Show>
        <div class="t-question-foot">
          <span>{reference() ? "" : "Private · used once · kept out of chat"}</span>
          <button type="button" class="t-ghost" onClick={() => void props.onSubmit("", true)}>Decline</button>
          <button type="submit" class="t-primary" disabled={!value() || reading()}>{reading() ? "Reading…" : "Approve and use"}</button>
        </div>
      </div>
    </form>
  );
}
