// Browser repositories view: connect GitHub, choose repositories, then prepare the environment tasks start from.
import { timeAgo } from "@/core/util";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { createSignal, For, Show } from "solid-js";
import { Action, Group, Row } from "../ui";
import { Avatar, BuildHistory, githubConnected, RepositoryPicker, repositoryBusy } from "./Setup";
import { buildImage, buildRetry, canManageRepositories, clearRepoNotice, cloud, connectGithub, dismissGithubOperation, githubAction, loadImage, loadRepositories, removeRepository } from "./state";

export function WebRepositories() {
  return (
    <div class="wr">
      <GithubCard />
      <RepositoriesCard />
      <EnvironmentCard />
    </div>
  );
}

function Alert(props: { message: string; action?: { label: string; run: () => void }; onDismiss?: () => void }) {
  return (
    <div class="wr-alert" role="alert">
      <Icon name="danger-triangle" size={13} />
      <span>{props.message}</span>
      <Show when={props.action}>{action => <button type="button" onClick={() => action().run()}>{action().label}</button>}</Show>
      <Show when={props.onDismiss}>{dismiss => <button type="button" aria-label="Dismiss" onClick={() => dismiss()()}><Icon name="close" size={12} /></button>}</Show>
    </div>
  );
}

function GithubCard() {
  const [code, setCode] = createSignal("");
  const github = () => cloud.repos.github;
  const operation = () => cloud.githubConnect.operation;
  const busy = () => cloud.githubConnect.busy;
  const login = () => operation()?.user?.login ?? "a GitHub account";
  const cancel = () => <Action disabled={!!busy() && busy() !== "status"} busy={busy() === "cancel"} onClick={() => void githubAction("cancel")}>Cancel</Action>;
  return (
    <Group title="GitHub">
      <Show
        when={operation()}
        fallback={
          <Show when={github()} fallback={<Row title={<span class="wr-title"><GlyphSpinner box={12} cell={1.5} decorative />Checking GitHub…</span>} />}>
            {catalog => (
              <Show
                when={catalog().configured !== false}
                fallback={<Row title="GitHub isn't available" description="This service doesn't have a GitHub App configured yet." />}
              >
                <Show
                  when={githubConnected()}
                  fallback={
                    <Row
                      title="Connect GitHub"
                      description="Choose repositories and let agents push branches and open pull requests as you."
                      action={<Action primary icon="site-github" busy={busy() === "start"} disabled={!canManageRepositories()} onClick={() => void connectGithub()}>Connect GitHub</Action>}
                    />
                  }
                >
                  <Row
                    title={<span class="wr-title"><Icon name="site-github" size={14} />{catalog().user ? `Connected as ${catalog().user!.login}` : catalog().installations.find(i => !i.suspended)?.accountLogin}</span>}
                    description={`${catalog().repositories.length} ${catalog().repositories.length === 1 ? "repository" : "repositories"} available · ${catalog().installations.filter(i => !i.suspended).map(i => i.accountLogin).join(", ")}`}
                    action={
                      <>
                        <Action icon="refresh" busy={cloud.repos.githubLoading} onClick={() => void loadRepositories()}>Refresh</Action>
                        <Action busy={busy() === "start"} disabled={!canManageRepositories()} onClick={() => void connectGithub()}>{catalog().user ? "Manage" : "Reconnect"}</Action>
                      </>
                    }
                  />
                </Show>
              </Show>
            )}
          </Show>
        }
      >
        {op => (
          <>
            <Show when={["created", "authorizing", "exchanging"].includes(op().state)}>
              <Row title={<span class="wr-title"><GlyphSpinner box={12} cell={1.5} decorative />Finish signing in with GitHub</span>} description="Complete authorization in the GitHub tab. Zuse continues here." action={cancel()} />
            </Show>
            <Show when={op().state === "choosing"}>
              <Row title="Choose where Zuse can access repositories" description={op().user?.login ? `Signed in as ${op().user!.login}.` : undefined} action={cancel()} />
              <For each={op().installations ?? []} fallback={<Row title="No installations yet" description="Install the app on your account or an organization, then refresh." />}>
                {install => (
                  <Row
                    title={<span class="wr-title"><Avatar name={install.accountLogin} size={18} />{install.accountLogin}</span>}
                    description={install.suspended ? "Installation suspended" : undefined}
                    action={<Action primary disabled={install.suspended || !!busy()} busy={busy() === "select"} onClick={() => void githubAction("select", { installationId: install.installationId })}>Connect</Action>}
                  />
                )}
              </For>
              <Show when={op().installUrl?.startsWith("https://github.com/apps/") ? op().installUrl : null}>
                {url => <Row title="Add an installation" description="Install the app or request organization approval, then refresh." action={<Action icon="arrow-up-right" onClick={() => window.open(url(), "_blank", "noopener")}>Open GitHub</Action>} />}
              </Show>
            </Show>
            <Show when={op().state === "confirming"}>
              <Row title="Confirm the GitHub connection" description={`Signed in as ${login()}. Enter the code shown in the GitHub tab. If you didn't just sign in, cancel.`}>
                <form class="wr-code" onSubmit={e => { e.preventDefault(); void githubAction("confirm", { confirmationCode: code() }); }}>
                  <input class="field pc-mono" aria-label="Confirmation code" placeholder="Code" autocomplete="one-time-code" value={code()} onInput={e => setCode(e.currentTarget.value)} />
                  <Action primary busy={busy() === "confirm"} onClick={() => void githubAction("confirm", { confirmationCode: code() })}>Confirm</Action>
                  {cancel()}
                </form>
              </Row>
            </Show>
            <Show when={["expired", "cancelled", "failed"].includes(op().state)}>
              <Row
                title={op().state === "expired" ? "GitHub sign-in expired" : op().state === "cancelled" ? "GitHub sign-in cancelled" : "GitHub connection failed"}
                action={<><Action onClick={dismissGithubOperation}>Dismiss</Action><Action primary busy={busy() === "start"} onClick={() => void connectGithub()}>Try again</Action></>}
              />
            </Show>
          </>
        )}
      </Show>
      <Show when={cloud.githubConnect.error}>{message => <Alert message={message()} />}</Show>
    </Group>
  );
}

