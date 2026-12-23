// Servers from before message records, or with them turned off. The only code that knows such servers; it goes when
// they do. They take a turn and a steer as commands of their own, and want a lost message reviewed before the next runs.
import { failureClass, failureWording } from "../failureClass";
import { withAttachments } from "../attachmentNote";
import { messageRequest, readInput, type Input, type Intent, type MessageRecord, type MessageState, type Request } from "./contract";

export function olderRequest(sessionId: string, messageId: string, input: Input, intent: Intent): Request {
  const files = input.computerFiles ?? [];
  const submit = (wake: Request["wake"], payload: Record<string, unknown>, attachments: unknown[]): Request =>
    ({ commandId: messageId, sessionId, wake, action: { type: "submit", messageId, payload: { ...payload, messageId }, attachments } });
  // A steer can't carry files: with them the message waits for the turn.
  if (intent === "join-turn" && !files.length && !input.attachments.length) return submit("preserve-sleep", { kind: "steer", prompt: input.text }, []);
  if (intent !== "run" || !input.runSelection) return messageRequest(sessionId, messageId, withoutPlan(input), intent === "run" ? "run" : "queue");
  const selection = withoutPlan(input).runSelection!;
  const request = {
    prompt: withAttachments(input.text, files), ...selection, reasoning: selection.reasoning ?? null,
    // The saved working directory is an absolute path there; the server only takes one inside the task.
    cwd: ".", autoApprove: selection.sandbox === "danger-full-access", resume: null, attachments: files,
  };
  return submit("explicit-resume", { kind: "run", request }, input.attachments);
}
function withoutPlan(input: Input): Input {
  if (!input.runSelection) return input;
  const runSelection = { ...input.runSelection };
  delete runSelection.plan;
  return { ...input, runSelection };
}
export const isSteer = (request: Request) => (request.action.payload as { kind?: string } | undefined)?.kind === "steer";
/** A steer the turn did not take waits for it instead. The refused steer used the message's own id for its command. */
export const steerQueued = (sessionId: string, messageId: string, input: Input): Request =>
  ({ ...messageRequest(sessionId, messageId, withoutPlan(input), "queue"), commandId: `${messageId}:queued` });

export interface OlderRecord extends MessageRecord {
  commandId: string;
  /** Reviewed so a later message could run, not because anybody saw it. */
  superseded: boolean;
}
interface Admission { commandId: string; messageId?: string; text?: string; executionState?: string; unknownReviewed?: boolean; failureClass?: unknown; createdAt?: number }
const STATES: Record<string, MessageState> = { accepted: "accepted", queued: "accepted", starting: "delivered", running: "started", "waiting-input": "started", completed: "finished", cancelled: "cancelled", failed: "failed", "outcome-unknown": "interrupted" };
const admissions = (page: unknown): Admission[] => {
  const rows = (page as { commandAdmissions?: unknown } | null)?.commandAdmissions;
  return (Array.isArray(rows) ? rows : []).filter((row): row is Admission => !!row && typeof row === "object" && typeof row.commandId === "string" && !!row.commandId);
};
const unreviewed = (row: Admission) => row.executionState === "outcome-unknown" && row.unknownReviewed !== true;
const newest = (rows: Admission[]) => rows.reduce<Admission | null>((best, row) => (!best || (row.createdAt ?? 0) >= (best.createdAt ?? 0) ? row : best), null);

/** Records built from what such a server says became of its commands. `settled` were retried or dismissed here, `superseded` only reviewed. */
export function olderRecords(page: unknown, sessionId: string, settled: ReadonlySet<string>, superseded: ReadonlySet<string>): OlderRecord[] {
  const rows = admissions(page);
  const messages = rows.filter(row => row.messageId && typeof row.text === "string");
  const lost = newest(messages.filter(row => (unreviewed(row) || superseded.has(row.commandId)) && !settled.has(row.commandId)));
  const last = newest(messages);
  return messages.map(row => {
    const named = !!failureWording(failureClass(row.failureClass));
    const open = row === lost || (row === last && row.executionState === "failed" && named && !settled.has(row.commandId));
    return {
      commandId: row.commandId, superseded: superseded.has(row.commandId), messageId: row.messageId!, sessionId, state: STATES[row.executionState ?? ""] ?? "other",
      outcomeCode: typeof row.failureClass === "string" ? row.failureClass : undefined, waitingForPerson: row.executionState === "waiting-input",
      attempt: 1, noticeOpen: open, canRetry: open, revision: 0, acceptedAt: row.createdAt ?? 0, input: readInput(row),
    };
  });
}
/** The commands whose lost outcome keeps such a server from taking more. */
export const lostCommands = (page: unknown) => admissions(page).filter(unreviewed).map(row => row.commandId);
/** Says a lost message was seen. It never runs again by this. */
export const reviewRequest = (sessionId: string, command: string): Request =>
  ({ commandId: `${command}:reviewed`, sessionId, wake: "preserve-sleep", action: { type: "review-unknown", interruptedCommandId: command } });
