// Settings → Environments (crates/viewport/src/cloud_repositories/environment/view.rs): one repository's setup
// commands, services, variables and secrets, saved together except for secrets, which are sent on their own.
import { Icon } from "@/ui/Icon";
import { IconButton, Menu, Tooltip } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { owner, ownerKey } from "../account";
import { Action, Badge, ErrorStrip, formatDate, Group, Note, PageTitle, Row } from "../ui";
import { appendCommand, type EnvironmentFields, ENVIRONMENT_FIELDS, type EnvironmentVersion, recipeSummary, serviceProblem } from "./environment-model";
import { discardEnvironment, editEnvironment, environment, environmentDraft, environmentNotice, fieldsOf, loadEnvironment, resolveEnvironment, restoreEnvironment, saveEnvironment, selected, selectEnvironment } from "./environments";
import { repositorySlug } from "./machine";
import { openCloudPage } from "./pages";
import { ConflictStrip, Message, SaveBar, ScriptField } from "./SettingsParts";
import { Avatar } from "./Setup";
import { cloud, loadRepositories } from "./state";
import { Variables } from "./Variables";

export function Environments() {
  return (
    <div class="pc-page">
      <PageTitle title="Environments" subtitle="Variables and secrets each repository gets in cloud chats." />
      <EnvironmentSections />
    </div>
  );
}

export function EnvironmentSections() {
  createEffect(() => ownerKey(owner()), key => { if (key && !cloud.repos.loaded) void loadRepositories(); });
  const projects = () => cloud.repos.projects;
  const project = createMemo(() => projects().find(row => row.projectId === selected()) ?? projects()[0] ?? null);
  const id = () => project()?.projectId ?? null;
  createEffect(id, next => { if (next) void loadEnvironment(next); });
  return (
    <div class="pc-stack">
      <Show
        when={projects().length}
        fallback={
          <Group title="Environments" help="Each repository can have its own setup commands, services and secrets.">
            <Show when={cloud.repos.loaded && !cloud.repos.listing} fallback={<Note>Loading repositories…</Note>}>
              <div class="pc-repo-empty"><span>No repositories yet</span><Action primary onClick={() => openCloudPage("setup")}>Add repository</Action></div>
            </Show>
          </Group>
        }
      >
        <Show when={projects().length > 1}>
          <div class="cs-tabs" role="tablist" aria-label="Repository">
            <For each={projects()} keyed={row => row.projectId}>
              {row => {
                const slug = () => repositorySlug(row());
                const avatar = () => cloud.repos.github?.repositories.find(repo => repo.nameWithOwner.toLowerCase() === slug().toLowerCase())?.ownerAvatarUrl;
                return (
                  <button type="button" role="tab" class="cs-tab" aria-selected={row().projectId === id() ? "true" : "false"} onClick={() => selectEnvironment(row().projectId)}>
                    <Avatar name={slug()} url={avatar()} size={18} /><span class="pc-truncate">{slug()}</span>
                  </button>
                );
              }}
            </For>
          </div>
        </Show>
        <Show when={id()} keyed>{current => <Repository id={current} />}</Show>
      </Show>
      <Show when={!projects().length && cloud.repos.error}>{error => <ErrorStrip>{error()}</ErrorStrip>}</Show>
    </div>
  );
}

const READ_ONLY = "Only owners, admins and developers change this setup. You can add your own personal secrets under Variables.";

function Repository(props: { id: string }) {
  const row = () => environment(props.id);
  const version = () => row()?.version ?? null;
  const managed = () => version()?.source === "repository";
  const conflicts = () => (environmentDraft(props.id)?.conflicts ?? []).map(key => ENVIRONMENT_FIELDS[key] ?? key);
  return (
    <>
      <Show
        when={version()}
        fallback={
          <Group title="Setup commands">
            <Row title={!row() || row()!.loading ? "Loading this repository's setup…" : "This repository's setup couldn't be loaded."} action={<Show when={row() && !row()!.loading}><Action icon="refresh" onClick={() => void loadEnvironment(props.id)}>Reload</Action></Show>} />
          </Group>
        }
      >
        {saved => (
          <Show
            when={!managed()}
            fallback={<Group title="Managed by the repository"><Row title="This repository's .zuse/setup.json defines its setup." description="Edit that file to change commands or services." action={<Badge tone="outline">From .zuse/setup.json</Badge>} /></Group>}
          >
            <Commands id={props.id} editable={saved().canEdit !== false} fields={fieldsOf(props.id)!} />
            <Services id={props.id} editable={saved().canEdit !== false} fields={fieldsOf(props.id)!} />
          </Show>
        )}
      </Show>
      <Show when={row()?.secretsLoaded || version()}><Variables id={props.id} /></Show>
      <Show when={version() && !managed() && version()}>{saved => <History id={props.id} version={saved()} />}</Show>
      <ConflictStrip fields={conflicts()} onMine={() => resolveEnvironment(props.id, true)} onSaved={() => resolveEnvironment(props.id, false)} />
      <Message>{row()?.notice}</Message>
      <Show when={row()?.error}>{error => <ErrorStrip>{error()}</ErrorStrip>}</Show>
      <SaveBar dirty={!!environmentDraft(props.id)} busy={row()?.busy === "save"} blocked={conflicts().length > 0 || row()?.busy === "secret"} onReset={() => discardEnvironment(props.id)} onSave={() => void saveEnvironment(props.id)} />
    </>
  );
}

type SectionProps = { id: string; editable: boolean; fields: EnvironmentFields };
const ViewOnly = () => <Tooltip content={READ_ONLY}><span tabindex={0}><Badge tone="outline">View only</Badge></span></Tooltip>;

