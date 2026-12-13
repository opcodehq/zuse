import { createEffect, createMemo, Show, untrack } from "solid-js";
import { openPlugins } from "@/features/plugins-cloud";
import { signedIn } from "@/features/plugins-cloud/account";
import { cardConnection } from "@/features/plugins-cloud/plugins/card";
import { cardLocked, definition, openFromCard, plugins, refresh } from "@/features/plugins-cloud/plugins/state";
import { Button } from "@/ui/primitives";
import { Icon } from "@/ui/Icon";
import type { parseConnectCard } from "./connect-card";

export function PluginConnectCard(props: { card: NonNullable<ReturnType<typeof parseConnectCard>> }) {
  createEffect(() => props.card.plugin, () => untrack(() => {
    if (!cardLocked()) refresh();
  }));
  const plugin = createMemo(() => definition(props.card.plugin));
  const connection = createMemo(() => cardConnection(plugins.snapshot, plugin()));
  const status = () => {
    if (plugins.setup) return "Finish or cancel the current plugin setup first.";
    if (plugins.error) return plugins.error;
    if (props.card.reconnect) return "Reconnect this integration to renew access.";
    return connection().message;
  };
  return (
    <section class="t-connect-card" aria-label={`Connect ${plugin()?.name ?? props.card.plugin}`}>
      <div class="t-connect-heading"><Icon name="settings-plugins" size={18} /><strong>{plugin()?.name ?? props.card.plugin}</strong></div>
      <Show when={props.card.reason}><p>{props.card.reason}</p></Show>
      <Show when={plugin()?.description}><p>{plugin()?.description}</p></Show>
      <p role="status">{status()}</p>
      <Button variant="primary" size="sm" disabled={cardLocked()} onClick={() => openFromCard(props.card.plugin, props.card.reconnect, openPlugins)}>
        {!signedIn() ? "Sign in" : props.card.reconnect ? "Reconnect" : connection().connected ? "Manage" : "Connect"}
      </Button>
    </section>
  );
}
