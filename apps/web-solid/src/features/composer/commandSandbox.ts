// Whether a computer sandboxes the commands Zuse's own agent runs, and how the access menu says so.
// The engine decides and enforces; crates/protocol/src/command_sandbox.rs holds the same wording for desktop.
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { navigate } from "@/core/view";
import { toast } from "@/ui/primitives";
import { createStore } from "solid-js";
import { describeAccess, type CommandSandboxStatus } from "./commandSandboxText";

const [sandboxes, setSandboxes] = createStore<Record<string, CommandSandboxStatus>>({});
const loading = new Set<string>();

const isLocal = (device: string | null | undefined) => !device || device === state.localDeviceId;
const key = (device: string | null | undefined) => (isLocal(device) ? "local" : device!);
const target = (device: string | null | undefined) => (isLocal(device) ? {} : { targetDeviceId: device });
const store = (device: string | null | undefined, status: CommandSandboxStatus) =>
  setSandboxes(draft => { draft[key(device)] = status; });

onConnected(() => {
  loading.clear();
  setSandboxes(draft => { for (const id of Object.keys(draft)) delete draft[id]; });
});

/** Undefined until the computer answered, and for one that cannot say. */
export const commandSandbox = (device: string | null | undefined): CommandSandboxStatus | undefined => sandboxes[key(device)];
export const accessDescription = describeAccess;

export async function loadCommandSandbox(device: string | null | undefined) {
  const id = key(device);
  if (loading.has(id)) return;
  loading.add(id);
  try {
    const status = await rpc.call<CommandSandboxStatus>(M.GET_COMMAND_SANDBOX, target(device));
    store(device, status);
    if (status.introduce) await introduce(device);
  } catch {
    // An older engine has no sandbox to report; the menu keeps its ordinary wording.
  } finally {
    loading.delete(id);
  }
}

/** Chats from before the sandbox now use it. Said once per computer, whichever client gets there first. */
async function introduce(device: string | null | undefined) {
  store(device, await rpc.call<CommandSandboxStatus>(M.SET_COMMAND_SANDBOX, { introduced: true, ...target(device) }));
  toast("Commands in your existing chats now run in a sandbox, unless the chat has full access.", "default", {
    label: "Settings",
    run: () => navigate({ kind: "settings", section: "defaults" }),
  });
}

export async function saveCommandSandbox(enabled: boolean) {
  store(null, await rpc.call<CommandSandboxStatus>(M.SET_COMMAND_SANDBOX, { enabled }));
}
