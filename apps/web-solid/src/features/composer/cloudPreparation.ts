// What a cloud chat's computer is doing while it starts, and what stops it, with the words and next steps of
// crates/viewport/src/cloud/preparation.rs. Only what the server reported is shown as done.
export type StepState = "pending" | "running" | "completed" | "failed";
export interface PreparationStatus {
  state?: string;
  statusCode?: string;
  startupPhase?: string | null;
  runtimeIngressReady?: boolean;
  preparation?: Partial<Record<string, { state?: string } | null>> | null;
  startupTimings?: { repositoryReadyAt?: number | null } | null;
  allocationRecovery?: { state?: string; errorCode?: string; retryAvailable?: boolean; operationId?: string } | null;
}
export interface Step { key: string; title: string; state: StepState }
export interface Progress { steps: Step[]; visible: boolean; busy: boolean; failed: boolean; title: string; next: string }
export type Recovery = "billing" | "github" | "agent" | "environment" | "operator" | "network";
export interface Issue { codes: string[]; title: string; detail: string; recovery: Recovery }

const ISSUES: Issue[] = [
  { codes: ["cloud_provider_rejected"], title: "Computer start was rejected", detail: "Your task and message are saved. Open Computer to review access and retry the original start when authorized. No replacement computer or message was created.", recovery: "operator" },
  { codes: ["cloud_computer_out_of_memory"], title: "This computer ran out of memory", detail: "It ran out of memory three times in ten minutes, so it was put to sleep. Your work is saved. Send a message to try again, or choose a larger computer.", recovery: "operator" },
  { codes: ["agent_connection_refresh_uncertain"], title: "Coding agent credential needs review", detail: "The selected account's credential renewal could not be confirmed. Review that exact connection in Cloud settings before restarting the runtime. No message was replayed.", recovery: "agent" },
  { codes: ["codex_memory_transport_recovery_required"], title: "Coding agent needs recovery", detail: "The retained agent connection could not be safely renewed. Your work is saved and no message was replayed. Open Computer and use Restart runtime when available; it restarts agent and terminal processes while keeping the repository.", recovery: "operator" },
  { codes: ["cloud_entitlement_required", "cloud_subscription_required"], title: "Compute access required", detail: "This task is saved. Starting its computer requires an active compute subscription or an explicit staging allowance.", recovery: "billing" },
  { codes: ["credential_preparation_failed", "agent_connection_required", "agent_connection_reconnect_required", "codex-auth-reconnect-required", "claude-auth-reconnect-required", "grok-auth-reconnect-required"], title: "Coding agent needs authorization", detail: "Reconnect the account selected for this task in Cloud settings. The saved message will not be sent again by opening settings.", recovery: "agent" },
  { codes: ["github_approval_required", "github_organization_approval_required", "github_user_authorization_required", "github_authentication_required", "repository_preparation_failed"], title: "Repository setup needs attention", detail: "Review GitHub authorization, repository access and the selected ref. Your task and first message are saved.", recovery: "github" },
  { codes: ["repository_network_unavailable"], title: "Couldn't reach GitHub from the cloud computer", detail: "Network problem on the cloud computer, not a GitHub access problem. Retry restarts setup on the same computer; your task and messages are saved.", recovery: "network" },
  { codes: ["agent_start_failed"], title: "Coding agent couldn't start", detail: "The computer could not start this chat's coding agent. Your task and message are saved; start a new chat or change the agent or model, then try again.", recovery: "operator" },
  { codes: ["environment_setup_failed"], title: "Environment setup failed", detail: "Review the failed command and its output, then correct the environment recipe or timeout before retrying preparation.", recovery: "environment" },
  { codes: ["cloud_retained_machine_missing"], title: "This computer no longer exists", detail: "This computer no longer exists in Cloud, so it can't wake. Recreate it from the computer menu, or start a new chat. This conversation is saved.", recovery: "operator" },
  { codes: ["staging_candidate_computer_limit"], title: "Staging computer limit reached", detail: "Delete the existing staging test computer before starting another, or ask an operator to review the limit. This task is saved.", recovery: "operator" },
  { codes: ["managed_base_unavailable", "managed_base_unavailable_for_agent", "cloud_restore_managed_base_required", "managed_base_organization_runtime_required", "managed_base_runtime_supervisor_required", "staging_managed_base_candidate_expired", "staging_managed_base_candidate_fenced"], title: "Server environment setup required", detail: "An operator must publish or renew a compatible managed environment for this provider and agent. Reconnecting cannot repair this configuration. Your task is saved.", recovery: "operator" },
  { codes: ["cloud_provider_not_configured", "cloud_provider_credentials_required", "runtime_provider_auth_adapter_required", "github_runtime_credentials_required", "cloud_auth_authority_migration_required"], title: "Server configuration required", detail: "An operator must configure the provider or credential integration before this computer can start. Your task is saved; retrying the connection will not fix missing configuration.", recovery: "operator" },
  { codes: ["workspace_runtime_update_required", "environment_runtime_update_required", "cloud_project_runtime_update_required", "workload_secret_runtime_update_required", "cloud_launch_attachments_runtime_update_required", "cloud_model_configuration_runtime_update_required", "runtime_agent_unsupported"], title: "Managed runtime update required", detail: "An operator must publish a compatible runtime for this task's selected features. Your task is saved. Reconnecting will not update its managed environment.", recovery: "operator" },
];
export const preparationIssue = (code: string | null | undefined): Issue | null => ISSUES.find(issue => issue.codes.includes(code ?? "")) ?? null;
/** The button that leads to what must change. Some failures only an operator can repair. */
export const RECOVERY: Record<Recovery, { label: string; section: string } | null> = {
  billing: { label: "Review compute access", section: "billing" },
  github: { label: "Review GitHub access", section: "cloud" },
  agent: { label: "Reconnect coding agent", section: "subscriptions" },
  environment: { label: "Review environment", section: "environments" },
  operator: null,
  network: null,
};

