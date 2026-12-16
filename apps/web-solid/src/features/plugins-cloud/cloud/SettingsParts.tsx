// What the cloud settings pages share: text fields, the save bar, and what to do when a setting changed elsewhere.
import { createEffect, Show } from "solid-js";
import { Action } from "../ui";
import "./settings-pages.css";

export function Message(props: { children?: string | null; error?: boolean }) {
  return <Show when={props.children}>{text => <p class="cs-message" data-error={props.error ? "true" : undefined} role={props.error ? "alert" : "status"}>{text()}</p>}</Show>;
}

export function ScriptField(props: { label: string; value: string; onInput: (value: string) => void; placeholder?: string; readOnly?: boolean; prose?: boolean; rows?: number }) {
  return (
    <textarea class="cs-script" data-prose={props.prose ? "true" : undefined} rows={props.rows ?? 6} aria-label={props.label} placeholder={props.placeholder} spellcheck={props.prose ? "true" : "false"}
      autocapitalize="off" autocomplete="off" readonly={props.readOnly} value={props.value} onInput={event => props.onInput(event.currentTarget.value)} />
  );
}

/** Stays in view while there is something to save. Ctrl or Cmd+S saves too. */
export function SaveBar(props: { dirty: boolean; busy: boolean; blocked?: boolean; onReset: () => void; onSave: () => void }) {
  createEffect(() => props.dirty && !props.busy, ready => {
    if (!ready) return;
    const key = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== "s") return;
      event.preventDefault();
      if (!props.blocked) props.onSave();
    };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  });
  // Closing the tab would lose what is in the fields; moving between pages keeps it.
  createEffect(() => props.dirty, dirty => {
    if (!dirty) return;
    const leaving = (event: BeforeUnloadEvent) => event.preventDefault();
    addEventListener("beforeunload", leaving);
    return () => removeEventListener("beforeunload", leaving);
  });
  return (
    <Show when={props.dirty}>
      <div class="cs-savebar" role="region" aria-label="Unsaved changes">
        <span>Unsaved changes</span>
        <Action disabled={props.busy} onClick={() => props.onReset()}>Reset</Action>
        <Action primary busy={props.busy} disabled={props.blocked} onClick={() => props.onSave()}>Save</Action>
      </div>
    </Show>
  );
}

/** Both sides changed the same fields: nothing is saved until the person picks. */
export function ConflictStrip(props: { fields: string[]; onMine: () => void; onSaved: () => void }) {
  return (
    <Show when={props.fields.length}>
      <div class="cs-conflict" role="alert">
        <span>Someone saved a new version that also changes {props.fields.join(", ")}. Your text is still here.</span>
        <Action onClick={() => props.onSaved()}>Use the saved version</Action>
        <Action primary onClick={() => props.onMine()}>Keep mine</Action>
      </div>
    </Show>
  );
}
