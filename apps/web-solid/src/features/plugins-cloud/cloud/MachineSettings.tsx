// Settings → Base computer (crates/viewport/src/cloud_repositories/{machine,base_computer}.rs).
import { draftCloudChat } from "@/features/composer/cloud";
import { Icon } from "@/ui/Icon";
import { IconButton, Menu, Tooltip } from "@/ui/primitives";
import { createEffect, createSignal, For, Show, untrack } from "solid-js";
import { owner, ownerKey } from "../account";
import { Action, Badge, ErrorStrip, Group, Note, PageTitle, Row, formatDate } from "../ui";
import { MachineProposalRow, MachineSetupPanel } from "./MachineSetupPanel";
import { buildError, buildFraction, discardMachineEdits, editPersonal, editShared, loadMachine, machine, personalDraft, personalValue, phaseCopy, rebuildBaseComputer, repositorySlug, resolveConflicts, restoreMachine, saveMachineEdits, setupChatPrompt, sharedDraft, sharedValue, clearMachineNotice } from "./machine";
import { FIELD_NAMES, historyDetail, imageStatus, type MachineSkill, type MachineVersion, minutesToSeconds, skillSummary } from "./machine-model";
import { openCloudPage } from "./pages";
import { findProposals, proposals } from "./proposals";
import { latestBuild, latestDraft } from "./proposal-model";
import { ConflictStrip, Message, SaveBar, ScriptField } from "./SettingsParts";
import { canManageRepositories, cloud, loadBilling, loadRepositories, loadWorkspaces } from "./state";

/** The setup chat over every repository, newest first, on the newest. Without one there is nothing to set up yet. */
export function setUpWithAgent(projectId?: string, message?: string) {
  const projects = [...cloud.repos.projects].sort((a, b) => b.createdAt - a.createdAt);
  const picked = projectId ? projects.filter(project => project.projectId === projectId) : projects;
  if (!picked.length) return openCloudPage("setup");
  draftCloudChat(message ?? setupChatPrompt(picked.map(repositorySlug)), { projectId: picked[0]!.projectId, setup: true });
}

export function MachineSettings() {
  return (
    <div class="pc-page">
      <PageTitle title="Base computer" subtitle="Every cloud chat starts from this computer." />
      <BaseComputer />
    </div>
  );
}

/** The page's sections, without a title, for Settings → Cloud workspaces on a computer's own web app. */
export function BaseComputer() {
  createEffect(() => ownerKey(owner()), key => {
    if (!key) return;
    void loadMachine();
    if (!cloud.repos.loaded) void loadRepositories();
    if (!cloud.billing.loaded) void loadBilling();
    void loadWorkspaces();
  });
  createEffect(() => cloud.workspaces.rows.filter(row => row.machineSetup).map(row => `${row.workspaceId}${row.updatedAt ?? row.revision}`).join(), chats => { if (chats) void findProposals(); });
  const conflicts = () => [...(sharedDraft()?.conflicts ?? []), ...(personalDraft()?.conflicts ?? []).map(key => (key === "instructions" ? "your instructions" : key))].map(key => FIELD_NAMES[key] ?? key);
  return (
    <div class="pc-stack">
      <Show when={machine.value} fallback={<Group title="Machine image"><Row title={machine.loading || !machine.loaded ? "Loading your machine…" : "Your machine couldn't be loaded. Refresh to try again."} action={<Show when={machine.loaded && !machine.loading}><Action icon="refresh" onClick={() => void loadMachine()}>Refresh</Action></Show>} /></Group>}>
        {value => (
          <>
            <Proposals />
            <Image value={value()} />
            <Computer />
            <Shared value={value()} />
            <Imported value={value()} />
            <Personal />
            <History value={value()} />
          </>
        )}
      </Show>
      <ConflictStrip fields={conflicts()} onMine={() => resolveConflicts(true)} onSaved={() => resolveConflicts(false)} />
      <Message>{sharedDraft() || personalDraft() ? null : machine.notice}</Message>
      <Show when={machine.error}>{error => <ErrorStrip onDismiss={clearMachineNotice}>{error()}</ErrorStrip>}</Show>
      <SaveBar dirty={!!sharedDraft() || !!personalDraft()} busy={machine.busy === "save"} blocked={conflicts().length > 0} onReset={discardMachineEdits} onSave={() => void saveMachineEdits()} />
    </div>
  );
}

