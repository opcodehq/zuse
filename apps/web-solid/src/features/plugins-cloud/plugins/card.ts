import type { PluginDefinition, PluginSnapshot } from "./catalog";

/** Workspace snapshots include personal connections for sharing, not for use in workspace chats. */
export function cardConnection(snapshot: PluginSnapshot | null, plugin: PluginDefinition | null) {
  const rows = snapshot?.connections.filter(row => row.pluginId === plugin?.id) ?? [];
  const workspace = snapshot?.tenantId.startsWith("organization:");
  const shared = workspace && rows.some(row => row.owner === "organization");
  const active = rows.filter(row => row.state === "connected" && row.enabled !== false);
  // Connect new custom drafts privately. Never move an existing workspace installation.
  const personalTarget = !!plugin?.custom && !plugin.command && !shared;
  if (workspace && active.some(row => row.owner === "organization")) {
    return { personalTarget, connected: true, message: "Connected in the selected workspace." };
  }
  const personal = active.filter(row => row.owner === "user");
  if (personal.length && !plugin?.command) {
    const message = !workspace
      ? "Connected to your account. Share it separately to use it in a workspace."
      : personal.some(row => row.canShare)
        ? 'Connected to your account only. In the desktop app, open Plugins for this workspace and choose "Share with workspace".'
        : "Connected to your account only. This connection isn't available in the selected workspace.";
    return { personalTarget, connected: !shared, message };
  }
  if (active.length && !shared) return { personalTarget, connected: true, message: "Connected on this computer." };
  return { personalTarget, connected: false, message: personalTarget
    ? "Connect to your account first. Workspace chats need a separate sharing step."
    : "Review the integration and connect securely. Credentials stay out of chat." };
}
