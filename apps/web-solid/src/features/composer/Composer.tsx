import { discardDraft } from "./drafts";
import { ComputerRequests } from "./ComputerRequests";
// The chat composer: landing heading, context and queue trays, the editor card and its toolbar.
import { rpc } from "@/core/connection";
import { registerShortcut } from "@/core/keys";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { navigate, view } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { createEffect, createMemo, createSignal, onSettled, Show } from "solid-js";
import { catalog, draftSpace, resolve, selectedChat, setCatalog, spaceName } from "./catalog";
import { canonicalText, readableDraft } from "./completion";
import { useCompactOffer } from "./compactIdle";
import "./composer.css";
import { AccessPicker, AddMenu, ContextRing, PlanChip, PluginsButton, SendKey, type SendMode } from "./Controls";
import { composer, draftFor, fail, focusComposer, setDraft, snapshotDraft, clearDraft } from "./drafts";
import { Editor, type EditorApi } from "./Editor";
import { composerFlash, ComposerList, composerList, listKeyDown, mac, searchHistory, showFlash, StashButton, stashDraft, stashKeys } from "./Lists";
import { cycleReasoning, ModelPill, modelPickerOpen, openModelPicker, toggleFastMode } from "./ModelPicker";
import { NEEDS_COMPUTER, unstored } from "./pastedKeys";
import { PastedKeys } from "./PastedKeys";
import { cancelQueueEdit, commitQueueEdit, queueEdit } from "./queueEdit";
import { compactChat, draftKey, hasContent, interrupt, runLive, runWorkspaceCommand, sendBlocked, stageFiles, submit } from "./send";
import { ContextRow } from "./Targets";
import { installTypeToFocus } from "./typeToFocus";
import { CloudAccess, cloudProject, setupChat, cloudProjectName, cloudSendBlocked, cloudTarget, CloudTray, sendCloud } from "./cloud";
import { Microphone } from "@/features/dictation/Microphone";
import { coordinatorOf } from "@/features/interns/state";
import { ChatMachineSetup } from "@/features/plugins-cloud/cloud/MachineSetupPanel";
import { activateFirstQueued, TrayRows } from "./Tray";
import { TrayPill } from "./TrayPill";

const ATTACHMENT_TRAILER = /\n\nAttached images \(local files[^\n]*\):\n[\s\S]*$/;

/** Text of each prompt this chat has sent, oldest first, for Up/Down recall. */
function sentPrompts(): string[] {
  const out: string[] = [];
  for (const entry of state.transcript?.messages ?? []) {
    if (entry.role !== "user") continue;
    const text = entry.parts.flatMap((p) => (p.kind === "text" ? [p.text] : [])).join("\n").replace(ATTACHMENT_TRAILER, "");
    if (text.trim()) out.push(text);
  }
  return out;
}

export function Composer() {
  const landing = () => !view.selectedChatId;
  return (
    <div class="cmp-root" data-landing={(landing()) ? "true" : "false"}>
      <Show when={view.selectedChatId}>{id => <ComputerRequests chatId={id()} />}</Show>
      <Show when={selectedChat()?.archived} fallback={<Live />}>
        <ArchivedFooter />
      </Show>
    </div>
  );
}

const startWithoutProject = () => {
  setCatalog(draft => { draft["draft"]!["noProject"] = true; });
  focusComposer();
};

function Landing() {
  const space = () => draftSpace();
  const onboarding = () => !cloudTarget() && state.workspaceSynced && Object.keys(state.spaces).length === 0 && !catalog.draft.noProject;
  const name = () => (cloudTarget() ? (cloudProject() ? cloudProjectName(cloudProject()!) : null) : space() ? spaceName(space()!) : null);
  return (
    <div class="cmp-landing">
      <Show
        when={!onboarding()}
        fallback={
          <div class="cmp-onboarding">
            <Icon name="zuse-logo" size={48} class="cmp-onboarding-logo" />
            <h1 class="cmp-onboarding-title">Add a project to get started</h1>
            <p class="cmp-landing-sub">A project is a folder on one of your devices.</p>
            <button type="button" class="btn" data-variant="primary" onClick={() => navigate({ kind: "newProject" })}>Add a project</button>
            <button type="button" class="cmp-link" onClick={startWithoutProject}>Start without a project</button>
          </div>
        }
      >
        <h1 class="cmp-heading">{name() ? `What should we build in ${name()}?` : "What should we build today?"}</h1>
        <Show when={space() && !cloudTarget()}>
          <button type="button" class="cmp-link" onClick={startWithoutProject}>Start without a project</button>
        </Show>
      </Show>
    </div>
  );
}

