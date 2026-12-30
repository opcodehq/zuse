// The prompt editor: an auto-growing textarea with `@` file and `/` command completion above the card.
import { state } from "@/core/store";
import { view } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { createEffect, createMemo, createSignal, For, Match, onSettled, Show, Switch } from "solid-js";
import { pref } from "../settings/prefs";
import { Glyph } from "./assets";
import { draftSpace, resolve, targetDeviceId } from "./catalog";
import { completionScope, searchFiles, slashCatalog, slashRows, tokenAt, type FileMatch, type SlashRow, type Token } from "./completion";
import { attachmentsFor, composer, draftFor, setDraft } from "./drafts";
import { completeShortcode, emojiSuggestions, emojiTrigger, type EmojiTrigger } from "./emoji";
import { coarsePointer, enterHint, enterInput, enterSends, forgetKeys, noteKey, notePointer } from "./enterKey";
import { withTokens } from "./pastedKeys";
import { dismissPromptSuggestion, resolvePromptSuggestion } from "./promptSuggestion";
import { loadDetector, splitKeys } from "./sensitive/wasm";

export interface EditorApi {
  focus(): void;
  textarea(): HTMLTextAreaElement | undefined;
  /** Pastes text at the caret, with a token for each key in it. */
  paste(text: string): void;
  /** Swaps a key's token for other text. */
  replace(token: string, text: string): void;
}

export interface EditorProps {
  draftKey: string;
  placeholder: string;
  disabled?: boolean;
  suppressSuggestion?: boolean;
  onSubmit: (steer: boolean) => void;
  onModifiedSubmit: () => void;
  onKeyDown?: (event: KeyboardEvent) => boolean;
  onPasteFiles: (files: File[]) => void;
  onWorkspaceCommand: (row: Extract<SlashRow, { kind: "workspace" }>) => void;
  ref?: (api: EditorApi) => void;
}

type Completion =
  | { kind: "mention"; token: Token; loading: boolean; error?: string; rows: FileMatch[] }
  | { kind: "slash"; token: Token; loading: boolean; error?: string; rows: SlashRow[] };

const nativeSizing = typeof CSS !== "undefined" && CSS.supports("field-sizing", "content");

