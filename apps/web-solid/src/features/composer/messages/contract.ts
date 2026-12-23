// The message contract (crates/protocol/src/messages.rs), held to the same fixtures by contract.test.ts
// (crates/protocol/fixtures/messages). Every set of strings here can grow: an unknown held reason reads as waiting, an
// unknown state as sent, an unknown refusal keeps its own code.

export const MESSAGE_RECORD_VERSION = 1;
export const CONVERSATION_SETTINGS_VERSION = 1;

type Json = Record<string, unknown>;

/** What a message runs with, as the composer showed it. */
export interface RunSelection { harness: string; model: string; reasoning?: string | null; modelOptions: Json; sandbox: string; payer?: Json; plan?: boolean }
export interface Input { runSelection?: RunSelection; text: string; attachments: Json[]; computerFiles?: string[]; fileRefs: string[]; skillRefs: string[]; annotations: string[]; asGoal: boolean }
export const inputOf = (text: string, runSelection?: RunSelection, attachments: Json[] = [], computerFiles: string[] = []): Input => ({
  ...(runSelection ? { runSelection } : {}), text, attachments, ...(computerFiles.length ? { computerFiles } : {}), fileRefs: [], skillRefs: [], annotations: [], asGoal: false,
});

const STATES = ["accepted", "held", "delivered", "started", "finished", "failed", "cancelled", "interrupted"] as const;
export type MessageState = (typeof STATES)[number] | "other";
const stateOf = (value: unknown): MessageState => (STATES as readonly unknown[]).includes(value) ? (value as MessageState) : "other";

export interface MessageRecord {
  messageId: string; sessionId: string; state: MessageState; heldReason?: string; outcomeCode?: string; waitingForPerson: boolean;
  attempt: number; retryCause?: string; noticeOpen: boolean; canRetry: boolean; revision: number; position?: number; queueId?: string;
  turnId?: string; acceptedAt: number; input: Input;
}
export interface MessageReceipt { messageId: string; state: MessageState; heldReason?: string; attempt: number; revision: number }

const object = (value: unknown): Json | null => (value && typeof value === "object" && !Array.isArray(value) ? (value as Json) : null);
const text = (value: unknown) => (typeof value === "string" ? value : undefined);
const number = (value: unknown) => (typeof value === "number" ? value : undefined);
const list = <T>(value: unknown) => (Array.isArray(value) ? (value as T[]) : []);

export function readInput(value: unknown): Input {
  const row = object(value) ?? {};
  const selection = object(row.runSelection);
  return { ...inputOf(text(row.text) ?? "", selection ? (selection as unknown as RunSelection) : undefined, list(row.attachments), list(row.computerFiles)), fileRefs: list(row.fileRefs), skillRefs: list(row.skillRefs), annotations: list(row.annotations), asGoal: row.asGoal === true };
}
export function readRecord(value: unknown): MessageRecord | null {
  const row = object(value);
  const messageId = text(row?.messageId);
  if (!row || !messageId) return null;
  return {
    messageId, sessionId: text(row.sessionId) ?? "", state: stateOf(row.state), heldReason: text(row.heldReason), outcomeCode: text(row.outcomeCode),
    waitingForPerson: row.waitingForPerson === true, attempt: number(row.attempt) ?? 1, retryCause: text(row.retryCause), noticeOpen: row.noticeOpen === true,
    canRetry: row.canRetry === true, revision: number(row.revision) ?? 0, position: number(row.position), queueId: text(row.queueId), turnId: text(row.turnId),
    acceptedAt: number(row.acceptedAt) ?? 0, input: readInput(row.input),
  };
}
/** Null from a server that keeps no message records. */
export function readReceipt(reply: unknown): MessageReceipt | null {
  const row = object(object(reply)?.message);
  const messageId = text(row?.messageId);
  return row && messageId ? { messageId, state: stateOf(row.state), heldReason: text(row.heldReason), attempt: number(row.attempt) ?? 1, revision: number(row.revision) ?? 0 } : null;
}

export interface SettingsView { sessionId: string; settings: RunSelection | null; revision: number; changedBy?: string; changedAt?: number; fixed: string[] }
export function readSettings(value: unknown): SettingsView | null {
  const row = object(value);
  if (!row || typeof row.sessionId !== "string" || typeof row.revision !== "number") return null;
  return { sessionId: row.sessionId, settings: object(row.settings) as RunSelection | null, revision: row.revision, changedBy: text(row.changedBy), changedAt: number(row.changedAt), fixed: list(row.fixed) };
}
export interface ModelPick { harness: string; model: string; reasoning?: string; modelOptions: Json; payer?: Json }
/** Names only what changed, so two people changing different things don't undo each other. */
export interface SettingsPick { model?: ModelPick; access?: string; plan?: boolean }

/**
 * What one history read says. A part the server doesn't name, or has turned off, is null: records and settings are each
 * read every time, never remembered from an earlier read.
 */
export function readHistory(page: unknown): { records: MessageRecord[] | null; settings: SettingsView | null; settingsKept: boolean } {
  const row = object(page) ?? {};
  const settingsKept = (number(row.conversationSettingsVersion) ?? 0) >= CONVERSATION_SETTINGS_VERSION;
  return {
    records: (number(row.messageRecordVersion) ?? 0) >= MESSAGE_RECORD_VERSION ? list(row.messages).flatMap(item => readRecord(item) ?? []) : null,
    settings: settingsKept ? readSettings(row.conversationSettings) : null,
    settingsKept,
  };
}
/** A reply that names none of these says nothing of messages or settings: what an earlier one said still holds. */
export const saysNothing = (page: unknown) => {
  const row = object(page) ?? {};
  return ["commandAdmissions", "registeredConversations", "queuePaused", "messageRecordVersion", "conversationSettingsVersion"].every(field => row[field] === undefined || row[field] === null);
};