function Live() {
  let editor: EditorApi | undefined;
  let fileInput: HTMLInputElement | undefined;
  const [dragging, setDragging] = createSignal(false);
  const key = () => draftKey();
  const compactOffered = useCompactOffer();
  const stage = (files: File[]) => stageFiles(files, key());
  const r = createMemo(resolve);
  const live = () => runLive();
  const editing = () => !!queueEdit() && queueEdit()!.chatId === view.selectedChatId;
  const mode = (): SendMode => (editing() ? "send" : live() && !hasContent() ? "stop" : live() ? "queue" : "send");
  // An Intern hears a message while it works; nothing waits in line for its turn to end.
  const intern = () => coordinatorOf(view.selectedChatId);
  // Before a word is typed to an Intern the box is one line: add, write, send.
  const slim = () => !!intern() && !editing() && !hasContent() && !composerList() && !modelPickerOpen();
  /** Desktop's hint changes once the chat has messages. */
  const started = () => !!view.selectedChatId && !!state.transcript?.messages?.length;
  const sendLabel = () => (editing() ? "Save to queue" : mode() === "queue" && !intern() ? "Queue message" : "Send message");

  // Up/Down recall of sent prompts while the draft is empty or still a recalled prompt.
  let recall: { index: number; text: string } | null = null;
  createEffect(() => view.selectedChatId, () => { void ((recall = null)); });

  const send = (steer = false) => {
    // An open stash or search owns Enter; the send key must not send its query.
    if (composerList()) return;
    if (editing()) return void commitQueueEdit();
    recall = null;
    if (cloudTarget()) {
      const text = canonicalText(snapshotDraft(key()));
      if (unstored(text).length) return fail(key(), NEEDS_COMPUTER);
      if (sendCloud(text)) clearDraft(key());
      return;
    }
    void submit({ steer: steer || !!intern(), openModelPicker });
  };

  let lastEscape = 0;
  const onKeyDown = (event: KeyboardEvent): boolean => {
    const textarea = editor?.textarea();
    const text = draftFor(key()).text;
    if (listKeyDown(event, key())) return true;
    const mod = mac ? event.metaKey : event.ctrlKey;
    if (mod && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "s") {
      event.preventDefault();
      if (!editing()) stashDraft(key());
      return true;
    }
    if (mac ? event.ctrlKey && !event.metaKey && event.code === "KeyR" : event.altKey && !event.ctrlKey && event.code === "KeyR") {
      event.preventDefault();
      if (!editing()) searchHistory(key());
      return true;
    }
    // Option on macOS turns letters into symbols, so the global Alt shortcuts never match there.
    if (mac && event.altKey && !event.metaKey && !event.ctrlKey) {
      const run = { KeyP: openModelPicker, KeyT: cycleReasoning, KeyO: toggleFastMode }[event.code];
      if (run) {
        event.preventDefault();
        run();
        return true;
      }
    }
    if (event.key === "Escape") {
      if (editing()) {
        event.preventDefault();
        cancelQueueEdit();
        return true;
      }
      const now = Date.now();
      const again = now - lastEscape < 600;
      if (live()) {
        event.preventDefault();
        if (again) {
          lastEscape = 0;
          void interrupt();
        } else lastEscape = now;
        return true;
      }
      // Escape twice on an idle draft clears it.
      if (text.trim()) {
        event.preventDefault();
        if (again) {
          lastEscape = 0;
          recall = null;
          discardDraft(key());
        } else {
          lastEscape = now;
          showFlash("escape");
        }
        return true;
      }
      return false;
    }
    if ((event.key === "ArrowUp" || event.key === "ArrowDown") && !event.shiftKey && !event.altKey && !event.metaKey && !event.ctrlKey && textarea) {
      const recalling = recall !== null && recall.text === text;
      const caret = textarea.selectionStart;
      const firstLine = !text.slice(0, caret).includes("\n");
      const lastLine = !text.slice(textarea.selectionEnd).includes("\n");
      if (editing() || (text && !recalling)) return false;
      if (event.key === "ArrowUp" ? !firstLine : !lastLine || !recalling) return false;
      const prompts = sentPrompts();
      if (!prompts.length) return false;
      const from = recalling ? recall!.index : prompts.length;
      const index = from + (event.key === "ArrowUp" ? -1 : 1);
      if (index < 0) return true;
      event.preventDefault();
      if (index >= prompts.length) {
        recall = null;
        discardDraft(key());
        return true;
      }
      const draft = readableDraft(prompts[index]!);
      recall = { index, text: draft.text };
      setDraft(key(), draft);
      queueMicrotask(() => textarea.setSelectionRange(0, 0));
      return true;
    }
    return false;
  };

  const modifiedSubmit = () => {
    if (hasContent()) send(true);
    else activateFirstQueued();
  };

  onSettled(() => {
    const cleanups: (() => void)[] = [];
    const disposers = [
      registerShortcut({ keys: "alt+p", label: "Switch model", inInputs: true, run: openModelPicker }),
      registerShortcut({ keys: "alt+t", label: "Change reasoning effort", inInputs: true, run: cycleReasoning }),
      registerShortcut({ keys: "alt+o", label: "Toggle fast mode", inInputs: true, run: toggleFastMode }),
    ];
    cleanups.push(() => disposers.forEach((dispose) => dispose()));
    cleanups.push(installTypeToFocus(stage, text => editor?.paste(text)));

    return () => cleanups.forEach(cleanup => cleanup());
  });
  // Opening a chat or the new-chat canvas puts the caret in the composer.
  // A lead with chats waiting starts in the reply on its card instead.
  createEffect(() => view.selectedChatId, () => queueMicrotask(() => { if (!intern()?.lead?.cases.length) editor?.focus(); }));

  const hasFiles = (event: DragEvent) => Array.from(event.dataTransfer?.types ?? []).includes("Files");
  let dragDepth = 0;
  const dropHandlers = {
    onDragEnter: (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      dragDepth++;
      setDragging(true);
    },
    onDragOver: (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      if (event.dataTransfer) event.dataTransfer.dropEffect = "copy";
    },
    onDragLeave: () => {
      dragDepth = Math.max(0, dragDepth - 1);
      if (!dragDepth) setDragging(false);
    },
    onDrop: (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      dragDepth = 0;
      setDragging(false);
      const files = Array.from(event.dataTransfer?.files ?? []);
      if (files.length) stage(files);
      editor?.focus();
    },
  };

  const blocked = () => {
    const reason = sendBlocked();
    return reason !== null || (editing() && !!queueEdit()?.finishing);
  };

  return (
    <>
      <Show when={!view.selectedChatId}>
        <Landing />
      </Show>
      <div class="cmp-column" data-tour={setupChat() ? "setup-chat" : undefined} {...dropHandlers}>
        <Show
          when={view.selectedChatId}
          fallback={
            <div class="cmp-context">
              <div class="cmp-tray-rows">
                <Show when={cloudTarget()}><CloudTray /></Show>
                <Show when={!cloudTarget() && r().noAgents}>
                  <TrayPill tone="warning" icon="terminal" title="No agents available" subtitle="Enable an installed agent in Settings → Providers, or install an agent CLI.">
                    <button type="button" class="cmp-text-action" onClick={() => navigate({ kind: "settings", section: "providers" })}>Settings</button>
                  </TrayPill>
                </Show>
                <Show when={!cloudTarget()}><TrayRows /></Show>
              </div>
              <ContextRow />
            </div>
          }
        >
          <div class="cmp-tray">
            <ChatMachineSetup />
            <TrayRows />
          </div>
        </Show>
        <div class="cmp-surface">
          <ComposerList draftKey={key()} />
          <Show when={composerFlash() && !composerList()}>
            <div class="cmp-flash-wrap">
              <div class="cmp-popover cmp-flash" role="status">
                <Show when={composerFlash() === "escape"} fallback={<>Draft stashed · <kbd class="cmp-keycap">{stashKeys}</kbd> to view</>}>
                  Press <kbd class="cmp-keycap">Esc</kbd> again to clear
                </Show>
              </div>
            </div>
          </Show>
          <div
            class="cmp-card"
            data-intern={intern() ? "true" : undefined}
            data-slim={slim() ? "true" : undefined}
            data-drop={(dragging()) ? "true" : "false"}
            data-drop-label="Drop files to attach"
            onMouseDown={(event) => {
              // Padding and the toolbar's empty space belong to the text field.
              const target = event.target as HTMLElement;
              if (target === event.currentTarget || target.classList.contains("cmp-toolbar") || target.classList.contains("cmp-editor")) {
                event.preventDefault();
                editor?.focus();
              }
            }}
          >
            <Editor
              draftKey={key()}
              placeholder={editing() ? "Edit queued message" : composerList()?.kind === "history" ? "Search sent messages…" : intern() ? (intern()!.lead ? "Ask Lead…" : "Message your Intern…") : started() ? "Ask anything, @ files, / commands or sessions" : "Describe what you want to build, @ files, / commands or sessions"}
              suppressSuggestion={editing() || !!composerList()}
              onSubmit={(steer) => send(steer)}
              onModifiedSubmit={modifiedSubmit}
              onKeyDown={onKeyDown}
              onPasteFiles={stage}
              onWorkspaceCommand={(row) => runWorkspaceCommand(row.command, openModelPicker)}
              ref={(api) => (editor = api)}
            />
            <PastedKeys draftKey={key()} replace={(token, text) => editor?.replace(token, text)} />
            <div class="cmp-toolbar">
              <div class="cmp-toolbar-lead">
                <Show when={!intern()} fallback={
                  <>
                    <button type="button" class="cmp-key" aria-label="Attach images or files" title="Attach images or files" onClick={() => fileInput?.click()}><Icon name="plus" size={14} /></button>
                    <Show when={!slim()}><PluginsButton /></Show>
                  </>
                }>
                  <AddMenu onAttach={() => fileInput?.click()} />
                  <Show when={!cloudTarget()} fallback={<CloudAccess />}><AccessPicker /></Show>
                  <PlanChip />
                  <PluginsButton />
                </Show>
              </div>
              <Show when={!slim()}>
                <div class="cmp-toolbar-trail">
                  <StashButton draftKey={key()} />
                  <ModelPill />
                </div>
              </Show>
              <div class="cmp-toolbar-end">
                <Show when={!cloudTarget() && !slim()}>
                  <ContextRing compact={compactOffered() && mode() === "send" ? { blocked: blocked(), run: () => void compactChat() } : undefined} />
                </Show>
                <Microphone draftKey={key()} />
                <SendKey
                  mode={mode()}
                  blocked={cloudTarget() ? cloudSendBlocked() : blocked()}
                  empty={!editing() && !hasContent()}
                  stopping={!!view.selectedChatId && !!composer.interrupting[view.selectedChatId]}
                  label={sendLabel()}
                  onSend={() => send(false)}
                  onStop={() => void interrupt()}
                />
              </div>
            </div>
          </div>
        </div>
        <input
          ref={fileInput}
          type="file"
          multiple
          hidden
          aria-hidden="true"
          tabindex={-1}
          onChange={(event) => {
            const files = Array.from(event.currentTarget.files ?? []);
            event.currentTarget.value = "";
            if (files.length) stage(files);
            editor?.focus();
          }}
        />
      </div>
    </>
  );
}

function ArchivedFooter() {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const unarchive = async () => {
    const chat = selectedChat();
    if (!chat) return;
    setBusy(true);
    setError(null);
    try {
      await rpc.call(M.MUTATE, { op: "setChatArchived", chatId: chat.id, archived: false, targetDeviceId: chat.deviceId });
    } catch (e) {
      setError(`Unarchive failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="cmp-archived" role="status">
      <Icon name="archive-minimalistic" size={16} style={{ color: "var(--text-muted)" }} />
      <div class="cmp-archived-text">
        <span>This chat is archived.</span>
        <Show when={error()}><span class="cmp-archived-error">{error()}</span></Show>
      </div>
      <button type="button" aria-label="Unarchive thread" disabled={busy() || state.connection.kind !== "connected"} onClick={() => void unarchive()}>
        {busy() ? "Unarchiving…" : "Unarchive"}
      </button>
    </div>
  );
}
