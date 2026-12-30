// One message entry: a user bubble or an assistant turn, plus its hover metadata strip.
import type { MessagePart, SessionMessageEntry } from "@/core/protocol";
import { viewOnly } from "@/core/shared-view";
import { state } from "@/core/store";
import { internsEnabled } from "@/core/experiments";
import { Avatar, avatarOf, defaultAvatar } from "@/features/interns/Avatar";
import { attribution, isChat, isIntroduction, reactionReply } from "@/features/interns/messages";
import { settingsKept, unrunRecords } from "@/features/composer/messages";
import { ReactButton, ReactionBadge } from "@/features/interns/Reactions";
import { coordinatorOf, shownReport } from "@/features/interns/state";
import { Summary } from "@/features/interns/Summary";
import { openChat, view } from "@/core/view";
import { copyPromptLink, preparePromptLinks } from "@/features/prompt-links/copy";
import { Icon } from "@/ui/Icon";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { createMemo, createSignal, For, lazy, Match, onCleanup, Show, Switch } from "solid-js";
import { inCloudComputer } from "@/features/interns/cloud";
import { forkChat, forkMenu } from "./actions";
import { copyText } from "./clipboard";
import { compactionOf } from "./compaction";
import { CompactionLine } from "./CompactionLine";
import { frameThrottled } from "./frame";
import { buildItems, foldsTurn, type Item } from "./layout";
import { isImageNote } from "./imageNote";
import { Markdown } from "./Markdown";
import { ReferenceMarkdown } from "./ReferenceMarkdown";
import type { ReferenceCatalog } from "./references";
import { type AgentIdentity, assistantCopyText, formatElapsed, formatTimestamp, parseAttachments, userNeedsCollapse, userRawText, } from "./model";
import { AgentSwitch, Attachments, ErrorChip, ForkMarker, GeneratedImage, InputChip, SharedQuestion, UiBlockNotice } from "./parts";
import { isOpen, toggleOpen } from "./resources";
import { EditFromHere } from "./Rewind";
import { FoldHeader, type GroupContext, ToolGroup } from "./ToolGroup";
import { type Turn, turnText } from "./turn";
import { UnrunFiles, UnrunReason } from "./Unrun";

// Agent visuals are rare; their renderer loads with the first one.
const VisualPart = lazy(() => import("@/features/extras/Visual").then((m) => ({ default: m.VisualPart })));
const McpApp = lazy(() => import("@/features/mcp-app/McpApp").then((m) => ({ default: m.McpApp })));

const sameList = <T,>(a: readonly T[], b: readonly T[]) => a.length === b.length && a.every((v, i) => v === b[i]);

export interface EntryContext {
  chatId: string;
  /** The device that owns the chat's files. */
  device: () => string | null;
  harness: () => string | undefined;
  model?: () => string | undefined;
  /** True for the newest entry of the transcript. */
  last: () => boolean;
  references?: () => ReferenceCatalog;
  previous?: () => SessionMessageEntry | undefined;
  /** The turn this entry closes. */
  turn?: () => Turn | undefined;
}

/** Behind a chat link a message can have nothing in it that may be shown. */
const nothingToShow = (entry: SessionMessageEntry) => viewOnly() && !entry.parts.length && entry.status !== "streaming";

export function Entry(props: { entry: SessionMessageEntry; ctx: EntryContext }) {
  // A worker thread's report is one line, never the report its Intern's agent reads.
  const report = createMemo(() => {
    const from = props.entry.role === "user" ? attribution(props.entry, userRawText(props.entry)) : null;
    return from?.sender?.activity ? shownReport(from.sender, from.text) : null;
  });
  return (
    <Show when={props.entry.role === "user"} fallback={<Show when={!nothingToShow(props.entry)}><AssistantEntry entry={props.entry} ctx={props.ctx} /></Show>}>
      <Show when={!nothingToShow(props.entry) && !isImageNote(props.entry) && !isIntroduction(props.entry)}>
        <Show when={report()} fallback={<UserEntry entry={props.entry} ctx={props.ctx} />}>
          {line => (
            <div class="t-entry" data-role="user">
              <Show when={line().thread} fallback={<div class="t-report"><span><strong>{line().name}</strong> {line().what}</span></div>}>
                {thread => <button type="button" class="t-report" title="Open the thread" onClick={() => openChat(thread())}><span><strong>{line().name}</strong> {line().what}</span> · Open</button>}
              </Show>
            </div>
          )}
        </Show>
      </Show>
    </Show>
  );
}

// ---------------------------------------------------------------------------
// User
// ---------------------------------------------------------------------------

const pictureOf = (internId: string) => state.interns.find(z => z.id === internId)?.config.avatar ?? defaultAvatar(internId);

