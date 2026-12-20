// Intern calls go out under their names from before Zappers were renamed
// Interns: this hosted client can reach an engine that predates the rename,
// and every engine accepts the old names. Mirrors
// `zuse_protocol::interns::legacy`. Legacy, remove after one release.
import { M } from "./methods";

const METHOD: Record<string, string> = {
  [M.CONTROL_INTERN_COMMAND]: "ZapperCommand",
  [M.CONTROL_WATCH_INTERNS]: "WatchZappers",
  [M.CONTROL_INTERN_FILES]: "ZapperFiles",
  [M.CONTROL_INTERN_EVENTS]: "ZapperEvents",
  [M.CONTROL_INTERN_ISSUE]: "ZapperIssue",
  [M.CONTROL_ACK_INTERN_EVENTS]: "AckZapperEvents",
};
const ID_FIELD = "zapperId";
const ZOT_ID_FIELD = "zotId";
const WORKER_PREFIX = "intern-worker-";
const LEGACY_WORKER_PREFIX = "zapper-worker-";

/** The name to send an Intern method under. */
export const wireMethod = (method: string) => METHOD[method] ?? method;

/** Request fields as engines from before the rename read them. */
export function wireParams(params: Record<string, unknown>): Record<string, unknown> {
  const { internId, ...rest } = params;
  const out: Record<string, unknown> = internId === undefined ? rest : { ...rest, [ID_FIELD]: internId };
  const action = out.action as { type?: string; worker?: { chatId?: string } } | undefined;
  const chatId = action?.type === "delegate" ? action.worker?.chatId : undefined;
  if (chatId?.startsWith(WORKER_PREFIX))
    out.action = { ...action, worker: { ...action!.worker, chatId: LEGACY_WORKER_PREFIX + chatId.slice(WORKER_PREFIX.length) } };
  return out;
}

/** Events from any engine, with the current `internId` field. */
export function eventsFromWire<T>(events: T[]): T[] {
  return events.map((event) => {
    const { [ID_FIELD]: legacy, [ZOT_ID_FIELD]: zotLegacy, ...rest } = event as Record<string, unknown>;
    const id = legacy ?? zotLegacy;
    return (id === undefined ? event : { internId: id, ...rest }) as T;
  });
}
