// One repository's variables (crates/viewport/src/cloud_repositories/secrets): plain ones are saved with its setup,
// secrets are encrypted and write-only. Nothing here can show a secret again after it is sent.
import { Dialog, IconButton, Toggle } from "@/ui/primitives";
import { createMemo, createSignal, For, Show, untrack } from "solid-js";
import { Action, Badge, ConfirmDialog, Group, Note, Row, Segmented } from "../ui";
import { needsSecret, type ParsedEnv, parseEnv, type SecretRow, skippedLabel, validName, variableProblem } from "./environment-model";
import { bindSecret, deleteSecret, environment, fieldsOf, removeVariable, saveSecrets, scopeOf, setVariables, type SecretScope } from "./environments";
import { ScriptField } from "./SettingsParts";

type Open =
  | { kind: "add"; paste: boolean } | { kind: "secret"; row: SecretRow } | { kind: "variable"; name: string }
  | { kind: "delete-secret"; row: SecretRow } | { kind: "delete-variable"; name: string };

export function Variables(props: { id: string }) {
  const [scope, setScope] = createSignal<SecretScope>("shared");
  const [open, setOpen] = createSignal<Open | null>(null);
  const row = () => environment(props.id)!;
  const personal = () => row().personalAvailable && scope() === "personal";
  const current = (): SecretScope => (personal() ? "personal" : "shared");
  const secrets = createMemo(() => row().secrets.filter(secret => !row().personalAvailable || scopeOf(secret) === current()));
  // Plain variables belong to the shared setup; a repository that defines its own setup keeps them in its file.
  const managed = () => row().version?.source !== "project";
  const plainEditable = () => !managed() && row().version?.canEdit !== false;
  const variables = createMemo(() => (personal() ? [] : Object.entries(fieldsOf(props.id)?.environment ?? {})));
  const editable = () => personal() || row().canEditShared;
  const help = () => personal()
    ? "Personal: only chats you start receive these, and they win over shared secrets with the same name. Encrypted; agents never see the values."
    : row().personalAvailable ? "Shared: every member's chats in this repository get these. Secrets are encrypted and can't be read back."
      : "Given to this repository's setup commands, services and agent. Secrets are encrypted and can't be read back.";
  const close = () => setOpen(null);
  const opened = <K extends Open["kind"]>(kind: K) => { const value = open(); return value?.kind === kind ? (value as Extract<Open, { kind: K }>) : null; };
  return (
    <Group
      title="Variables"
      help={help()}
      action={<Show when={editable()} fallback={<Badge tone="outline">View only</Badge>}>
        <Action disabled={!!row().busy} onClick={() => setOpen({ kind: "add", paste: true })}>Paste .env</Action>
        <Action icon="plus" disabled={!!row().busy} onClick={() => setOpen({ kind: "add", paste: false })}>Add variables</Action>
      </Show>}
    >
      <Show when={row().personalAvailable}>
        <div class="pc-row"><Segmented label="Who gets these" value={scope()} onChange={setScope} items={[{ value: "shared", label: "Shared" }, { value: "personal", label: "Personal" }]} /></div>
      </Show>
      <For each={variables()} keyed={entry => entry[0]}>{entry => <PlainRow name={entry()[0]} value={entry()[1]} editable={plainEditable()} onEdit={() => setOpen({ kind: "variable", name: entry()[0] })} onDelete={() => setOpen({ kind: "delete-variable", name: entry()[0] })} />}</For>
      <For each={secrets()} keyed={secret => secret.secretId}>
        {secret => (
          <Row
            title={<span class="cs-mark"><span class="pc-mono">{secret().name}</span><Badge tone="outline">Secret</Badge></span>}
            description={`Encrypted · version ${secret().revision}${personal() ? " · only in chats you start" : fieldsOf(props.id)?.secretBindings.includes(secret().secretId) ? " · available to setup commands" : ""}`}
            action={<>
              <span class="cs-value" aria-label="Hidden value">••••••••</span>
              <Show when={editable()}>
                <IconButton icon="pen" size="sm" label={`Edit ${secret().name}`} disabled={!!row().busy} onClick={() => setOpen({ kind: "secret", row: secret() })} />
                <IconButton icon="trash-bin-minimalistic" size="sm" label={`Delete ${secret().name}`} disabled={!!row().busy} onClick={() => setOpen({ kind: "delete-secret", row: secret() })} />
              </Show>
            </>}
          />
        )}
      </For>
      <Show when={!variables().length && !secrets().length}><Note>{!row().secretsLoaded ? (row().loading ? "Loading variables…" : "Variables couldn't be loaded.") : personal() ? "No personal secrets yet." : "No shared variables yet."}</Note></Show>
      <Show when={!open() && row().secretError}>{error => <Note error>{error()}</Note>}</Show>
      <Show when={opened("add")}>{item => <AddDialog id={props.id} paste={item().paste} scope={current()} plain={!personal() && plainEditable()} onClose={close} />}</Show>
      <Show when={opened("secret")}>{item => <SecretDialog id={props.id} row={item().row} scope={current()} bindable={!personal() && plainEditable()} onClose={close} />}</Show>
      <Show when={opened("variable")}>{item => <VariableDialog id={props.id} name={item().name} onClose={close} />}</Show>
      <Show when={opened("delete-secret")}>
        {item => <ConfirmDialog title={`Delete ${item().row.name}?`} description="Running computers keep their current environment." confirmLabel="Delete" busy={row().busy === "secret"} onCancel={close} onConfirm={() => void deleteSecret(props.id, item().row).then(close)} />}
      </Show>
      <Show when={opened("delete-variable")}>
        {item => <ConfirmDialog title={`Delete ${item().name}?`} description="Running computers keep their current environment." confirmLabel="Delete" onCancel={close} onConfirm={() => { removeVariable(props.id, item().name); close(); }} />}
      </Show>
    </Group>
  );
}

