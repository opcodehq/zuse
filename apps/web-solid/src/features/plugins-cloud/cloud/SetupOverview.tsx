// Settings Cloud setup checklist: clear step-by-step overview of what's configured vs still needed,
// plus a one-click trigger to launch or re-run the guided Cloud onboarding wizard.
import { hostedBrowser } from "@/core/auth";
import { navigate } from "@/core/view";
import { baseComputerConfigured } from "@/features/checklist/model";
import { discord } from "@/features/team/discord-state";
import { slack } from "@/features/team/slack-state";
import { createEffect, For, Show } from "solid-js";
import { owner, ownerKey, signedIn } from "../account";
import { Action, Group, Row } from "../ui";
import { loadMachine, machine } from "./machine";
import { openOnboarding, type StepId } from "./onboarding";
import { selectCloudTab } from "./pages";
import { agentConnected, agentState, cloud, loadAgents, loadBilling, loadRepositories } from "./state";

interface SetupStep {
  id: string;
  title: string;
  detail: string;
  done: boolean;
  cta: string;
  onAction: () => void;
}

export function CloudSetupOverview() {
  createEffect(() => [ownerKey(owner()), signedIn()] as const, ([key, ok]) => {
    if (!key || !ok) return;
    if (!cloud.billing.loaded) void loadBilling();
    if (!cloud.repos.loaded) void loadRepositories();
    if (!agentState.loaded) void loadAgents();
    if (!machine.loaded) void loadMachine();
  });

  const githubConnected = () => cloud.repos.github?.installations.some((install) => !install.suspended) ?? false;
  const steps = (): SetupStep[] => {
    const planDone = cloud.billing.subscribed === true;
    const reposDone = githubConnected() && cloud.repos.projects.length > 0;
    const agentsDone = agentConnected();
    const baseDone = baseComputerConfigured(machine.value, cloud.billing.subscribed) === true;
    const chatDone = slack.connections.length > 0 || discord.servers.length > 0;
    const openStep = (step: StepId) => () => openOnboarding(step);

    return [
      {
        id: "plan",
        title: "Cloud plan",
        detail: planDone ? "Active Cloud subscription" : "Choose a plan to run cloud machines",
        done: planDone,
        cta: "Choose plan",
        onAction: () => {
          if (hostedBrowser()) navigate({ kind: "settings", section: "billing" });
          else openOnboarding("plan");
        },
      },
      {
        id: "repositories",
        title: "GitHub & repositories",
        detail: reposDone
          ? `${cloud.repos.projects.length} ${cloud.repos.projects.length === 1 ? "repository" : "repositories"} connected`
          : githubConnected()
            ? "GitHub connected — add a repository"
            : "Connect GitHub and pick repositories for cloud tasks",
        done: reposDone,
        cta: "Set up",
        onAction: () => {
          selectCloudTab("setup");
          if (hostedBrowser()) navigate({ kind: "settings", section: "cloud" });
          else openStep("repositories")();
        },
      },
      {
        id: "agents",
        title: "AI agent accounts",
        detail: agentsDone ? "Agent account connected" : "Connect Claude, Codex, or another agent for cloud runs",
        done: agentsDone,
        cta: "Connect",
        onAction: () => {
          if (hostedBrowser()) navigate({ kind: "settings", section: "subscriptions" });
          else openStep("agents")();
        },
      },
      {
        id: "machine",
        title: "Base computer",
        detail: baseDone ? "Base machine image configured" : "Configure base tools and build your machine image",
        done: baseDone,
        cta: "Configure",
        onAction: () => {
          if (hostedBrowser()) navigate({ kind: "settings", section: "machine" });
          else selectCloudTab("machine");
        },
      },
      {
        id: "connectors",
        title: "Slack or Discord",
        detail: chatDone ? "Chat connector linked" : "Optional: start and track cloud tasks from Slack or Discord",
        done: chatDone,
        cta: "Connect",
        onAction: openStep("anywhere"),
      },
    ];
  };

  const completed = () => steps().filter((step) => step.done).length;
  const total = () => steps().length;

  return (
    <Show when={signedIn()}>
      <Group
        title={`Cloud setup checklist (${completed()} of ${total()})`}
        help="Complete these steps to run cloud machines on your repositories."
      >
        <Row
          title="Guided setup"
          description="Walk through repositories, AI agents, connectors, and your base computer step by step."
          action={
            <Action primary onClick={() => openOnboarding("repositories")}>
              {completed() === total() ? "Re-run setup guide" : "Run setup guide"}
            </Action>
          }
        />
        <For each={steps()}>
          {(step) => (
            <Row
              title={step.done ? `✓ ${step.title}` : step.title}
              description={step.detail}
              action={
                step.done
                  ? <span class="pc-muted">Done</span>
                  : <Action onClick={step.onAction}>{step.cta}</Action>
              }
            />
          )}
        </For>
      </Group>
    </Show>
  );
}
