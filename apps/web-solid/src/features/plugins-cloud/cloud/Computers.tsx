// Cloud → Your computers: the computers enrolled to run commands from cloud chats.
// Mirrors crates/ui/src/settings/cloud_chat_computers.rs. Bridge enrollments only.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { IconButton, Menu } from "@/ui/primitives";
import { createEffect, createSignal, For, Show } from "solid-js";
import { bound, errorText, owner, ownerKey } from "../account";
import { Action, ErrorStrip, Group, Row } from "../ui";

type Computer = {
  deviceId: string;
  name: string;
  platform: string;
  alwaysAllowed: boolean;
  connected: boolean;
};

const platforms: Record<string, string> = { macos: "macOS", linux: "Linux", windows: "Windows" };

/** Computers are the person's in every workspace, so each one's chats can use them. */
export function Computers() {
  const [computers, setComputers] = createSignal<Computer[]>([]);
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [renaming, setRenaming] = createSignal<{ id: string; name: string } | null>(null);
  async function run(action: "list" | "rename" | "revoke" | "forget" = "list", deviceId?: string, name?: string) {
    const current = owner();
    if (!current) return;
    const stale = () => ownerKey(owner()) !== ownerKey(current);
    setBusy(true);
    setError("");
    try {
      if (action !== "list") await rpc.call(M.CLOUD_COMPUTER_CONTROL, bound(current, { action, deviceId, ...(name ? { name } : {}) }));
      const rows = await rpc.call<Computer[]>(M.CLOUD_COMPUTER_CONTROL, bound(current, { action: "list" }));
      if (!stale() && Array.isArray(rows)) setComputers(rows);
    } catch (e) {
      if (!stale()) setError(errorText(e, "Couldn't load your computers."));
    } finally {
      if (!stale()) setBusy(false);
    }
  }
  const rename = (event: Event) => {
    event.preventDefault();
    const row = renaming();
    const name = row?.name.trim();
    if (!row || !name || name.length > 128) return;
    setRenaming(null);
    void run("rename", row.id, name);
  };
  createEffect(
    () => ownerKey(owner()),
    () => {
      setComputers([]);
      setRenaming(null);
      setBusy(false);
      void run();
    },
  );
  return (
    <Show when={owner()}>
      <Group
        title="Your computers"
        help="Cloud chats can run commands on these computers. Each command asks you first. Turn this on from the desktop app on each computer."
      >
        <For each={computers()}>
          {(computer) => (
            <Show
              when={renaming()?.id === computer.deviceId}
              fallback={
                <Row
                  title={computer.name}
                  description={`${platforms[computer.platform] ?? computer.platform} · ${computer.connected ? "Online" : "Offline"}${computer.alwaysAllowed ? " · Always allowed" : ""}`}
                  action={
                    <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`More for ${computer.name}`} disabled={busy()} />} items={[
                      { label: "Rename", icon: "pen", onSelect: () => setRenaming({ id: computer.deviceId, name: computer.name }) },
                      ...(computer.alwaysAllowed ? [{ label: "Stop running without asking", icon: "restart", onSelect: () => void run("revoke", computer.deviceId) }] : []),
                      { label: "Remove", icon: "trash-bin-minimalistic", danger: true, onSelect: () => void run("forget", computer.deviceId) },
                    ]} />
                  }
                />
              }
            >
              <form class="pc-row" onSubmit={rename}>
                <div class="cs-inline">
                  <input class="field" aria-label="Computer name" maxlength={128} value={renaming()!.name} onInput={event => setRenaming({ id: computer.deviceId, name: event.currentTarget.value })} />
                  <Action onClick={() => setRenaming(null)}>Cancel</Action>
                  <Action primary type="submit" disabled={!renaming()!.name.trim()}>Save</Action>
                </div>
              </form>
            </Show>
          )}
        </For>
        <Show when={computers().length === 0 && !busy()}>
          <Row title="No computers yet" description="Allow cloud chats from Settings in the desktop app." />
        </Show>
      </Group>
      <Show when={error()}>{(text) => <ErrorStrip onDismiss={() => setError("")}>{text()}</ErrorStrip>}</Show>
    </Show>
  );
}