function Commands(props: SectionProps) {
  const [adding, setAdding] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const add = () => {
    const initialize = appendCommand(props.fields.initialize, adding() ?? "");
    if (initialize === null) return setError("Enter an installation command, up to 32 KiB.");
    editEnvironment(props.id, { initialize });
    environmentNotice(props.id, "Added to Install. Save to use it on new computers.");
    setAdding(null);
    setError(null);
  };
  return (
    <Group
      title="Setup commands"
      help="Run before the agent starts, from the repository root. Use secrets below for tokens."
      action={<Show when={props.editable} fallback={<ViewOnly />}><Show when={adding() === null}><Action onClick={() => setAdding("")}>Add tested command</Action></Show></Show>}
    >
      <div class="cs-fields">
        <Show when={adding() !== null}>
          <div class="pc-form">
            <span class="cs-field-head"><strong>Add a tested command</strong> It's appended to Install.</span>
            <ScriptField label="Tested command" rows={3} placeholder="Paste a command you've run successfully on this computer" value={adding()!} onInput={setAdding} />
            <Message error>{error()}</Message>
            <div class="cs-end"><Action onClick={() => { setAdding(null); setError(null); }}>Cancel</Action><Action primary onClick={add}>Add to Install</Action></div>
          </div>
        </Show>
        <div class="pc-field">
          <span class="cs-field-head"><strong>Install</strong> Runs once on each fresh computer</span>
          <ScriptField label="Install" readOnly={!props.editable} placeholder={"sudo apt-get install -y jq\npnpm install"} value={props.fields.initialize} onInput={initialize => editEnvironment(props.id, { initialize })} />
        </div>
        <div class="pc-field">
          <span class="cs-field-head"><strong>Refresh dependencies</strong> Runs when the lockfile or setup changes</span>
          <ScriptField label="Refresh dependencies" rows={4} readOnly={!props.editable} placeholder="pnpm install --frozen-lockfile" value={props.fields.refresh} onInput={refresh => editEnvironment(props.id, { refresh })} />
        </div>
      </div>
    </Group>
  );
}

function Services(props: SectionProps) {
  const [adding, setAdding] = createSignal(false);
  const [name, setName] = createSignal("");
  const [port, setPort] = createSignal("");
  const [command, setCommand] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const close = () => { setAdding(false); setName(""); setPort(""); setCommand(""); setError(null); };
  const add = (event: Event) => {
    event.preventDefault();
    const problem = serviceProblem({ name: name(), port: port(), command: command() }, props.fields.startup);
    if (problem) return setError(problem);
    editEnvironment(props.id, { startup: [...props.fields.startup, { name: name().trim(), command: command().trim(), ...(port().trim() ? { port: Number(port()) } : {}), timeoutSeconds: 60 }] });
    close();
  };
  return (
    <Group
      title="Services"
      help="Long-running processes that start with the computer and restart if it reboots."
      action={<Show when={props.editable && !adding()}><Action icon="plus" onClick={() => setAdding(true)}>Add service</Action></Show>}
    >
      <For each={props.fields.startup} fallback={<Show when={!adding()}><Note>No services</Note></Show>}>
        {service => (
          <Row
            title={<span class="cs-mark">{service.name}<Show when={service.port}>{number => <Badge tone="outline">:{number()}</Badge>}</Show></span>}
            description={<span class="pc-mono">{service.command}</span>}
            action={<Show when={props.editable}><IconButton icon="trash-bin-minimalistic" size="sm" label={`Remove ${service.name}`} onClick={() => editEnvironment(props.id, { startup: props.fields.startup.filter(row => row.name !== service.name) })} /></Show>}
          />
        )}
      </For>
      <Show when={adding()}>
        <form class="cs-fields" onSubmit={add}>
          <div class="cs-inline">
            <input class="field" aria-label="Service name" placeholder="Name, such as web" spellcheck="false" autocapitalize="off" value={name()} onInput={event => setName(event.currentTarget.value)} />
            <input class="field cs-port" aria-label="Port" inputmode="numeric" placeholder="Port" value={port()} onInput={event => setPort(event.currentTarget.value)} />
          </div>
          <div class="cs-inline"><input class="field pc-mono" aria-label="Command" placeholder="Command, such as pnpm dev" spellcheck="false" autocapitalize="off" value={command()} onInput={event => setCommand(event.currentTarget.value)} /></div>
          <Message error>{error()}</Message>
          <div class="cs-end"><Action onClick={close}>Cancel</Action><Action primary type="submit">Add service</Action></div>
        </form>
      </Show>
    </Group>
  );
}

function History(props: { id: string; version: EnvironmentVersion }) {
  const editable = () => props.version.canEdit !== false;
  return (
    <Show when={(props.version.history?.length ?? 0) > 1}>
      <Group title="Version history" help={editable() ? "Every save is kept. Restoring saves that version again as the newest one. Secret values aren't versioned." : "Every save is kept. Owners, admins and developers can restore one."}>
        <For each={props.version.history}>
          {entry => (
            <Row
              title={<span class="cs-mark"><Icon name="history" size={14} />Version {entry.revision}</span>}
              description={`${formatDate(entry.createdAt, true) ?? ""} · ${entry.source === "repository" ? "From .zuse/setup.json" : recipeSummary(entry.recipe)}`}
              action={<Show when={entry.revision !== props.version.revision} fallback={<Badge>Current</Badge>}>
                <Show when={editable() && entry.source !== "repository"}>
                  <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`More for version ${entry.revision}`} disabled={!!environment(props.id)?.busy} />} items={[{ label: "Restore this version", icon: "restart", onSelect: () => restoreEnvironment(props.id, entry.revision) }]} />
                </Show>
              </Show>}
            />
          )}
        </For>
      </Group>
    </Show>
  );
}