function PlainRow(props: { name: string; value: string; editable: boolean; onEdit: () => void; onDelete: () => void }) {
  const [shown, setShown] = createSignal(false);
  return (
    <Row
      title={<span class="cs-mark"><span class="pc-mono">{props.name}</span><Badge>Variable</Badge></span>}
      description="Plain text · saved with this repository's setup"
      action={<>
        <span class="cs-value" data-shown={shown() ? "true" : undefined}><span>{shown() ? props.value || "(empty)" : "••••••••"}</span></span>
        <IconButton icon={shown() ? "eye-closed" : "eye"} size="sm" label={`${shown() ? "Hide" : "Show"} ${props.name}`} onClick={() => setShown(!shown())} />
        <Show when={props.editable}>
          <IconButton icon="pen" size="sm" label={`Edit ${props.name}`} onClick={() => props.onEdit()} />
          <IconButton icon="trash-bin-minimalistic" size="sm" label={`Delete ${props.name}`} onClick={() => props.onDelete()} />
        </Show>
      </>}
    />
  );
}

function AddDialog(props: { id: string; paste: boolean; scope: SecretScope; plain: boolean; onClose: () => void }) {
  const [paste, setPaste] = createSignal(untrack(() => props.paste));
  const [secret, setSecret] = createSignal(true);
  const [name, setName] = createSignal("");
  const [value, setValue] = createSignal("");
  const [text, setText] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const row = () => environment(props.id);
  const encrypted = () => secret() || !props.plain;
  const parsed = createMemo((): ParsedEnv => {
    if (paste()) return parseEnv(text());
    const key = name().trim();
    return !key ? { rows: [], skipped: [] } : validName(key) ? { rows: [[key, value()]], skipped: [] } : { rows: [], skipped: [1] };
  });
  const existing = (key: string) => (encrypted() ? !!row()?.secrets.some(saved => saved.name === key && scopeOf(saved) === props.scope) : key in (fieldsOf(props.id)?.environment ?? {}));
  const save = async (event: Event) => {
    event.preventDefault();
    const rows = parsed().rows;
    if (!rows.length) return setError("Add at least one NAME=value line.");
    if (encrypted()) {
      if (rows.some(([, content]) => !content)) return setError("Every secret needs a value.");
      const refused = await saveSecrets(props.id, rows, props.scope);
      if (!refused) return;
      if (!refused.length) return props.onClose();
      // Saved values leave the form; only the refused ones stay to try again.
      setError(row()?.secretError ?? "Couldn't save these secrets. Try again.");
      if (paste()) setText(rows.filter(([key]) => refused.includes(key)).map(([key, content]) => `${key}=${content}`).join("\n"));
      return;
    }
    const problem = rows.map(([key, content]) => { const found = variableProblem(key, content); return found && `${key}: ${found}`; }).find(Boolean);
    if (problem) return setError(problem);
    setVariables(props.id, rows);
    props.onClose();
  };
  const subtitle = () => (paste() ? "Paste a .env file. Every line becomes a row you can review before saving." : props.plain ? "One name and value. Turn Secret off for non-sensitive settings." : "Enter one name and value.");
  return (
    <Dialog open onOpenChange={next => { if (!next) props.onClose(); }} title={props.scope === "personal" ? "Add secrets" : "Add variables"} description={subtitle()}>
      <form class="pc-form" onSubmit={event => void save(event)}>
        <Show when={paste()} fallback={<>
          <input class="field pc-mono" aria-label="Name" placeholder="NAME, such as NPM_TOKEN" spellcheck="false" autocapitalize="off" autocomplete="off" value={name()} onInput={event => setName(event.currentTarget.value)} />
          <input class="field pc-mono" aria-label="Value" placeholder="Value" type={encrypted() ? "password" : "text"} spellcheck="false" autocomplete="off" value={value()} onInput={event => setValue(event.currentTarget.value)} />
        </>}>
          <ScriptField label=".env contents" rows={8} placeholder={"Paste your .env here\n\nDATABASE_URL=postgres://…\nNPM_TOKEN=npm_…"} value={text()} onInput={setText} />
          <Show when={parsed().rows.length}>
            <div class="cs-preview" aria-label="Variables to save">
              <For each={parsed().rows} keyed={entry => entry[0]}>{entry => <div><span class="pc-mono pc-truncate pc-grow">{entry()[0]}</span><Show when={existing(entry()[0])}><span class="pc-muted">Replaces</span></Show></div>}</For>
            </div>
          </Show>
        </Show>
        <Show when={parsed().skipped.length}><span class="cs-message">{paste() ? skippedLabel(parsed().skipped) : "Names use letters, digits and _, and don't start with a digit."}</span></Show>
        <Show when={props.plain}>
          <div class="cs-option"><span><span>Secret</span><small>{secret() ? "Encrypted; can't be read back" : "Plain text, saved with setup"}</small></span><Toggle label="Secret" checked={secret()} onChange={setSecret} /></div>
          <Show when={!secret() && parsed().rows.find(([key]) => needsSecret(key))}>{entry => <span class="cs-message">{entry()[0]} looks like a credential. Keep Secret on for it.</span>}</Show>
        </Show>
        <Show when={error()}>{message => <p class="pc-form-error" role="alert">{message()}</p>}</Show>
        <div class="cs-end">
          <button type="button" class="pc-link-button" onClick={() => { setPaste(!paste()); setError(null); }}>{paste() ? "Add one by one" : "Paste a .env instead"}</button>
          <span class="pc-grow" />
          <Action onClick={() => props.onClose()}>Cancel</Action>
          <Action primary type="submit" busy={row()?.busy === "secret"}>{parsed().rows.length > 1 ? `Save ${parsed().rows.length} variables` : "Save"}</Action>
        </div>
      </form>
    </Dialog>
  );
}

