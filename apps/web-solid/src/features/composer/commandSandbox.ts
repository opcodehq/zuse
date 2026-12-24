// Whether a computer sandboxes the commands the Zuse agent runs, and how the access menu says so.
// The engine decides and enforces; crates/protocol/src/command_sandbox.rs holds the same wording for desktop.
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { createStore } from "solid-js";
import { describeAccess, type CommandSandboxStatus } from "./commandSandboxText";

const [sandboxes, setSandboxes] = createStore<Record<string, CommandSandboxStatus>>({});
const loading = new Set<string>();

type Id = string | null | undefined;
const isLocal = (device: Id) => !device || device === state.localDeviceId;
const LOCAL = "local ";
const key = (device: Id, chat?: Id) => `${isLocal(device) ? LOCAL : `${device} `}${chat ?? ""}`;

onConnected(() => {
  loading.clear();
  setSandboxes(draft => { for (const id of Object.keys(draft)) delete draft[id]; });
});

/** Undefined until the computer answered, and for one that cannot say. */
export const commandSandbox = (device: Id, chat?: Id): CommandSandboxStatus | undefined => sandboxes[key(device, chat)];
export const accessDescription = describeAccess;

/** The answer can depend on the chat: an Intern's has no sandbox. */
export async function loadCommandSandbox(device: Id, chat?: Id) {
  const id = key(device, chat);
  if (loading.has(id)) return;
  loading.add(id);
  try {
    const status = await rpc.call<CommandSandboxStatus>(M.GET_COMMAND_SANDBOX, {
      ...(chat ? { chatId: chat } : {}),
      ...(isLocal(device) ? {} : { targetDeviceId: device }),
    });
    setSandboxes(draft => { draft[id] = status; });
  } catch {
    // An older engine has no sandbox to report; the menu keeps its ordinary wording.
  } finally {
    loading.delete(id);
  }
}

export async function saveCommandSandbox(enabled: boolean) {
  const status = await rpc.call<CommandSandboxStatus>(M.SET_COMMAND_SANDBOX, { enabled });
  setSandboxes(draft => {
    for (const id of Object.keys(draft)) if (id.startsWith(LOCAL)) draft[id] = { ...draft[id], enabled: status.enabled };
    draft[key(null)] = status;
  });
}