/** What the setup agent proposed and nobody has decided on yet. */
function Proposals() {
  const draft = () => latestDraft(proposals.known, proposals.cards);
  const any = () => !!draft() || !!latestBuild(proposals.known, proposals.cards);
  return (
    <Show when={any()}>
      <div>
        <MachineSetupPanel proposals={proposals.known} onFix={message => setUpWithAgent(undefined, message)} />
        <Show when={draft()?.id}>{id => <MachineProposalRow proposal={id()} initiallyOpen />}</Show>
      </div>
    </Show>
  );
}

function Image(props: { value: MachineVersion }) {
  const status = () => imageStatus(props.value.imageState);
  const image = () => props.value.image;
  const editable = () => props.value.canEdit !== false;
  const running = () => ["queued", "building"].includes(props.value.imageState);
  const detail = () => (props.value.imageState === "building" ? `${phaseCopy(image()?.phase)}. Computers keep using your previous image until this build is verified.` : status().detail);
  const version = () => { const built = formatDate(image()?.builtAt, true); const number = `Version ${props.value.revision}`; return built ? `${number} · built ${built}` : number; };
  const lastGood = () => {
    const good = props.value.lastGoodImage;
    if (!good || props.value.imageState !== "failed") return null;
    const built = formatDate(good.builtAt, true);
    return good.recipeRevision && built ? `New computers use your last working image: version ${good.recipeRevision}, built ${built}.` : "New computers use your last working image.";
  };
  return (
    <Group
      title="Machine image"
      help="Your setup script and repositories, built into the image every new computer boots from. It rebuilds by itself when they change. Set up with an agent to have one install tools and pick repositories for you."
      action={<>
        <Show when={canManageRepositories() && editable()}><Action primary icon="bot" disabled={!cloud.repos.loaded || cloud.repos.listing} onClick={() => setUpWithAgent()}>Set up with an agent</Action></Show>
        <Show when={props.value.imageState !== "none" && editable()}>
          <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label="More for the machine image" />} items={[{ label: "Rebuild now", icon: "restart", disabled: running() || !!machine.busy, onSelect: () => void rebuildBaseComputer() }]} />
        </Show>
      </>}
    >
      <Row title="Machine image" description={<><Show when={props.value.revision > 0}><span>{version()}</span></Show><Show when={detail()}>{text => <div>{text()}</div>}</Show></>} action={<Badge tone={status().tone}>{status().label}</Badge>}>
        <Show when={props.value.imageState === "building"}>
          <div class="cs-meter" role="progressbar" aria-label="Build progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(buildFraction(image()?.phase) * 100)}><span style={{ width: `${buildFraction(image()?.phase) * 100}%` }} /></div>
        </Show>
        <Show when={props.value.imageState === "failed"}><span class="pc-row-description pc-error-text" role="alert">{buildError(props.value.imageError ?? image()?.error)}</span></Show>
        <Show when={props.value.imageState === "failed" && image()?.logExcerpt}>{log => <pre class="cs-log" tabindex={0} aria-label="Setup log">{log()}</pre>}</Show>
        <Show when={lastGood()}>{text => <span class="pc-row-description">{text()}</span>}</Show>
      </Row>
      <For each={(image()?.repositories ?? []).filter(repo => repo.state !== "baked")}>
        {repo => <Row title={repo.repositoryIdentity.replace(/^github\.com\//, "")} description={repo.reason || "Not added to this image."} action={<Badge tone="warn">Skipped</Badge>} />}
      </For>
    </Group>
  );
}

function Computer() {
  const max = () => (cloud.billing.summary?.plan?.maxVcpus ?? 4) >= 8;
  return (
    <Group title="Your cloud computer" help={max() ? "Your plan includes machines up to 8 vCPU · 32 GB. Choosing a larger size for a chat is coming soon." : "Cloud Max runs machines up to 8 vCPU · 32 GB. Change plans in Billing."}>
      <div class="cs-sizes">
        <div class="cs-size" data-current="true"><span><strong>4 vCPU · 16 GB</strong><Badge>Default</Badge></span><span>Every cloud chat</span></div>
        <div class="cs-size"><span><strong>8 vCPU · 32 GB</strong><Badge tone="outline">{max() ? "Coming soon" : "Cloud Max"}</Badge></span><span>Uses minutes twice as fast</span></div>
      </div>
      <Row title={<Tooltip content="A sleeping computer uses no minutes and wakes as soon as you reply."><span tabindex={0}>Sleeps when quiet</span></Tooltip>} description="After 10 min" action={<Badge tone="outline">Automatic</Badge>} />
    </Group>
  );
}

const READ_ONLY = "Only owners, admins and developers change the workspace machine. Your own instructions and skills are below.";
const ViewOnly = () => <Tooltip content={READ_ONLY}><span tabindex={0}><Badge tone="outline">View only</Badge></span></Tooltip>;

function Shared(props: { value: MachineVersion }) {
  const editable = () => props.value.canEdit !== false;
  const fields = () => sharedValue()!;
  // The field keeps whatever was typed; only whole minutes reach the draft as a time.
  const [minutes, setMinutes] = createSignal<string | null>(null);
  createEffect(sharedDraft, draft => { if (draft?.edits.setupTimeoutSeconds === undefined) setMinutes(null); });
  return (
    <>
      <Group title="Setup script" help="Runs once with sudo when your image is built. Install what every repository needs: apt packages, runtimes, global CLIs." action={<Show when={!editable()}><ViewOnly /></Show>}>
        <div class="cs-fields">
          <ScriptField label="Setup script" rows={8} readOnly={!editable()} placeholder={"curl -fsSL https://bun.sh/install | bash\nnpm i -g pnpm\nsudo apt-get install -y ripgrep"} value={fields().setupScript} onInput={setupScript => editShared({ setupScript })} />
        </div>
        <Row title="Time limit" description="The build stops if the script runs longer." action={
          <label class="cs-inline">
            <input class="field cs-minutes" inputmode="numeric" aria-label="Time limit in minutes" readonly={!editable()} value={minutes() ?? String(Math.round(fields().setupTimeoutSeconds / 60))}
              onInput={event => { const text = event.currentTarget.value; setMinutes(text); editShared({ setupTimeoutSeconds: minutesToSeconds(text) || 0 }); }} />
            <span class="pc-row-description">minutes</span>
          </label>
        } />
      </Group>
      <Group title={owner()?.organizationId ? "Workspace instructions" : "Instructions"} help="Given to every agent in every new chat, alongside the repository's own AGENTS.md. Applies as soon as you save; no image build needed." action={<Show when={!editable()}><ViewOnly /></Show>}>
        <div class="cs-fields"><ScriptField prose label="Instructions for every repository" readOnly={!editable()} placeholder="Add instructions for every repository" value={fields().instructions} onInput={instructions => editShared({ instructions })} /></div>
      </Group>
    </>
  );
}

function Imported(props: { value: MachineVersion }) {
  const rows = () => [...props.value.recipe.skills.map(skill => ({ name: skill.name, kind: "Skill", detail: skillSummary(skill.content) })), ...props.value.recipe.files.map(file => ({ name: file.path, kind: "File", detail: "" }))];
  return (
    <Show when={rows().length}>
      <Group title="Also on your machine" help="Imported skills and files, copied into every new chat's computer as soon as you save.">
        <For each={rows()}>{row => <Row title={row.name} description={row.detail} action={<Badge tone="outline">{row.kind}</Badge>} />}</For>
      </Group>
    </Show>
  );
}

function Personal() {
  const [editing, setEditing] = createSignal<{ index: number | null; skill: MachineSkill } | null>(null);
  const fields = personalValue;
  const commit = (skill: MachineSkill) => {
    const index = editing()?.index ?? null;
    editPersonal({ skills: index === null ? [...fields().skills, skill] : fields().skills.map((other, at) => (at === index ? skill : other)) });
    setEditing(null);
  };
  return (
    // In a personal account the shared settings above already are the person's own.
    <Show when={owner()?.organizationId}>
      <Group title="Your instructions and skills" help="Added to the chats you start, at start; never built into the image. Yours win over the workspace's, and a repository's own AGENTS.md wins over both." action={<Show when={!editing()}><Action icon="plus" onClick={() => setEditing({ index: null, skill: { name: "", content: "" } })}>Add skill</Action></Show>}>
        <div class="cs-fields"><ScriptField prose label="Your instructions" placeholder="Add instructions for chats you start" value={fields().instructions} onInput={instructions => editPersonal({ instructions })} /></div>
        <For each={fields().skills}>
          {(skill, index) => (
            <Row
              title={skill.name}
              description={skillSummary(skill.content)}
              action={<>
                <Action disabled={!!editing()} onClick={() => setEditing({ index: index(), skill })}>Edit</Action>
                <IconButton icon="trash-bin-minimalistic" size="sm" label={`Remove ${skill.name}`} disabled={!!editing()} onClick={() => editPersonal({ skills: fields().skills.filter((_, at) => at !== index()) })} />
              </>}
            />
          )}
        </For>
        <Show when={editing()}>{row => <SkillEditor start={row().skill} isNew={row().index === null} taken={fields().skills.filter((_, at) => at !== row().index).map(skill => skill.name)} onCancel={() => setEditing(null)} onSave={commit} />}</Show>
      </Group>
    </Show>
  );
}

function SkillEditor(props: { start: MachineSkill; isNew: boolean; taken: string[]; onCancel: () => void; onSave: (skill: MachineSkill) => void }) {
  // The editor starts from the saved skill, then owns its text.
  const [name, setName] = createSignal(untrack(() => props.start.name));
  const [content, setContent] = createSignal(untrack(() => props.start.content));
  const [error, setError] = createSignal<string | null>(null);
  const save = () => {
    const skill = { name: name().trim(), content: content() };
    if (!skill.name || !skill.content.trim()) return setError("Give the skill a name and its SKILL.md.");
    if (!/^[a-z0-9_][a-z0-9_-]{0,63}$/.test(skill.name) || props.taken.includes(skill.name)) return setError("Skill names use lowercase letters, digits, - and _, and must be unique.");
    props.onSave(skill);
  };
  return (
    <div class="pc-row">
      <div class="pc-form">
        <span class="pc-row-title">{props.isNew ? "New skill" : "Edit skill"}</span>
        <label class="pc-field"><span>Name</span><input class="field pc-mono" placeholder="review-pr" spellcheck="false" autocapitalize="off" value={name()} onInput={event => setName(event.currentTarget.value)} /><small>Lowercase letters, digits, - and _. A skill with the same name as a workspace skill replaces it in your chats.</small></label>
        <label class="pc-field"><span>SKILL.md</span><ScriptField label="SKILL.md" rows={10} value={content()} onInput={setContent} /><small>The skill's instructions, with a name and description in its front matter.</small></label>
        <Message error>{error()}</Message>
        <div class="cs-end"><Action onClick={() => props.onCancel()}>Cancel</Action><Action primary onClick={save}>{props.isNew ? "Add skill" : "Save skill"}</Action></div>
      </div>
    </div>
  );
}

function History(props: { value: MachineVersion }) {
  const editable = () => props.value.canEdit !== false;
  return (
    <Show when={(props.value.history?.length ?? 0) > 1}>
      <Group title="Version history" help={editable() ? "Every save is kept. Restoring saves that version again as the newest one." : "Every save is kept. Owners, admins and developers can restore one."}>
        <For each={props.value.history}>
          {entry => (
            <Row
              title={<span class="cs-mark"><Icon name="history" size={14} />Version {entry.revision}</span>}
              description={historyDetail(entry, formatDate(entry.createdAt, true) ?? "")}
              action={<Show when={entry.revision !== props.value.revision} fallback={<Badge>Current</Badge>}>
                <Show when={editable()}><Action disabled={!!machine.busy} onClick={() => void restoreMachine(entry.revision)}>Restore this version</Action></Show>
              </Show>}
            />
          )}
        </For>
        <Show when={sharedDraft()}><Note>Save or reset your changes before restoring a version.</Note></Show>
      </Group>
    </Show>
  );
}