function RepositoriesCard() {
  const empty = () => cloud.repos.projects.length === 0;
  return (
    <Group title="Repositories" action={<Show when={!empty() && githubConnected()}><RepositoryPicker label="Add" /></Show>}>
      <Show when={empty()}>
        <Row
          title={repositoryBusy() && !cloud.repos.github ? "Loading repositories…" : "No repositories yet"}
          description={githubConnected() ? "Add the repositories agents can work in." : "Connect GitHub to choose repositories."}
          action={<Show when={githubConnected()}><RepositoryPicker label="Add repository" /></Show>}
        />
      </Show>
      <For each={cloud.repos.projects}>
        {project => {
          const name = () => project.repositoryIdentity.replace(/^github\.com\//, "");
          const repo = () => cloud.repos.github?.repositories.find(r => r.nameWithOwner.toLowerCase() === name().toLowerCase());
          return (
            <div class="wr-repo">
              <Avatar name={name()} url={repo()?.ownerAvatarUrl} size={20} />
              <span class="wr-repo-name">{project.displayName}</span>
              <span class="wr-repo-branch"><Icon name="git-branch" size={11} />{project.defaultBranch}</span>
              <Action
                class="wr-repo-remove"
                icon="close"
                aria-label={`Remove ${project.displayName}`}
                title={`Remove ${project.displayName}`}
                busy={cloud.repos.removing === project.projectId}
                disabled={repositoryBusy() || !canManageRepositories()}
                onClick={() => void removeRepository(project.projectId)}
              />
            </div>
          );
        }}
      </For>
      <Show when={cloud.repos.connecting.length > 0}>
        <div class="wr-repo" data-pending="true"><GlyphSpinner box={14} cell={1.5} decorative /><span class="wr-repo-name">Adding {cloud.repos.connecting.join(", ")}…</span></div>
      </Show>
      <Show when={cloud.repos.error}>{message => <Alert message={message()} onDismiss={clearRepoNotice} />}</Show>
    </Group>
  );
}

// Build phases, folded into the four steps a person can follow.
const PHASES: [string[], string][] = [
  [["queued", "allocate"], "Starting a build machine"],
  [["prepare", "building"], "Cloning repositories and installing agents"],
  [["capture", "sanitizing"], "Saving the snapshot"],
  [["verify", "cleanup", "promote", "retire-images"], "Verifying and publishing"],
];

// "build-timeout" → "Build timeout".
const errorLabel = (code: string) => { const text = code.replace(/[-_]+/g, " ").trim(); return text.charAt(0).toUpperCase() + text.slice(1); };

function EnvironmentCard() {
  const [logs, setLogs] = createSignal(false);
  const image = () => cloud.image.value;
  const state = () => image()?.state ?? "unknown";
  const building = () => cloud.image.building || state() === "building";
  const repos = () => cloud.repos.projects.length;
  const repoText = () => `${repos()} ${repos() === 1 ? "repository" : "repositories"}`;
  const canBuild = () => !cloud.image.loading && !cloud.image.deleting && !building() && !["unknown", "auth-broken"].includes(state()) && canManageRepositories() && repos() > 0;
  const phase = () => {
    const current = image()?.progressPhase ?? (cloud.image.building ? "queued" : "prepare");
    const index = Math.max(0, PHASES.findIndex(([ids]) => ids.includes(current)));
    return { index, label: PHASES[index]![1] };
  };
  const activeBuild = () => image()?.builds.find(build => build.active) ?? null;
  const logsAction = () => (image()?.builds.length ? <Action onClick={() => setLogs(true)}>Logs</Action> : undefined);
  return (
    <Group title="Environment" action={logsAction()}>
      <Show
        when={image()}
        fallback={
          <Show when={cloud.image.error} fallback={<Row title={<span class="wr-title"><GlyphSpinner box={12} cell={1.5} decorative />Checking environment…</span>} />}>
            {message => <Alert message={message()} action={{ label: "Retry", run: () => void loadImage() }} />}
          </Show>
        }
      >
        <Show when={!building()} fallback={
          <div class="wr-build" role="status">
            <div class="wr-build-head">
              <GlyphSpinner box={14} cell={1.5} decorative />
              <span class="wr-build-title">Preparing environment</span>
              <span class="wr-build-step">Step {phase().index + 1} of {PHASES.length}</span>
            </div>
            <div class="wr-build-track" aria-hidden="true"><For each={PHASES}>{(_, index) => <span data-state={index() < phase().index ? "done" : index() === phase().index ? "current" : undefined} />}</For></div>
            <p class="wr-build-text">{phase().label}. This usually takes a few minutes; you can leave this page.</p>
          </div>
        }>
          <Show when={state() === "ready"}>
            <Row
              title={<span class="wr-title"><Icon name="check-circle" size={14} class="wr-ok" />Environment ready</span>}
              description={`${repoText()}${image()?.builtAt ? ` · built ${timeAgo(image()!.builtAt!)} ago` : ""}${activeBuild()?.runtimeVersion ? ` · runtime ${activeBuild()!.runtimeVersion}` : ""}`}
              action={<Action disabled={!canBuild()} onClick={() => void buildImage("rebuild")}>Rebuild</Action>}
            />
          </Show>
          <Show when={state() === "not-built"}>
            <Row
              title={repos() ? "Ready to prepare" : "No environment yet"}
              description={repos() ? `${repoText()}. Agents and toolchains are installed once, then reused by every task.` : "Add a repository, then prepare an environment for it."}
              action={<Action primary disabled={!canBuild()} busy={cloud.image.building} onClick={() => void buildImage("update")}>{buildRetry() ? "Retry request" : "Prepare environment"}</Action>}
            />
          </Show>
          <Show when={state() === "outdated"}>
            <Row
              title="Repository changes aren't in the environment"
              description="Existing tasks keep their environment. Update to use the changes in new tasks."
              action={<Action primary disabled={!canBuild()} onClick={() => void buildImage("update")}>Update environment</Action>}
            />
          </Show>
          <Show when={state() === "failed"}>
            <Row
              title={<span class="wr-title"><Icon name="close-circle" size={14} class="wr-error" />Environment build failed</span>}
              description={`${image()?.errorCode ? `${errorLabel(image()!.errorCode!)}. ` : ""}${activeBuild() ? "The previous environment stays available." : "Check the logs, then try again."}`}
              action={<Action primary disabled={!canBuild()} onClick={() => void buildImage("update")}>Retry</Action>}
            />
          </Show>
          <Show when={state() === "auth-broken"}>
            <Row
              title={<span class="wr-title"><Icon name="danger-triangle" size={14} class="wr-error" />Agent sign-in needs attention</span>}
              description="Reconnect the affected agent. The environment status updates automatically."
            />
          </Show>
        </Show>
        <Show when={cloud.image.error}>{message => <Alert message={message()} action={{ label: "Retry", run: () => void loadImage() }} />}</Show>
      </Show>
      <BuildHistory open={logs()} onClose={() => setLogs(false)} />
    </Group>
  );
}