function UserEntry(props: { entry: SessionMessageEntry; ctx: EntryContext }) {
  const attributed = createMemo(() => attribution(props.entry, userRawText(props.entry)));
  const sender = () => (from => (from && (isChat(from) || internsEnabled()) ? from : null))(attributed()?.sender);
  const parsed = createMemo(() => parseAttachments(attributed()?.text ?? userRawText(props.entry)));
  const switches = createMemo(() =>
    props.entry.parts.flatMap((part) =>
      part.kind === "agentContext" && part.previousAgent ? [{ from: part.previousAgent as AgentIdentity, to: part.agent as AgentIdentity }] : [],
    ),
  );
  const foldKey = () => `${props.entry.id}#user`;
  const collapsible = () => userNeedsCollapse(parsed().text);
  const expanded = () => isOpen(foldKey());
  const bodyId = () => `${props.entry.id}-body`;
  const reactable = () => !!coordinatorOf(props.ctx.chatId) && !attributed()?.sender && !attributed()?.label;
  const unrun = createMemo(() => unrunRecords(props.ctx.chatId).find(record => record.messageId === props.entry.id));
  return (
    <div class="t-entry" data-role="user" data-intern-message={attributed()?.sender ? "true" : undefined}>
      <Show when={sender()}>{sender => <Show when={!isChat(sender()) || state.chats[sender().chatId]} fallback={<span class="zp-message-sender" data-plain="true"><strong>{sender().name}</strong></span>}>
        <button type="button" class="zp-message-sender" title={`Sent by ${sender().name}`} onClick={() => openChat(sender().chatId)}><Show when={!isChat(sender())}><Avatar avatar={sender().avatar ?? pictureOf(sender().internId)} size={22} /></Show><strong>{sender().name}</strong></button>
      </Show>}</Show>
      <Show when={attributed()?.label}>{label => <span class="zp-message-sender" data-plain="true">Sent by {label()}</span>}</Show>
      <For each={switches()}>{(s) => <AgentSwitch from={s.from} to={s.to} />}</For>
      <Show when={parsed().attachments.length}>
        <Attachments items={parsed().attachments} device={props.ctx.device()} />
      </Show>
      <Show when={unrun()}>{record => <UnrunFiles record={record()} />}</Show>
      <Show when={parsed().text}>
        <div class="t-user-row">
          <div class="t-bubble">
            <div id={bodyId()} class="t-bubble-text" data-collapsed={collapsible() && !expanded() ? "true" : undefined}>
              <Markdown text={parsed().text} live={false} breaks />
            </div>
            <Show when={collapsible()}>
              <button type="button" class="t-bubble-toggle" aria-expanded={(expanded()) ? "true" : "false"} aria-controls={bodyId()} onClick={() => toggleOpen(foldKey())}>
                {expanded() ? "Show less" : "Show more"}
              </button>
            </Show>
          </div>
        </div>
      </Show>
      <Show when={reactable() && parsed().text}><ReactionBadge chatId={props.ctx.chatId} entryId={props.entry.id} text={parsed().text} onReply={false} /></Show>
      <Show when={settingsKept(props.ctx.chatId, props.entry.id)}>{said => <div class="t-kept">{said()}</div>}</Show>
      <Show when={unrun()}>{record => <UnrunReason chatId={props.ctx.chatId} record={record()} />}</Show>
      <MetaStrip entry={props.entry} copy={parsed().text} align="end" edit={!viewOnly() && !attributed()?.sender && !attributed()?.label ? props.ctx.chatId : undefined} react={reactable() ? props.ctx.chatId : undefined}
        promptLink={viewOnly() || reactable() || attributed()?.sender || attributed()?.label ? undefined : { more: parsed().attachments.length > 0 }} />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Assistant
// ---------------------------------------------------------------------------

function AssistantEntry(props: { entry: SessionMessageEntry; ctx: EntryContext }) {
  const streaming = () => props.entry.status === "streaming";
  // Visibility of text parts only flips once per part, so this never rebuilds items on a token.
  const filled = createMemo(() => props.entry.parts.map((p) => (p.kind === "text" || p.kind === "reasoning" ? /\S/.test(p.text) : true)), { equals: sameList });
  const intern = () => view.route.kind === "interns";
  const compact = () => intern() || foldsTurn(props.entry) || view.preferences.transcriptCompactMode === true;
  const items = createMemo(() => buildItems(props.entry.id, props.entry.parts, filled(), streaming(), compact(), intern()));
  // In an Intern's own conversation its replies carry its name, and a lone emoji is its reaction.
  const speaker = () => coordinatorOf(props.ctx.chatId);
  // Each of an Intern's messages has its own footer, as have the chat's own notes; a turn has one, under its last entry.
  const ownFooter = () => !!speaker() || props.entry.role !== "assistant";
  const turn = () => (ownFooter() ? { workedMs: props.entry.durationMs ?? 0, entries: [props.entry] } : props.ctx.turn?.());
  const settledCopy = createMemo(() => {
    const closed = streaming() ? undefined : turn();
    return !closed ? "" : ownFooter() ? assistantCopyText(props.entry) : turnText(closed);
  });
  const speaks = createMemo(() => props.entry.parts.some((p, i) => p.kind === "text" && filled()[i]));
  const reacted = createMemo(() => (speaker() ? reactionReply(props.entry, props.ctx.previous?.()) : null));
  return (
    <Show when={!reacted()} fallback={<div class="t-entry" data-role="user"><span class="zp-reacted">{speaker()?.config.name} reacted {reacted()}</span></div>}>
      <div class="t-entry" data-role="assistant">
        <Show when={speaks() && speaker()}>{z => <div class="zp-speaker"><Avatar avatar={avatarOf(z())} image={z().config.avatarImage} size={16} /><strong>{z().config.name}</strong></div>}</Show>
        <ItemList items={items()} entry={props.entry} ctx={props.ctx} />
        <Show when={speaker() && settledCopy()}>{text => <ReactionBadge chatId={props.ctx.chatId} entryId={props.entry.id} text={text()} onReply />}</Show>
        <Show when={!streaming() && turn()}>
          {closed => <MetaStrip entry={props.entry} workedMs={closed().workedMs} copy={settledCopy()} align="start" fork={!!settledCopy()} chatId={props.ctx.chatId} react={speaker() ? props.ctx.chatId : undefined} />}
        </Show>
      </div>
    </Show>
  );
}

/** Renders items keyed by `item.key`, so a rebuilt item list keeps every mounted row. */
function ItemList(props: { items: Item[]; entry: SessionMessageEntry; ctx: EntryContext }) {
  const keys = createMemo(() => props.items.map((item) => item.key), { equals: sameList });
  const byKey = createMemo(() => new Map(props.items.map((item) => [item.key, item])));
  return (
    <For each={keys()}>
      {(key) => {
        const item = () => byKey().get(key);
        return <Show when={item()}>{(it) => <ItemView item={it()} entry={props.entry} ctx={props.ctx} />}</Show>;
      }}
    </For>
  );
}

function ItemView(props: { item: Item; entry: SessionMessageEntry; ctx: EntryContext }) {
  const group: GroupContext = { harness: () => props.ctx.harness(), model: () => props.ctx.model?.() };
  const streaming = () => props.entry.status === "streaming";
  return (
    <div class="t-item" data-kind={props.item.kind} data-part={props.item.kind === "text" ? props.item.part.id : undefined}>
      <Switch>
        <Match when={props.item.kind === "text" && props.item}>
          {(it) => <TextItem part={it().part} live={streaming()} ctx={props.ctx} />}
        </Match>
        <Match when={props.item.kind === "group" && props.item}>
          {(it) => <ToolGroup id={it().key} tools={it().tools} live={it().live} ctx={group} />}
        </Match>
        <Match when={props.item.kind === "fold" && props.item}>
          {(it) => (
            <FoldHeader id={it().key} tools={it().tools} compactions={it().compactions} live={it().live}>
              <ItemList items={it().body} entry={props.entry} ctx={props.ctx} />
            </FoldHeader>
          )}
        </Match>
        <Match when={props.item.kind === "workflow" && props.item}>
          {(it) => <ToolGroup id={it().key} tools={[{ key: it().part.id, kind: "call", part: it().part }]} live={streaming()} ctx={group} />}
        </Match>
        <Match when={props.item.kind === "compaction" && props.item}>
          {(it) => <CompactionLine compaction={compactionOf(it().part, streaming())} />}
        </Match>
        <Match when={props.item.kind === "image" && props.item}>
          {(it) => <GeneratedImage part={it().part} device={props.ctx.device()} />}
        </Match>
        <Match when={props.item.kind === "visual" && props.item}>
          {(it) => <VisualPart chatId={props.ctx.chatId} part={it().part} />}
        </Match>
        <Match when={props.item.kind === "uiBlock" && props.item}>
          {(it) => <Show when={view.route.kind === "interns"} fallback={<UiBlockNotice part={it().part} />}>
            <Summary spec={it().part.spec} fallback={<UiBlockNotice part={it().part} />} />
          </Show>}
        </Match>
        <Match when={props.item.kind === "mcpApp" && props.item}>
          {(it) => <McpApp chatId={props.ctx.chatId} part={it().part} tool={it().tool} />}
        </Match>
        <Match when={props.item.kind === "input" && props.item}>
          {(it) => <Show when={view.route.kind !== "interns" || it().part.resolved}><Show when={viewOnly()} fallback={<InputChip part={it().part} answerTool={it().answerTool} device={props.ctx.device()} />}><SharedQuestion part={it().part} /></Show></Show>}
        </Match>
        <Match when={props.item.kind === "error" && props.item}>
          {(it) => <ErrorChip part={it().part} />}
        </Match>
        <Match when={props.item.kind === "fork" && props.item}>
          {(it) => <ForkMarker part={it().part} />}
        </Match>
      </Switch>
    </div>
  );
}

function TextItem(props: { part: Extract<MessagePart, { kind: "text" }>; live: boolean; ctx: EntryContext }) {
  // Tokens land in the store as they arrive; the DOM sees at most one update per frame.
  const text = frameThrottled(() => props.part.text, () => props.live);
  return (
    <Show when={props.ctx.references} fallback={<Markdown text={text()} live={props.live} chatId={props.ctx.chatId} htmlPreview={!viewOnly()} />}>
      {(references) => <ReferenceMarkdown text={text()} live={props.live} chatId={props.ctx.chatId} references={references()()} htmlPreview />}
    </Show>
  );
}

// ---------------------------------------------------------------------------
// Metadata strip: timestamp, worked time, copy and fork, revealed on hover or focus
// ---------------------------------------------------------------------------

function MetaStrip(props: { entry: SessionMessageEntry; workedMs?: number; copy: string; align: "start" | "end"; fork?: boolean; chatId?: string; /** The chat a message you sent can be edited in. */ edit?: string; /** The Intern conversation a reaction belongs to. */ react?: string; /** A message you sent can become a prompt link; `more` says it also has files a link leaves out. */ promptLink?: { more: boolean } }) {
  const [copied, setCopied] = createSignal(false);
  let reset: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(reset));
  const copy = async () => {
    if (!(await copyText(props.copy))) return;
    setCopied(true);
    clearTimeout(reset);
    reset = setTimeout(() => setCopied(false), 1500);
  };
  const worked = () => (props.workedMs ? formatElapsed(props.workedMs / 1000) : null);
  const canFork = () => props.fork && props.chatId && state.chats[props.chatId] && !state.chats[props.chatId]!.archived;
  return (
    <div class="t-meta" data-align={props.align}>
      <span class="t-meta-time">
        <time datetime={new Date(props.entry.createdAt).toISOString()}>{formatTimestamp(props.entry.createdAt)}</time>
        <Show when={worked()}>{(w) => <span title="Time worked">{w()}</span>}</Show>
      </span>
      <Show when={props.copy}>
        <button type="button" class="t-meta-btn" aria-label={copied() ? "Copied" : "Copy message"} title="Copy message" onClick={copy}>
          <Icon name={copied() ? "check" : "copy"} size={14} />
        </button>
      </Show>
      <Show when={props.copy ? props.promptLink : undefined}>
        {/* The module is there by the click: a copy after a wait is refused by some browsers. */}
        {link => <button type="button" class="t-meta-btn" aria-label="Copy prompt link" title="Copy prompt link"
          onPointerEnter={preparePromptLinks} onFocus={preparePromptLinks} onClick={() => void copyPromptLink(props.copy, link().more)}>
          <Icon name="link" size={14} />
        </button>}
      </Show>
      <Show when={props.edit}>{chatId => <EditFromHere chatId={chatId()} messageId={props.entry.id} />}</Show>
      <Show when={props.copy && props.react}>{chatId => <ReactButton chatId={chatId()} entryId={props.entry.id} text={props.copy} onReply={props.entry.role === "assistant"} />}</Show>
      <Show when={canFork()}>
        <ForkMenu chatId={props.chatId!} />
      </Show>
    </div>
  );
}

/** The reply's Fork menu. Non-modal: a modal Kobalte menu locks the page's scroll, and its trigger's keyboard
 *  handler then loops forever looking for a scroll parent inside the transcript's own scroller. */
function ForkMenu(props: { chatId: string }) {
  return (
    <DropdownMenu placement="bottom-start" gutter={4} modal={false} preventScroll={false}>
      <DropdownMenu.Trigger class="t-meta-btn" aria-label="Fork chat" title="Fork chat">
        <Icon name="fork" size={14} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="menu">
          <For each={forkMenu(inCloudComputer())}>
            {(option) => (
              <DropdownMenu.Item class="menu-item" title={option.detail} onSelect={() => void forkChat(props.chatId, option.target)}>
                <Icon name={option.target === "thread" ? "fork-split" : "fork"} size={14} />
                {option.label}
              </DropdownMenu.Item>
            )}
          </For>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}