export function Editor(props: EditorProps) {
  let textarea: HTMLTextAreaElement | undefined;
  let listbox: HTMLDivElement | undefined;
  const [caret, setCaret] = createSignal(0);
  const [completion, setCompletion] = createSignal<Completion | null>(null);
  const [active, setActive] = createSignal(0);
  const [dismissed, setDismissed] = createSignal<string | null>(null);
  const [focused, setFocused] = createSignal(false);
  const text = () => draftFor(props.draftKey).text;
  const listId = `composer-completion-${Math.random().toString(36).slice(2)}`;
  const promptSuggestion = createMemo(() => {
    const draft = draftFor(props.draftKey);
    const chatId = view.selectedChatId;
    return resolvePromptSuggestion({
      enabled: pref("promptSuggestions"),
      suppressed: !!props.disabled || !!props.suppressSuggestion || composer.sending,
      chatId,
      session: chatId ? state.sessions[chatId] : undefined,
      draftText: draft.text,
      hasAttachments: attachmentsFor(props.draftKey).length > 0,
      hasAnnotations: !!draft.annotations?.length,
    });
  });
  const acceptPromptSuggestion = () => {
    const suggestion = promptSuggestion();
    if (!suggestion || text().length > 0) return;
    setDraft(props.draftKey, { text: suggestion.text });
    setCaretAfter(suggestion.text.length);
  };

  onSettled(() => void loadDetector().catch(() => {}));
  onSettled(() => { void (props.ref?.({ focus: () => textarea?.focus(), textarea: () => textarea, paste: (text) => void paste(text), replace })); });

  // With field-sizing the browser grows the textarea itself. The fallback below collapses the box to measure it. On
  // Android that moves the caret out of view, and the browser scrolls the page and the transcript to follow it.
  const resize = () => {
    if (!textarea || nativeSizing) return;
    textarea.style.height = "auto";
    textarea.style.height = `${Math.min(textarea.scrollHeight, parseFloat(getComputedStyle(textarea).maxHeight))}px`;
  };
  createEffect(text, () => queueMicrotask(resize));

  const token = createMemo(() => (focused() ? tokenAt(text(), caret()) : null));
  let seq = 0;
  createEffect(token, (t) => {
    const cleanups: (() => void)[] = [];
    const id = ++seq;
    if (!t || dismissed() === `${t.start}:${t.kind}`) return void (setCompletion(null));
    setDismissed(null);
    const scope = completionScope(view.selectedChatId, draftSpace()?.id);
    const target = targetDeviceId();
    if (t.kind === "mention") {
      if (!scope) return void (setCompletion({ kind: "mention", token: t, loading: false, rows: [] }));
      setCompletion((prev) => ({ kind: "mention", token: t, loading: true, rows: prev?.kind === "mention" ? prev.rows : [] }));
      const timer = setTimeout(() => {
        searchFiles(t.query, scope, target).then(
          (rows) => id === seq && setCompletion({ kind: "mention", token: t, loading: false, rows: rows.slice(0, 50) }),
          (error) => id === seq && setCompletion({ kind: "mention", token: t, loading: false, rows: [], error: error instanceof Error ? error.message : "File search failed" }),
        );
      }, 60);
      cleanups.push(() => clearTimeout(timer));
    } else {
      const harness = resolve().harness;
      const inChat = !!view.selectedChatId;
      if (!harness) return void (setCompletion({ kind: "slash", token: t, loading: false, rows: slashRows([], [], inChat, t.query) }));
      setCompletion((prev) => ({ kind: "slash", token: t, loading: true, rows: prev?.kind === "slash" ? prev.rows : slashRows([], [], inChat, t.query) }));
      slashCatalog(harness, scope, target).then((result) => {
        if (id !== seq) return;
        setCompletion({ kind: "slash", token: t, loading: false, error: result.error, rows: slashRows(result.commands, result.skills, inChat, t.query) });
      });
    }
    setActive(0);

    return () => cleanups.forEach(cleanup => cleanup());
  });

  // Emoji suggestions when no `@` or `/` token owns the caret.
  const [emojiActive, setEmojiActive] = createSignal(0);
  const [emojiDismissed, setEmojiDismissed] = createSignal<string | null>(null);
  const trigger = createMemo((): EmojiTrigger | null => {
    if (!focused() || token()) return null;
    const t = emojiTrigger(text(), caret());
    return t && emojiDismissed() !== `${t.start}:${t.query}` ? t : null;
  });
  const emojiRows = createMemo(() => {
    const t = trigger();
    return t ? emojiSuggestions(t.query) : [];
  });
  createEffect(emojiRows, () => { void (setEmojiActive(0)); });
  const acceptEmoji = (index = emojiActive()) => {
    const t = trigger();
    const row = emojiRows()[index];
    if (!t || !row) return;
    const { next, at } = replaceRange(t.start, t.end, row.emoji);
    setDraft(props.draftKey, { text: next });
    setCaretAfter(at);
  };

  const rowCount = () => completion()?.rows.length ?? 0;
  createEffect(active, (index) => { void (listbox?.querySelector(`[data-index="${index}"]`)?.scrollIntoView({ block: "nearest" })); });

  const replaceRange = (start: number, end: number, insert: string) => {
    const value = text();
    const next = value.slice(0, start) + insert + value.slice(end);
    const at = start + insert.length;
    return { next, at };
  };

  const accept = (index = active()) => {
    const c = completion();
    if (!c) return;
    const draft = draftFor(props.draftKey);
    if (c.kind === "mention") {
      const row = c.rows[index];
      if (!row) return;
      const token = `@${row.path}${row.isDir && !row.path.endsWith("/") ? "/" : ""}`;
      const { next, at } = replaceRange(c.token.start, c.token.end, `${token} `);
      setDraft(props.draftKey, { text: next, mentions: [...draft.mentions.filter((m) => m.token !== token), { token, path: row.path, isDir: row.isDir }] });
      setCaretAfter(at);
    } else {
      const row = c.rows[index];
      if (!row) return;
      if (row.kind === "workspace") {
        const { next, at } = replaceRange(c.token.start, c.token.end, "");
        setDraft(props.draftKey, { text: next.trimStart() === "" ? "" : next });
        setCaretAfter(Math.min(at, next.length));
        setCompletion(null);
        // After the caret returns, so a picker the command opens keeps focus.
        const run = props.onWorkspaceCommand;
        queueMicrotask(() => run(row));
        return;
      }
      if (row.kind === "skill") {
        const token = `$${row.name}`;
        const { next, at } = replaceRange(c.token.start, c.token.end, `${token} `);
        setDraft(props.draftKey, { text: next, skills: [...draft.skills.filter((s) => s.token !== token), { token, skill: row.skill }] });
        setCaretAfter(at);
      } else {
        const { next, at } = replaceRange(c.token.start, c.token.end, `/${row.name} `);
        setDraft(props.draftKey, { text: next });
        setCaretAfter(at);
      }
    }
    setCompletion(null);
  };

  const setCaretAfter = (at: number) =>
    queueMicrotask(() => {
      if (!textarea) return;
      textarea.focus();
      textarea.setSelectionRange(at, at);
      setCaret(at);
    });

  const syncCaret = () => textarea && setCaret(textarea.selectionStart ?? 0);

  // Ctrl+Shift+V pastes a key as the text it is. The paste event that follows doesn't say which keys were held.
  let plainPaste = false;
  /** Writes over the selection the way typing does, so the browser can undo it. */
  const insert = (value: string) => {
    if (!textarea) return;
    textarea.focus();
    if (document.execCommand(value ? "insertText" : "delete", false, value)) return;
    textarea.setRangeText(value, textarea.selectionStart, textarea.selectionEnd, "end");
    textarea.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const paste = async (value: string) => {
    // Without the detector a paste is only text, as it always was.
    await loadDetector().catch(() => {});
    const found = withTokens(splitKeys(value) ?? [], draftFor(props.draftKey));
    if (found) setDraft(props.draftKey, { keys: [...(draftFor(props.draftKey).keys ?? []), ...found.keys] });
    insert(found?.text ?? value);
  };
  const replace = (token: string, value: string) => {
    const at = text().indexOf(token);
    if (!textarea || at < 0) return;
    textarea.setSelectionRange(at, at + token.length);
    insert(value);
  };
  /** Backspace after a key's token takes all of it. */
  const selectTokenBeforeCaret = () => {
    const at = textarea?.selectionStart ?? 0;
    if (!textarea || at !== textarea.selectionEnd) return;
    const key = draftFor(props.draftKey).keys?.find((key) => text().slice(0, at).endsWith(key.token));
    if (key) textarea.setSelectionRange(at - key.token.length, at);
  };

  const onKeyDown = (event: KeyboardEvent) => {
    noteKey(event);
    plainPaste = event.shiftKey && (event.metaKey || event.ctrlKey) && event.code === "KeyV";
    if (event.key === "Backspace" && !event.isComposing) selectTokenBeforeCaret();
    const emojiCount = emojiRows().length;
    if (emojiCount && !event.isComposing) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        setEmojiActive((i) => (i + (event.key === "ArrowDown" ? 1 : -1) + emojiCount) % emojiCount);
        return;
      }
      if ((event.key === "Enter" || event.key === "Tab") && !event.shiftKey) {
        event.preventDefault();
        acceptEmoji();
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        const t = trigger();
        if (t) setEmojiDismissed(`${t.start}:${t.query}`);
        return;
      }
    }
    const c = completion();
    if (c && !event.isComposing) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        if (rowCount()) {
          event.preventDefault();
          setActive((i) => (i + (event.key === "ArrowDown" ? 1 : -1) + rowCount()) % rowCount());
        }
        return;
      }
      if ((event.key === "Enter" || event.key === "Tab") && !event.shiftKey && rowCount()) {
        event.preventDefault();
        accept();
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setDismissed(`${c.token.start}:${c.kind}`);
        setCompletion(null);
        return;
      }
    }
    if (props.onKeyDown?.(event)) return;
    const suggestion = promptSuggestion();
    if (suggestion && !event.isComposing && event.keyCode !== 229) {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        dismissPromptSuggestion(suggestion.chatId, suggestion.turnId);
        return;
      }
      if (
        (event.key === "Tab" || event.key === "ArrowRight") &&
        !event.shiftKey &&
        !event.altKey &&
        !event.metaKey &&
        !event.ctrlKey
      ) {
        event.preventDefault();
        acceptPromptSuggestion();
        return;
      }
    }
    if (event.key === "Enter" && !event.isComposing && event.keyCode !== 229) {
      const mod = event.metaKey || event.ctrlKey;
      if (mod) {
        event.preventDefault();
        props.onModifiedSubmit();
      } else if (event.altKey) {
        event.preventDefault();
        props.onSubmit(false);
      } else if (!event.shiftKey && enterSends(pref("enterKey"), enterInput())) {
        event.preventDefault();
        props.onSubmit(false);
      }
    }
  };

  const onPaste = (event: ClipboardEvent) => {
    const files = Array.from(event.clipboardData?.files ?? []);
    if (files.length) {
      event.preventDefault();
      props.onPasteFiles(files);
      return;
    }
    const value = event.clipboardData?.getData("text/plain");
    const plain = plainPaste;
    plainPaste = false;
    if (!value || plain) return;
    // The browser pastes ordinary text itself.
    if (splitKeys(value)?.every((part) => part.name === undefined)) return;
    event.preventDefault();
    void paste(value);
  };

  return (
    <div class="cmp-editor" data-has-suggestion={promptSuggestion() ? "true" : undefined}>
      <textarea
        ref={textarea}
        class="cmp-input"
        rows={1}
        value={text()}
        placeholder={promptSuggestion()?.text ?? props.placeholder}
        aria-label={props.placeholder}
        aria-autocomplete="list"
        aria-expanded={(!!completion() || emojiRows().length > 0) ? "true" : "false"}
        aria-controls={emojiRows().length ? `${listId}-emoji` : completion() ? listId : undefined}
        aria-activedescendant={emojiRows().length ? `${listId}-emoji-${emojiActive()}` : completion() && rowCount() ? `${listId}-${active()}` : undefined}
        disabled={props.disabled}
        spellcheck={pref("spellCheck") ? "true" : "false"}
        autocorrect={pref("autoCorrect") ? "on" : "off"}
        enterkeyhint={enterHint(pref("enterKey"), coarsePointer())}
        onPointerDown={notePointer}
        onInput={(event) => {
          const input = event.currentTarget;
          const value = input.value;
          const caretAt = input.selectionStart ?? value.length;
          // Typing the closing colon of a known `:name:` swaps in the emoji.
          const done = (event as InputEvent).data === ":" ? completeShortcode(value, caretAt - 1) : null;
          if (done) {
            setDraft(props.draftKey, { text: value.slice(0, done.start) + done.emoji + value.slice(done.end) });
            setCaretAfter(done.start + done.emoji.length);
          } else setDraft(props.draftKey, { text: value });
          syncCaret();
          resize();
        }}
        onKeyDown={onKeyDown}
        onKeyUp={syncCaret}
        onClick={syncCaret}
        onSelect={syncCaret}
        onFocus={() => {
          setFocused(true);
          syncCaret();
        }}
        onBlur={() => {
          setFocused(false);
          forgetKeys();
        }}
        onPaste={onPaste}
      />
      <Show when={promptSuggestion()}>
        <button
          type="button"
          class="cmp-suggestion-tab"
          tabindex={-1}
          aria-label="Use suggested prompt"
          onPointerDown={(event) => event.preventDefault()}
          onClick={acceptPromptSuggestion}
        >
          ⇥ Tab
        </button>
      </Show>
      <Show when={emojiRows().length}>
        <div class="cmp-popup cmp-emoji" onMouseDown={(event) => event.preventDefault()}>
          <div class="cmp-popup-list" role="listbox" id={`${listId}-emoji`} aria-label="Emoji">
            <For each={emojiRows()}>
              {(row, index) => (
                <div
                  id={`${listId}-emoji-${index()}`}
                  class="cmp-row cmp-list-row"
                  role="option"
                  aria-selected={(emojiActive() === index()) ? "true" : "false"}
                  onMouseMove={() => setEmojiActive(index())}
                  onClick={() => acceptEmoji(index())}
                >
                  <span class="cmp-emoji-glyph" aria-hidden="true">{row.emoji}</span>
                  <span class="cmp-emoji-name">:{row.name}:</span>
                </div>
              )}
            </For>
          </div>
        </div>
      </Show>
      <Show when={completion()}>
        {(c) => (
          <div class="cmp-popup" data-kind={c().kind} onMouseDown={(event) => event.preventDefault()}>
            <Switch>
              <Match when={c().loading && c().rows.length === 0}>
                <div class="cmp-skeleton" role="status" aria-label="Loading">
                  <span class="skeleton" /><span class="skeleton" /><span class="skeleton" />
                </div>
              </Match>
              <Match when={c().error && c().rows.length === 0}>
                <div class="cmp-popup-empty" data-tone="danger">{c().error}</div>
              </Match>
              <Match when={c().rows.length === 0}>
                <div class="cmp-popup-empty">
                  {c().kind === "mention"
                    ? c().token.query
                      ? "No matching files"
                      : "No files available"
                    : c().token.query
                      ? "No matching commands or skills"
                      : "No commands or skills available"}
                </div>
              </Match>
              <Match when={c().rows.length > 0}>
                <Show when={c().kind === "mention"}>
                  <div class="cmp-menu-heading">Files</div>
                </Show>
                <div class="cmp-popup-list" role="listbox" id={listId} ref={listbox} aria-label={c().kind === "mention" ? "Files" : "Commands and skills"}>
                  <Show when={c().kind === "mention"} fallback={<SlashList rows={(c() as Extract<Completion, { kind: "slash" }>).rows} active={active()} listId={listId} onHover={setActive} onPick={accept} />}>
                    <For each={(c() as Extract<Completion, { kind: "mention" }>).rows}>
                      {(row, index) => {
                        const slash = row.path.replace(/\/$/, "").lastIndexOf("/");
                        const name = slash >= 0 ? row.path.slice(slash + 1) : row.path;
                        const dir = slash >= 0 ? row.path.slice(0, slash) : "";
                        return (
                          <div
                            id={`${listId}-${index()}`}
                            class="cmp-row"
                            role="option"
                            data-index={index()}
                            aria-selected={(active() === index()) ? "true" : "false"}
                            onMouseMove={() => setActive(index())}
                            onClick={() => accept(index())}
                          >
                            <Icon name={row.isDir ? "folder" : "document"} size={14} />
                            <span class="cmp-row-name">{name}</span>
                            <span class="cmp-row-detail">{dir}</span>
                          </div>
                        );
                      }}
                    </For>
                  </Show>
                </div>
              </Match>
            </Switch>
          </div>
        )}
      </Show>
    </div>
  );
}

function SlashList(props: { rows: SlashRow[]; active: number; listId: string; onHover: (index: number) => void; onPick: (index: number) => void }) {
  return (
    <For each={props.rows}>
      {(row, index) => (
        <div
          id={`${props.listId}-${index()}`}
          class="cmp-row cmp-slash-row"
          role="option"
          data-index={index()}
          aria-selected={(props.active === index()) ? "true" : "false"}
          onMouseMove={() => props.onHover(index())}
          onClick={() => props.onPick(index())}
        >
          <Show when={row.kind === "skill"}>
            <Glyph name="skill" size={14} class="cmp-skill-icon" />
          </Show>
          <span class="cmp-slash-name">{row.kind === "skill" ? row.name : `/${row.name}`}</span>
          <span class="cmp-row-detail cmp-slash-desc">{row.kind === "command" && row.hint ? `${row.description} ${row.hint}`.trim() : row.description}</span>
        </div>
      )}
    </For>
  );
}

export const localDeviceName = () => (state.localDeviceId ? state.devices[state.localDeviceId]?.name : undefined);
