// The Actions section of the session info card and its editor (crates/ui/src/shell/session_info.rs, actions_ui.rs).
import { Icon } from "@/ui/Icon";
import { Button, Dialog } from "@/ui/primitives";
import { createMemo, createSignal, For, Show } from "solid-js";
import { ACTION_ICONS, actionGlyph, actionsContext, actionsStatus, canRun, closeEditor, closeEnvironment, deleteEditorAction, editor, environmentEditor, openEditor, openEnvironment, retryActions, runAction, saveEditor, saveEnvironment, snapshotOf, updateEditor, updateEnvironment, } from "./actions";
import type { ProjectAction } from "./types";

/** The action's name, saying when it runs by itself. */
const actionLabel = (action: ProjectAction) =>
  action.runOnWorktreeCreate ? `${action.name} (setup)` : action.runOnWorktreeRemove ? `${action.name} (teardown)` : action.name;

/**
 * The selected chat's project actions: a header with the count, a row per action (click runs it,
 * the gear edits it), imports from zuse.json, then Add action. Renders nothing outside a project
 * or when the host does not support actions.
 */
export function ProjectActions(props: {
  onRun?: () => void;
  /** Desktop's environment summary starts the section folded and remembers the fold while the app runs. */
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const context = createMemo(() => actionsContext());
  const status = () => actionsStatus(context());
  const visible = () => !!context() && status()?.state !== "unsupported";
  const snapshot = () => snapshotOf(status());
  const actions = () => snapshot()?.actions ?? [];
  const [open, setOpen] = createSignal(() => props.defaultOpen ?? true);
  return (
    <Show when={visible()}>
      <section class="pj-actions" aria-label="Project actions">
        <button
          type="button"
          class="pj-actions-head"
          aria-expanded={(open()) ? "true" : "false"}
          aria-label={actions().length ? `Actions, ${actions().length}` : "Actions"}
          onClick={() => {
            setOpen((v) => !v);
            props.onOpenChange?.(open());
          }}
        >
          <Icon name="action-play" size={16} class="pj-glyph" />
          <span>Actions</span>
          <span class="pj-actions-trail">
            <Show when={actions().length}>
              <span class="pj-actions-count">{actions().length}</span>
            </Show>
            <Icon name="alt-arrow-right" size={12} class="pj-actions-chevron" />
          </span>
        </button>
        <Show when={open()}>
          <Show when={status()?.state === "loading" || !status()}>
            <div class="pj-action-note">Loading actions…</div>
          </Show>
          <Show when={status()?.state === "unavailable" && (status() as { message: string }).message}>
            {(message) => (
              <>
                <div class="pj-action-note" role="alert">
                  {message()}
                </div>
                <button type="button" class="pj-action-link" onClick={() => retryActions()}>
                  Retry
                </button>
              </>
            )}
          </Show>
          <Show when={status()?.state !== "loading" && status()}>
            <For each={actions()}>
              {(action) => (
                <div class="pj-action-row">
                  <button
                    type="button"
                    class="pj-action-run"
                    disabled={!canRun(status())}
                    aria-label={`Run ${action.name}`}
                    title={action.command}
                    onClick={() => {
                      props.onRun?.();
                      void runAction(action);
                    }}
                  >
                    <Icon name={actionGlyph(action.icon)} size={16} class="pj-glyph" />
                    <span class="pj-action-name">{actionLabel(action)}</span>
                  </button>
                  <button
                    type="button"
                    class="pj-action-edit"
                    aria-label={`Edit action ${action.name}`}
                    title="Edit action"
                    onClick={() => openEditor(action)}
                  >
                    <Icon name="settings-minimalistic" size={14} />
                  </button>
                </div>
              )}
            </For>
            <For each={snapshot()?.importableActions ?? []}>
              {(draft) => (
                <div class="pj-action-row">
                  <button type="button" class="pj-action-run" aria-label={`Import ${draft.name}`} onClick={() => openEditor(undefined, draft)}>
                    <Icon name={actionGlyph(draft.icon)} size={16} class="pj-glyph" />
                    <span class="pj-action-name">{draft.name}</span>
                    <span class="pj-action-import">Import</span>
                  </button>
                </div>
              )}
            </For>
            <Show when={snapshot()?.projectFileIssue}>{(issue) => <div class="pj-action-note">{issue()}</div>}</Show>
            <button type="button" class="pj-action-link" onClick={() => openEditor()}>
              Add action
            </button>
            <Show when={snapshot()?.environment}>
              <button type="button" class="pj-action-link" onClick={() => openEnvironment()}>
                Worktree environment
              </button>
            </Show>
          </Show>
        </Show>
      </section>
    </Show>
  );
}

/** The dialogs the section opens. Mounted outside the summary card, which closes when a dialog takes focus. */
export function ActionDialogs() {
  return (
    <>
      <EnvironmentEditor />
      <ActionEditor />
    </>
  );
}

/** What each new worktree of the project gets: ports, copied files, and the setup and teardown actions. */
function EnvironmentEditor() {
  const current = () => environmentEditor();
  const snapshot = () => snapshotOf(actionsStatus(actionsContext()));
  const settings = () => snapshot()?.environment;
  const automatic = () => [
    { label: "Setup", action: snapshot()?.actions.find((a) => a.runOnWorktreeCreate), draft: { icon: "configure", runOnWorktreeCreate: true } as const },
    { label: "Teardown", action: snapshot()?.actions.find((a) => a.runOnWorktreeRemove), draft: { icon: "configure", runOnWorktreeRemove: true } as const },
  ];
  return (
    <Dialog
      open={!!current() && !editor()}
      onOpenChange={(open) => !open && !editor() && !current()?.saving && closeEnvironment()}
      title="Worktree environment"
      description="Used for each new worktree of this project."
    >
      <Show when={current()}>
        {(draft) => (
          <form
            class="pj-editor"
            onSubmit={(event) => {
              event.preventDefault();
              void saveEnvironment();
            }}
          >
            <label class="pj-field-label" for="pj-env-ports">
              Ports per worktree
            </label>
            <input
              id="pj-env-ports"
              class="pj-field"
              inputmode="numeric"
              value={draft().portCount}
              disabled={draft().saving}
              onInput={(e) => updateEnvironment({ portCount: e.currentTarget.value, error: null })}
            />
            <label class="pj-field-label" for="pj-env-files">
              Files to copy
            </label>
            <textarea
              id="pj-env-files"
              class="pj-field pj-field-command"
              value={draft().copyFiles}
              placeholder={".env\n.env.local"}
              spellcheck="false"
              disabled={draft().saving}
              onInput={(e) => updateEnvironment({ copyFiles: e.currentTarget.value, error: null })}
            />
            <div class="pj-field-hint">One path per line. Only files Git ignores are copied.</div>
            <For each={automatic()}>
              {(row) => (
                <>
                  <span class="pj-field-label">{row.label}</span>
                  <button
                    type="button"
                    class="pj-field pj-field-action"
                    aria-label={row.action ? `Edit ${row.label.toLowerCase()} action` : `Add ${row.label.toLowerCase()} action`}
                    title={row.action?.command}
                    disabled={draft().saving}
                    onClick={() => openEditor(row.action, row.draft)}
                  >
                    <Show when={row.action} fallback={<span class="pj-field-empty">Add action</span>}>
                      {(action) => (
                        <>
                          <Icon name={actionGlyph(action().icon)} size={16} class="pj-glyph" />
                          <span>{action().name}</span>
                          <code>{action().command.split("\n")[0]}</code>
                        </>
                      )}
                    </Show>
                  </button>
                </>
              )}
            </For>
            <Show when={draft().error}>
              <div class="pj-editor-error" role="alert">
                {draft().error}
              </div>
            </Show>
            <div class="pj-editor-footer">
              <div>
                <Show when={settings()?.saved && settings()?.inProjectFile}>
                  <Button variant="ghost" disabled={draft().saving} onClick={() => void saveEnvironment(true)}>
                    Use zuse.json
                  </Button>
                </Show>
              </div>
              <div>
                <Button variant="ghost" onClick={() => closeEnvironment()}>
                  Cancel
                </Button>
                <Button type="submit" variant="primary" disabled={draft().saving}>
                  {draft().saving ? "Saving…" : "Save"}
                </Button>
              </div>
            </div>
          </form>
        )}
      </Show>
    </Dialog>
  );
}

/** Add, edit and delete one action. */
export function ActionEditor() {
  const current = () => editor();
  return (
    <>
      <Dialog
        open={!!current() && !current()!.confirmDelete}
        onOpenChange={(open) => !open && !current()?.saving && closeEditor()}
        title={current()?.actionId ? "Edit action" : "Add action"}
      >
        <Show when={current()}>
          {(draft) => (
            <form
              class="pj-editor"
              onSubmit={(event) => {
                event.preventDefault();
                void saveEditor();
              }}
            >
              <label class="pj-field-label" for="pj-action-name">
                Name
              </label>
              <input
                id="pj-action-name"
                class="pj-field"
                value={draft().name}
                placeholder="Action name"
                autofocus
                disabled={draft().saving}
                onInput={(e) => updateEditor({ name: e.currentTarget.value, error: null })}
              />
              <label class="pj-field-label" for="pj-action-command">
                Command
              </label>
              <textarea
                id="pj-action-command"
                class="pj-field pj-field-command"
                value={draft().command}
                placeholder="Command"
                spellcheck="false"
                disabled={draft().saving}
                onInput={(e) => updateEditor({ command: e.currentTarget.value, error: null })}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                    e.preventDefault();
                    void saveEditor();
                  }
                }}
              />
              <span class="pj-field-label" id="pj-action-icon-label">
                Icon
              </span>
              <div class="pj-icons" role="radiogroup" aria-labelledby="pj-action-icon-label">
                <For each={ACTION_ICONS}>
                  {(choice) => (
                    <button
                      type="button"
                      role="radio"
                      class="pj-icon-choice"
                      aria-checked={(draft().icon === choice.icon) ? "true" : "false"}
                      aria-label={choice.label}
                      title={choice.label}
                      onClick={() => updateEditor({ icon: choice.icon })}
                    >
                      <Icon name={actionGlyph(choice.icon)} size={16} />
                    </button>
                  )}
                </For>
              </div>
              <button
                type="button"
                role="checkbox"
                class="pj-check"
                aria-checked={(draft().runOnWorktreeCreate) ? "true" : "false"}
                onClick={() => updateEditor({ runOnWorktreeCreate: !draft().runOnWorktreeCreate, runOnWorktreeRemove: false })}
              >
                <span class="pj-check-box">
                  <Show when={draft().runOnWorktreeCreate}>
                    <Icon name="check" size={12} />
                  </Show>
                </span>
                Run automatically on worktree creation
              </button>
              {/* An older host would drop the choice without a word. */}
              <Show when={snapshotOf(actionsStatus(actionsContext()))?.environment}>
                <button
                  type="button"
                  role="checkbox"
                  class="pj-check pj-check-next"
                  aria-checked={(draft().runOnWorktreeRemove) ? "true" : "false"}
                  onClick={() => updateEditor({ runOnWorktreeRemove: !draft().runOnWorktreeRemove, runOnWorktreeCreate: false })}
                >
                  <span class="pj-check-box">
                    <Show when={draft().runOnWorktreeRemove}>
                      <Icon name="check" size={12} />
                    </Show>
                  </span>
                  Run automatically on worktree removal
                </button>
              </Show>
              <Show when={draft().error}>
                <div class="pj-editor-error" role="alert">
                  {draft().error}
                </div>
              </Show>
              <div class="pj-editor-footer">
                <div>
                  <Show when={draft().actionId}>
                    <Button variant="danger" disabled={draft().saving} onClick={() => updateEditor({ confirmDelete: true })}>
                      Delete action
                    </Button>
                  </Show>
                </div>
                <div>
                  <Button variant="ghost" onClick={() => closeEditor()}>
                    Cancel
                  </Button>
                  <Button type="submit" variant="primary" disabled={draft().saving}>
                    {draft().saving ? "Saving…" : "Save action"}
                  </Button>
                </div>
              </div>
            </form>
          )}
        </Show>
      </Dialog>
      <Dialog
        open={!!current()?.confirmDelete}
        onOpenChange={(open) => !open && !current()?.saving && updateEditor({ confirmDelete: false })}
        title="Delete action?"
        description={`“${current()?.name.trim() ?? ""}” will be permanently deleted.`}
        footer={
          <>
            <Button variant="ghost" onClick={() => updateEditor({ confirmDelete: false })}>
              Cancel
            </Button>
            <Button variant="danger" disabled={current()?.saving} onClick={() => void deleteEditorAction()}>
              {current()?.saving ? "Deleting…" : "Delete"}
            </Button>
          </>
        }
      />
    </>
  );
}
