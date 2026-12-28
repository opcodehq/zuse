// "Managed by your organization", beside a control the administrator locked (crates/ui/src/settings/managed.rs).
import { managedPolicy } from "@/core/managed-policy";
import { Icon } from "@/ui/Icon";
import { For, Show } from "solid-js";
import { t } from "./i18n";
import { Card, Group, Row, WarningStrip } from "./widgets";

export const managedText = () => t("policy-managed", "Managed by your organization");

export function ManagedLock(props: { when?: boolean }) {
  return (
    <Show when={props.when ?? true}>
      <span class="managed-lock">
        <Icon name="access-ask" size={12} />
        {managedText()}
      </span>
    </Show>
  );
}

/** Who set the policy, where it was read from and what is wrong with it. Nothing without one. */
export function ManagedSummary() {
  const summary = () => {
    const { state, organization } = managedPolicy();
    if (state === "refused") return t("policy-refused", "This computer has a policy, but none of it applies.");
    return organization
      ? t("policy-applied", "{ $organization } sets what Zuse may do on this computer.", { organization })
      : t("policy-applied_unnamed", "Your organization sets what Zuse may do on this computer.");
  };
  return (
    <Show when={managedPolicy().state !== "none"}>
      <Group title={managedText()}>
        <Card>
          <Row title={summary()} description={t("policy-read_from", "Read from { $source }", { source: managedPolicy().source })} />
        </Card>
        <For each={managedPolicy().problems ?? []}>
          {(problem) => <WarningStrip>{problem.rule ? `${problem.rule}: ${problem.message}` : problem.message}</WarningStrip>}
        </For>
      </Group>
    </Show>
  );
}