// ---- requests

export interface Request { commandId: string; sessionId: string; wake: "preserve-sleep" | "explicit-resume"; action: Json & { type: string } }
export type Intent = "run" | "queue" | "join-turn";

/** The one request a message is sent as. */
export const messageRequest = (sessionId: string, messageId: string, input: Input, intent: Intent): Request => ({
  commandId: messageId, sessionId, wake: "explicit-resume",
  action: { type: "queue", queueId: messageId, messageId, input, holdForTurnEnd: intent === "queue", ...(intent === "join-turn" ? { joinTurn: true } : {}) },
});

export type Verb = { verb: "retry" | "dismiss" | "remove" | "send-now" | "join-turn" } | { verb: "edit"; input: Input } | { verb: "move"; toIndex: number };
/** The one request an act is sent as. `commandId` is minted once per click and kept while the request is sent again. */
export function actRequest(commandId: string, record: MessageRecord, verb: Verb): Request {
  const { messageId, revision, sessionId } = record;
  const row = { queueId: record.queueId ?? messageId, revision };
  const action = (): Request["action"] => {
    switch (verb.verb) {
      case "retry": case "dismiss": return { type: verb.verb, messageId };
      case "remove": return { type: "delete", ...row };
      case "edit": return { type: "edit", ...row, input: verb.input };
      case "move": return { type: "move", ...row, toIndex: verb.toIndex };
      case "send-now": return { type: "send-now", ...row };
      case "join-turn": return { type: "steer-now", ...row, explicit: true };
    }
  };
  return { commandId, sessionId, wake: verb.verb === "retry" || verb.verb === "send-now" ? "explicit-resume" : "preserve-sleep", action: action() };
}

// ---- held and refused

/** Accepted and waiting. None of these is ever a refusal. */
export type HeldKind = "computer" | "turn" | "attention";
/** What a held message waits for: its computer (nothing to show but the thinking indicator), its turn, or a person. */
export function heldKind(reason: string | undefined): HeldKind {
  switch (reason) {
    case "computer-asleep": case "computer-waking": case "computer-updating": case "agent-updating": case "computer-restarting":
    case "computer-recreating": case "computer-starting": case "moving-to-another-computer": return "computer";
    case "computer-needs-attention": case "plan-or-credits-needed": case "sender-access-changed": return "attention";
    default: return "turn";
  }
}

export type RefusalReason = "invalid" | "not-allowed" | "conversation-unavailable" | "model-not-offered" | "agent-not-connected" | "file-missing" | "same-id-different-content" | "plan-or-credits-needed" | "message-changed" | "other";
export interface Refusal { reason: RefusalReason; code: string }
const REFUSALS: Record<string, RefusalReason> = {
  cloud_task_input_invalid: "invalid", cloud_task_input_too_large: "invalid", cloud_task_command_too_large: "invalid", cloud_task_command_identity_invalid: "invalid",
  cloud_task_message_invalid: "invalid", cloud_task_assets_too_large: "invalid", cloud_task_queue_identity_invalid: "invalid", cloud_task_queue_full: "invalid",
  cloud_task_message_source_not_allowed: "not-allowed", workspace_sharing_changed: "not-allowed", agent_connection_personal_only: "not-allowed", cloud_task_settings_fixed: "not-allowed",
  cloud_task_session_not_registered: "conversation-unavailable", cloud_workspace_unavailable: "conversation-unavailable",
  cloud_handoff_in_progress: "conversation-unavailable", cloud_chat_moved: "conversation-unavailable",
  cloud_task_model_not_installed: "model-not-offered", cloud_task_model_required: "model-not-offered", cloud_task_model_reasoning_invalid: "model-not-offered",
  cloud_task_model_option_invalid: "model-not-offered", cloud_task_agent_required: "model-not-offered", cloud_task_agent_not_installed: "model-not-offered", workspace_agent_switch_update_required: "model-not-offered",
  agent_connection_required: "agent-not-connected", workspace_model_connection_required_for_shared_edit: "agent-not-connected",
  cloud_task_queue_identity_conflict: "same-id-different-content", cloud_task_command_idempotency_conflict: "same-id-different-content",
  workspace_plan_required: "plan-or-credits-needed", cloud_entitlement_required: "plan-or-credits-needed", cloud_billing_hold: "plan-or-credits-needed",
  cloud_billing_period_missing: "plan-or-credits-needed", cloud_usage_hold: "plan-or-credits-needed", cloud_usage_plan_required: "plan-or-credits-needed",
  cloud_member_limit_reached: "plan-or-credits-needed", workspace_machine_limit_reached: "plan-or-credits-needed", workspace_agreement_expired: "plan-or-credits-needed",
  cloud_task_queue_not_found: "message-changed", cloud_task_queue_already_claimed: "message-changed", cloud_task_queue_changed: "message-changed",
  cloud_task_queue_edit_locked: "message-changed", cloud_task_message_not_retryable: "message-changed",
};
export const refusalOf = (code: string): Refusal => ({ reason: Object.hasOwn(REFUSALS, code) ? REFUSALS[code]! : "other", code });
export const REFUSAL_TABLE: Readonly<Record<string, RefusalReason>> = REFUSALS;
