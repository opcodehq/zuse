import { createEffect, Show, untrack } from "solid-js";
import { openPlugins } from "@/features/plugins-cloud";
import { signedIn, signIn, user } from "@/features/plugins-cloud/account";
import { activeAttempt, connect, definition, plugins, refresh, selectWorkspace, tenant } from "@/features/plugins-cloud/plugins/state";
import { Button } from "@/ui/primitives";
import { Icon } from "@/ui/Icon";
import type { parseConnectCard } from "./connect-card";

export function PluginConnectCard(props: { card: NonNullable<ReturnType<typeof parseConnectCard>> }) {
  createEffect(() => props.card.plugin, () => untrack(() => {
    if (!plugins.setup && !plugins.busy && !activeAttempt()) refresh();
  }));
  const plugin = () => definition(props.card.plugin);
  const connected = () => !props.card.reconnect && plugins.snapshot?.connections.some(row => row.pluginId === plugin()?.id && row.state === "connected" && row.enabled !== false);
  const action = async () => {
    if (!signedIn()) { void signIn(); return; }
    const account = user()?.id;
    // New custom drafts are personal; existing workspace installations keep their scope.
    const workspaceEntry = plugins.snapshot?.connections.some(row => row.pluginId === plugin()?.id && row.owner === "organization");
    if (plugin()?.custom && !workspaceEntry && account && tenant() !== `personal:${account}`) {
      await selectWorkspace(`personal:${account}`);
      if (user()?.id !== account || tenant() !== `personal:${account}`) return;
    }
    const current = plugin();
    openPlugins(current?.id ?? null);
    if (current && !connected()) connect(current);
  };
  return (
    <section class="t-connect-card" aria-label={`Connect ${plugin()?.name ?? props.card.plugin}`}>
      <div class="t-connect-heading"><Icon name="dither-plug" size={18} /><strong>{plugin()?.name ?? props.card.plugin}</strong></div>
      <Show when={props.card.reason}><p>{props.card.reason}</p></Show>
      <Show when={plugin()?.description}><p>{plugin()?.description}</p></Show>
      <p role="status">{connected() ? "Connected · available to your agents" : plugins.error ?? "Review the integration and connect securely. Credentials stay out of chat."}</p>
      <Button variant="primary" size="sm" disabled={plugins.busy} onClick={action}>{!signedIn() ? "Sign in" : connected() ? "Manage" : props.card.reconnect ? "Reconnect" : "Connect"}</Button>
    </section>
  );
}
