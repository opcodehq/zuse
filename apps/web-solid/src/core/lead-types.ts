/** The lead: one chat per computer that answers the person's other chats (crates/protocol/src/lead.rs). */
/** The engine makes the lead under this id the first time its mode is set, so every app starts the same one. */
export const LEAD_ID = "lead";
export type LeadMode = "off" | "ask" | "auto";
export interface Lead {
  mode: LeadMode;
  /** The chats that wait for the person. */
  cases: LeadCase[];
}
/** One stopped chat. It goes once it is answered, skipped or has moved on. */
export interface LeadCase {
  id: string;
  chatId: string;
  title: string;
  /** What the chat's agent said it needs. */
  ask: string;
  /** Pictures the agent made since the person last wrote, on the chat's computer. */
  images?: LeadImage[];
  /** What the lead would answer. */
  reply: string;
  stoppedAt: number;
}
export interface LeadImage {
  name: string;
  path: string;
  /** What the lead would answer to choose this one, when the pictures are versions to choose from. */
  reply?: string;
}
export type LeadCommand =
  | { kind: "setMode"; mode: LeadMode }
  | { kind: "send"; caseId: string; text: string }
  | { kind: "skip"; caseId: string };
