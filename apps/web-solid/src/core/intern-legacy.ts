// Intern calls go out under their names from before Zappers were renamed
// Interns: this hosted client can reach an engine that predates the rename,
// and every engine accepts the old names. Mirrors
// `zuse_protocol::interns::legacy`. Legacy, remove after one release.
import { LEGACY } from "./methods";

const ID_FIELD = "zapperId";
const ZOT_ID_FIELD = "zotId";
const WORKER_PREFIX = "intern-worker-";
const LEGACY_WORKER_PREFIX = "zapper-worker-";

/** The name to send an Intern method under. */
export const wireMethod = (method: string) => LEGACY[method] ?? method;

/** A request as every engine reads it: renamed methods go out under their old names and fields. */
export function wireRequest(method: string, params: unknown): { method: string; params: unknown } {
  const wire = wireMethod(method);
  if (wire === method || !params || typeof params !== "object" || Array.isArray(params)) return { method: wire, params };
  return { method: wire, params: wireParams(params as Record<string, unknown>) };
}

/** Request fields as engines from before the rename read them. */
export function wireParams(params: Record<string, unknown>): Record<string, unknown> {
  const { internId, ...rest } = params;
  const out: Record<string, unknown> = internId === undefined ? rest : { ...rest, [ID_FIELD]: internId };
  const action = out.action as { type?: string; worker?: { chatId?: string } } | undefined;
  const chatId = action?.type === "delegate" ? action.worker?.chatId : undefined;
  if (chatId?.startsWith(WORKER_PREFIX))
    out.action = { ...action, worker: { ...action!.worker, chatId: LEGACY_WORKER_PREFIX + chatId.slice(WORKER_PREFIX.length) } };
  if (out.action !== undefined) out.action = legacyOwners(out.action);
  return out;
}

/** Issue owner tag for the Intern itself: engines from before the rename read only `zapper`. */
export const LEGACY_OWNER_TYPE = "zapper";

/** Whether an issue owner tag names the Intern itself, under either name. */
export const ownerIsIntern = (type: string | undefined) => type === "intern" || type === LEGACY_OWNER_TYPE;

// Issue owners nested anywhere in an action, tagged as every engine reads them.
function legacyOwners(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(legacyOwners);
  if (!value || typeof value !== "object") return value;
  const entries = Object.entries(value as Record<string, unknown>).map(([key, item]) =>
    key === "owner" && (item as { type?: unknown } | null)?.type === "intern"
      ? [key, { ...(item as object), type: LEGACY_OWNER_TYPE }]
      : [key, legacyOwners(item)]);
  return Object.fromEntries(entries);
}

/** Events from any engine, with the current `internId` field. */
export function eventsFromWire<T>(events: T[]): T[] {
  return events.map((event) => {
    const { [ID_FIELD]: legacy, [ZOT_ID_FIELD]: zotLegacy, ...rest } = event as Record<string, unknown>;
    const id = legacy ?? zotLegacy;
    return (id === undefined ? event : { internId: id, ...rest }) as T;
  });
}

// Attention targets and Intern bindings live in synced sidebar preferences. Older engines store and
// read an Intern target as `{kind: "zapper", zapperId}` and bindings as `zapperBindings[].zapperId`.
type Row = Record<string, unknown>;

/** An attention target as every engine reads it. */
export function targetToWire<T extends { kind: string }>(target: T): T | Row {
  if (target.kind !== "intern") return target;
  const rest: Row = { ...(target as unknown as Row) };
  const internId = rest.internId;
  delete rest.internId;
  return { ...rest, kind: "zapper", [ID_FIELD]: internId };
}

/** An attention target from any engine, with current names. */
export function targetFromWire<T>(target: T): T {
  const row = target as Row | null;
  if (row?.kind !== "zapper") return target;
  const rest: Row = { ...row };
  const id = rest[ID_FIELD];
  delete rest[ID_FIELD];
  return { ...rest, kind: "intern", internId: id } as T;
}

/** Sidebar preferences from any engine, with current Intern names. */
export function preferencesFromWire(value: unknown): unknown {
  if (!value || typeof value !== "object" || Array.isArray(value)) return value;
  const { zapperBindings, ...raw } = value as Row;
  const bindings = raw.internBindings ?? zapperBindings;
  return {
    ...raw,
    attention: Array.isArray(raw.attention)
      ? raw.attention.map(entry => entry && typeof entry === "object" ? { ...entry, target: targetFromWire((entry as Row).target) } : entry)
      : raw.attention,
    internBindings: Array.isArray(bindings)
      ? bindings.map(binding => {
        const { [ID_FIELD]: id, ...rest } = (binding ?? {}) as Row;
        return id === undefined ? binding : { internId: id, ...rest };
      })
      : bindings,
  };
}