function SecretDialog(props: { id: string; row: SecretRow; scope: SecretScope; bindable: boolean; onClose: () => void }) {
  const saved = () => fieldsOf(props.id)?.secretBindings.includes(props.row.secretId) ?? false;
  const [value, setValue] = createSignal("");
  const [replace, setReplace] = createSignal(untrack(() => !props.bindable));
  const [bound, setBound] = createSignal(untrack(saved));
  const [error, setError] = createSignal<string | null>(null);
  const save = async (event: Event) => {
    event.preventDefault();
    if (replace()) {
      if (!value()) return setError("Enter the new value.");
      const refused = await saveSecrets(props.id, [[props.row.name, value()]], props.scope);
      if (!refused) return;
      if (refused.length) return setError(environment(props.id)?.secretError ?? "Couldn't save this secret. Try again.");
    }
    if (props.bindable && bound() !== saved()) bindSecret(props.id, props.row.secretId, bound());
    props.onClose();
  };
  return (
    <Dialog open onOpenChange={next => { if (!next) props.onClose(); }} title={props.row.name} description={`Encrypted · version ${props.row.revision}`}>
      <form class="pc-form" onSubmit={event => void save(event)}>
        <Show when={replace()} fallback={<div><Action onClick={() => setReplace(true)}>Replace value</Action></div>}>
          <label class="pc-field"><span>New value</span><input class="field pc-mono" type="password" autocomplete="off" value={value()} onInput={event => setValue(event.currentTarget.value)} /></label>
        </Show>
        <Show when={props.bindable}>
          <div class="cs-option"><span><span>Available to setup commands</span><small>The agent and services always get it. Setup commands only when this is on.</small></span><Toggle label="Available to setup commands" checked={bound()} onChange={setBound} /></div>
        </Show>
        <Show when={error()}>{message => <p class="pc-form-error" role="alert">{message()}</p>}</Show>
        <div class="cs-end"><Action onClick={() => props.onClose()}>Cancel</Action><Action primary type="submit" busy={environment(props.id)?.busy === "secret"}>Save changes</Action></div>
      </form>
    </Dialog>
  );
}

function VariableDialog(props: { id: string; name: string; onClose: () => void }) {
  const [value, setValue] = createSignal(untrack(() => fieldsOf(props.id)?.environment[props.name] ?? ""));
  const [error, setError] = createSignal<string | null>(null);
  const save = (event: Event) => {
    event.preventDefault();
    const problem = variableProblem(props.name, value());
    if (problem) return setError(problem);
    setVariables(props.id, [[props.name, value()]]);
    props.onClose();
  };
  return (
    <Dialog open onOpenChange={next => { if (!next) props.onClose(); }} title="Edit variable" description={props.name}>
      <form class="pc-form" onSubmit={save}>
        <input class="field pc-mono" aria-label={`Value of ${props.name}`} spellcheck="false" autocomplete="off" value={value()} onInput={event => setValue(event.currentTarget.value)} />
        <Show when={error()}>{message => <p class="pc-form-error" role="alert">{message()}</p>}</Show>
        <div class="cs-end"><Action onClick={() => props.onClose()}>Cancel</Action><Action primary type="submit">Save changes</Action></div>
      </form>
    </Dialog>
  );
}
