// Discord: native OAuth app connector row in onboarding, and full installation management view.
import { Icon } from "@/ui/Icon";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { Connected, ErrorLine, ListRow, Note } from "@/features/plugins-cloud/cloud/OnboardingParts";
import { Action, ConfirmDialog, Group, PageTitle, Row } from "@/features/plugins-cloud/ui";
import { confirmDiscord, connectDiscord, discord, discordReady, disconnectDiscord, loadDiscord, type DiscordServer } from "./discord-state";

function useDiscord() {
  createEffect(() => discord.loaded, loaded => { if (!loaded) void loadDiscord(); });
  const check = () => void loadDiscord();
  window.addEventListener("focus", check);
  onCleanup(() => window.removeEventListener("focus", check));
}

export function DiscordConnect() {
  useDiscord();
  return (
    <ListRow
      mark={<span class="ob-mark"><Icon name="discord-mark" size={16} /></span>}
      title="Discord"
      sub={
        discord.pending.length
          ? `Confirm ${discord.pending[0]!.userName}${discord.pending[0]!.guildName ? ` in ${discord.pending[0]!.guildName}` : ""}`
          : discord.servers.length
            ? discord.servers.map(row => row.guildName).join(", ")
            : discord.notice ?? "Start cloud tasks from a Discord server"
      }
    >
      <Show
        when={discord.pending[0]}
        fallback={
          <Show when={!discord.servers.length} fallback={<Connected />}>
            <Show when={!discord.loaded || discordReady() || discord.busy} fallback={<span class="ob-row-meta">In Plugins after setup</span>}>
              <button type="button" class="ob-secondary" disabled={!discordReady()} onClick={() => void connectDiscord(discord.canInstall)}>
                {discord.busy === "connect" ? "Opening…" : "Connect"}
              </button>
            </Show>
          </Show>
        }
      >
        {pending => (
          <>
            <button type="button" class="ob-quiet" disabled={!!discord.busy} onClick={() => void confirmDiscord(pending().pendingId, false)}>Decline</button>
            <button type="button" class="ob-secondary" disabled={!!discord.busy} onClick={() => void confirmDiscord(pending().pendingId, true)}>Confirm</button>
          </>
        )}
      </Show>
    </ListRow>
  );
}

export function DiscordSettings() {
  useDiscord();
  const [removing, setRemoving] = createSignal<DiscordServer | null>(null);
  return (
    <div class="pc-page">
      <PageTitle title="Discord" subtitle="Install the Zuse Discord app in your server to start and follow cloud tasks from Discord." />
      <div class="pc-stack">
        <Show when={discord.pending.length}>
          <Group title="Confirm your connection">
            <For each={discord.pending}>
              {row => (
                <Row
                  title={`Confirm ${row.userName}${row.guildName ? ` in ${row.guildName}` : ""}`}
                  description="Tasks triggered from this Discord connection will use this workspace's repositories and cloud usage."
                  action={
                    <>
                      <Action disabled={!!discord.busy} onClick={() => void confirmDiscord(row.pendingId, false)}>Decline</Action>
                      <Action primary disabled={!!discord.busy} onClick={() => void confirmDiscord(row.pendingId, true)}>Confirm</Action>
                    </>
                  }
                />
              )}
            </For>
          </Group>
        </Show>
        <Show when={discord.servers.length}>
          <Group title={`Connected servers (${discord.servers.length})`}>
            <For each={discord.servers}>
              {row => (
                <Row
                  title={row.guildName}
                  description={discord.member ? `Linked as ${discord.member}` : "Discord server connected"}
                  action={
                    <Show when={discord.canInstall}>
                      <Action disabled={!!discord.busy} onClick={() => setRemoving(row)}>Disconnect</Action>
                    </Show>
                  }
                />
              )}
            </For>
          </Group>
        </Show>
        <Group
          title={discord.servers.length ? "Add another Discord server" : "Connect Discord"}
          help="Installs the Zuse Discord OAuth app into a server. Workspace admins can add servers; members can link their Discord account."
        >
          <Row
            title={discord.canInstall ? "Install in a Discord server" : "Link your Discord account"}
            description={discord.notice ?? "Opens Discord in a new tab."}
            action={
              <Action primary busy={discord.busy === "connect"} disabled={!discordReady()} onClick={() => void connectDiscord(discord.canInstall)}>
                {discord.canInstall ? "Connect Discord" : "Link Discord account"}
              </Action>
            }
          />
        </Group>
        <Show when={discord.loaded && !discord.busy && !discord.error && !discord.available}>
          <Note>Discord app connections are unavailable in this workspace.</Note>
        </Show>
        <ErrorLine message={discord.error} />
      </div>
      <Show when={removing()}>
        {row => (
          <ConfirmDialog
            title={`Disconnect ${row().guildName}?`}
            description="Zuse will stop responding in this Discord server. Existing chats are kept."
            confirmLabel="Disconnect"
            onConfirm={() => { void disconnectDiscord(row()); setRemoving(null); }}
            onCancel={() => setRemoving(null)}
          />
        )}
      </Show>
    </div>
  );
}
