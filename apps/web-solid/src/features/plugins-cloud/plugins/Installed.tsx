// Settings → Plugins: connected plugins with on/off and disconnect (desktop PluginsCard::render_installed).
import { managedOff } from "@/core/managed-policy";
import { navigate } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { Button, Menu, Toggle } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { ManagedLock } from "@/features/settings/ManagedLock";
import { discord, loadDiscord } from "@/features/team/discord-state";
import { loadSlack, slack } from "@/features/team/slack-state";
import { cloud, loadRepositories } from "../cloud/state";
import { signedIn, signIn } from "../account";
import { Group, Logo, SearchField, Segmented } from "../ui";
import { catalog, subtitle } from "./catalog";
import { PluginStatus } from "./parts";
import { canManage, disconnect, locked, openDetail, openServerSetup, plugins, reconnect, setEnabled } from "./state";

function describe(state: string, description: string) {
  switch (state) {
    case "connected":
    case "":
      return description;
    case "needs-auth":
      return "Needs authorization";
    case "connecting":
      return "Connecting…";
    case "error":
      return "Connection failed — reconnect from the catalog";
    default:
      return state;
  }
}

export function Installed(props: { onBrowse: () => void }) {
  const [query, setQuery] = createSignal("");
  createEffect(() => signedIn(), (ok) => {
    if (!ok) return;
    if (!slack.loaded) void loadSlack();
    if (!discord.loaded) void loadDiscord();
    if (!cloud.repos.loaded) void loadRepositories();
  });
  const rows = createMemo(() => {
    const definitions = catalog(plugins.snapshot);
    const nativeRows: {
      id: string;
      nativePluginId: string | null;
      label: string;
      description: string;
      domain: string;
      state: string;
      enabled: boolean;
    }[] = [];
    if (slack.connections.length > 0) {
      nativeRows.push({
        id: "native-slack",
        nativePluginId: "slack",
        label: "Slack",
        description: `${slack.connections.length} ${slack.connections.length === 1 ? "workspace" : "workspaces"}: ${slack.connections.map((c) => c.teamName).join(", ")}`,
        domain: "slack.com",
        state: "connected",
        enabled: true,
      });
    }
    if (discord.servers.length > 0) {
      nativeRows.push({
        id: "native-discord",
        nativePluginId: "discord",
        label: "Discord",
        description: `${discord.servers.length} ${discord.servers.length === 1 ? "server" : "servers"}: ${discord.servers.map((s) => s.guildName).join(", ")}`,
        domain: "discord.com",
        state: "connected",
        enabled: true,
      });
    }
    const activeInstalls = cloud.repos.github?.installations.filter((i) => !i.suspended) ?? [];
    if (activeInstalls.length > 0) {
      const repoCount = cloud.repos.projects.length;
      nativeRows.push({
        id: "native-github",
        nativePluginId: "github",
        label: "GitHub",
        description: `${activeInstalls.length} ${activeInstalls.length === 1 ? "installation" : "installations"} · ${repoCount} ${repoCount === 1 ? "repository" : "repositories"}`,
        domain: "github.com",
        state: "connected",
        enabled: true,
      });
    }
    const mcpRows = (plugins.snapshot?.connections ?? []).map((row) => {
      const definition = definitions.find((item) => item.id === row.pluginId);
      return {
        id: row.id,
        nativePluginId: null as string | null,
        label: row.label || definition?.name || "Plugin",
        description: definition ? subtitle(definition) : "",
        domain: definition?.domain ?? "",
        state: row.state,
        enabled: row.enabled !== false,
      };
    });
    return [...nativeRows, ...mcpRows];
  });
  const shown = createMemo(() => {
    const needle = query().trim().toLowerCase();
    return needle ? rows().filter((row) => `${row.label} ${row.description}`.toLowerCase().includes(needle)) : rows();
  });
  return (
    <div class="pc-installed">
      <div class="pc-installed-head">
        <Segmented label="Plugin settings" value="plugins" onChange={() => {}} items={[{ value: "plugins", label: "Plugins", count: rows().length }]} />
        <ManagedLock when={managedOff("pluginsAndMcp")} />
        <span class="pc-grow" />
        <SearchField value={query()} onInput={setQuery} placeholder="Search" label="Search connected plugins" width={192} />
        <Menu
          placement="bottom-end"
          trigger={(trigger) => (
            <button {...trigger} type="button" class="btn" data-variant="outline" data-size="md">
              Add
              <Icon name="alt-arrow-down" size={12} />
            </button>
          )}
          items={[
            { label: "Browse plugins", icon: "widget", onSelect: props.onBrowse },
            { label: "Add MCP server", icon: "plus", disabled: managedOff("pluginsAndMcp") || (signedIn() && (!canManage() || plugins.busy)), onSelect: openServerSetup },
          ]}
        />
      </div>
      <PluginStatus />
      <Group title="Connected">
        <Show
          when={shown().length > 0}
          fallback={
            <div class="pc-installed-empty">
              <strong>{rows().length === 0 ? "No plugins connected yet" : "No connected plugins match your search"}</strong>
              <Show when={rows().length === 0}>
                <span>Connect tools from the catalog so agents can use them in any chat.</span>
                <div class="pc-installed-empty-actions">
                  <Button variant="outline" onClick={() => props.onBrowse()}>
                    Browse plugins
                  </Button>
                  <Show when={!signedIn()}>
                    <Button variant="outline" onClick={() => void signIn()}>
                      Sign in
                    </Button>
                  </Show>
                </div>
              </Show>
            </div>
          }
        >
          <For each={shown()}>
            {(row) => (
              <div class="pc-row pc-installed-row">
                <div class="pc-row-main">
                  <Logo domain={row.domain} name={row.label} size={32} />
                  <div class="pc-row-copy">
                    <div class="pc-row-title pc-truncate">{row.label}</div>
                    <div class="pc-row-description pc-truncate">{describe(row.state, row.description)}</div>
                  </div>
                  <Show
                    when={!row.nativePluginId}
                    fallback={
                      <button
                        type="button"
                        class="btn"
                        data-variant="outline"
                        data-size="sm"
                        onClick={() => {
                          openDetail(row.nativePluginId!);
                          navigate({ kind: "plugins" });
                        }}
                      >
                        Manage
                      </button>
                    }
                  >
                    <Show when={!row.id.startsWith("local-")}>
                      <button
                        type="button"
                        class={row.state === "needs-auth" || row.state === "error" ? "btn" : "btn pc-reveal"}
                        data-variant={row.state === "needs-auth" || row.state === "error" ? "outline" : "ghost"}
                        data-size="sm"
                        disabled={locked()}
                        onClick={() => {
                          if (reconnect(row.id)) navigate({ kind: "plugins" });
                        }}
                      >
                        Reconnect
                      </button>
                    </Show>
                    <button type="button" class="btn pc-reveal" data-variant="ghost" data-size="sm" disabled={locked()} onClick={() => disconnect(row.id)}>
                      Disconnect
                    </button>
                    <Toggle checked={row.enabled} label={row.label} disabled={locked() || (managedOff("pluginsAndMcp") && !row.enabled)} onChange={(value) => setEnabled(row.id, value)} />
                  </Show>
                </div>
              </div>
            )}
          </For>
        </Show>
      </Group>
    </div>
  );
}
