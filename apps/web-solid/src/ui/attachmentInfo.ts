import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { createStore } from "solid-js";

const [sizes, setSizes] = createStore<Record<string, number | null>>({});
const pending = new Map<string, Promise<void>>();
const key = (device: string | null, path: string) => `${device ?? ""}\0${path}`;
export const attachmentSizeFor = (device: string | null, path: string) => sizes[key(device, path)] ?? undefined;

/** Ask the owning engine for metadata, without transferring attachment contents. */
export function loadAttachmentInfo(device: string | null, path: string) {
  const id = key(device, path);
  if (sizes[id] !== undefined) return;
  if (pending.has(id)) return pending.get(id);
  const request = rpc.call<{ size?: number; nextOffset: number; done: boolean }>(M.READ_ATTACHMENT_CHUNK, { path, targetDeviceId: device, metadataOnly: true }).then(reply => {
    // Older engines ignore metadataOnly; a complete first chunk still gives its size.
    const size = reply.size ?? (reply.done ? reply.nextOffset : undefined);
    setSizes(draft => { draft[id] = size !== undefined && Number.isSafeInteger(size) && size >= 0 ? size : null; });
  }, () => { setSizes(draft => { draft[id] = null; }); }).finally(() => pending.delete(id));
  pending.set(id, request);
  return request;
}