const INACTIVE = ["paused", "pausing", "archived", "archiving", "deleting", "deleted"];
const STEPS: [string, string][] = [["repository", "Syncing repository"], ["environment", "Preparing environment"], ["credentials", "Preparing agent access"], ["agent", "Starting agent"]];
const NEXT: Record<string, string> = { repository: "Next: repository sync", environment: "Next: environment setup", credentials: "Next: prepare agent access", agent: "Next: start the coding agent" };

export function preparationProgress(status: PreparationStatus): Progress {
  const lifecycle = status.state ?? "";
  const phase = status.startupPhase ?? "";
  const ready = lifecycle === "ready";
  const inactive = INACTIVE.includes(lifecycle);
  const computer: StepState = ["syncing-repository", "repository-syncing", "starting-agent", "running"].includes(phase) || ready || status.runtimeIngressReady === true ? "completed" : lifecycle === "failed" ? "failed" : inactive ? "pending" : "running";
  const steps: Step[] = [{ key: "computer", title: phase === "resuming" ? "Resuming computer" : "Starting computer", state: computer }];
  for (const [key, title] of STEPS) {
    const reported = status.preparation?.[key]?.state;
    const state: StepState = reported === "running" ? (ready ? "pending" : "running")
      : reported === "completed" || reported === "failed" ? reported
      : key === "repository" && typeof status.startupTimings?.repositoryReadyAt === "number" ? "completed"
      : key === "repository" && !ready && ["syncing-repository", "repository-syncing"].includes(phase) ? "running" : "pending";
    steps.push({ key, title, state });
  }
  const issue = preparationIssue(status.statusCode);
  const failed = lifecycle === "failed" || !!issue || steps.some(step => step.state === "failed");
  const running = steps.filter(step => step.state === "running").map(step => step.title);
  const visible = !inactive && (!ready || failed || running.length > 0);
  const waiting = steps.find(step => step.key !== "computer" && step.state === "pending");
  return {
    steps, visible, failed,
    busy: visible && !failed && lifecycle !== "blocked",
    title: issue?.title ?? (failed ? "Computer preparation needs attention" : running.length ? running.join(" · ") : "Waiting for computer preparation"),
    next: failed ? "Review the failed step below. Your saved message will not be resent." : waiting ? NEXT[waiting.key]! : "Waiting for the current preparation steps to finish",
  };
}

/** A start the provider rejected, which can be asked for again as the same operation. */
export function rejectedStart(status: PreparationStatus): string | null {
  const row = status.allocationRecovery;
  return row?.state === "rejected" && row.errorCode === "cloud_provider_rejected" && row.retryAvailable === true && row.operationId ? row.operationId : null;
}
