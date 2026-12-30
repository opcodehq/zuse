// Wire contracts from crates/protocol/src/interns.rs (Intern is the engine name).
export interface InternAvatar {
  mascot: string;
  color: string;
}
export interface InternModel {
  harness: string;
  model: string | null;
  modelOptions?: Record<string, unknown>;
}
export interface InternRepository {
  deviceId: string;
  spaceId: string;
}
export interface InternConfig {
  name: string;
  purpose: string;
  homeDeviceId: string;
  repositories: InternRepository[];
  coordinatorModel: InternModel;
  workerDeviceId: string;
  maxConcurrentWorkers: number;
  maxFollowups: number;
  avatar?: InternAvatar;
  avatarImage?: string;
  /** Absent means off. */
  weeklyReview?: boolean;
  /** Absent means on. */
  autoMemory?: boolean;
  collaborators?: string[];
}
export type InternStatus = "active" | "paused" | "stopped" | "archived";
export interface InternWorker {
  chatId: string;
  deviceId: string;
  spaceId: string;
  objective: string;
  followups: number;
  queuePosition?: number;
}
import type { Lead, LeadCommand } from "./lead-types";
export interface InternDecision {
  id: string;
  workerChatId: string | null;
  question: string;
  answer: string | null;
}
export type IssueStatus =
  | "backlog"
  | "todo"
  | "inProgress"
  | "needsYou"
  | "blocked"
  | "inReview"
  | "done"
  | "canceled";
export type IssuePriority = "urgent" | "high" | "normal" | "low";
export type IssueOwner = { type: "intern" } | { type: "user" } | { type: "thread"; chatId: string };
export interface IssueDetails {
  title: string;
  description: string;
  status: IssueStatus;
  priority: IssuePriority;
  assigned: boolean;
  dueDate: string | null;
  labels: string[];
  relations: string[];
  owner?: IssueOwner;
  doneCriteria?: string;
  outOfScope?: string;
  parent?: string;
}
export type IssueDeliveryState = "queued" | "retrying" | "sent" | "answered" | "cancelled" | "held";
/** Where a person's comment went. "sent" is queue acceptance, not proof it was handled. */
export interface IssueDelivery {
  chatId: string;
  state: IssueDeliveryState;
  detail?: string;
  reply?: string;
}
/** One typed before/after value; plain text, never markup. */
export interface IssueChange {
  field: string;
  before?: string;
  after?: string;
}
export interface IssueActivity {
  id: string;
  actor?: string | null;
  createdAt: number;
  kind: string;
  text: string;
  replyTo?: string | null;
  delivery?: IssueDelivery;
  thread?: string;
  changes?: IssueChange[];
}
export interface InternIssue {
  id: string;
  number: number;
  details: IssueDetails;
  createdAt: number;
  updatedAt: number;
  threads: string[];
  pullRequests: { url: string; title: string }[];
  activity: IssueActivity[];
}
export interface Intern {
  id: string;
  revision: number;
  activityRevision: number;
  config: InternConfig;
  status: InternStatus;
  coordinatorChatId: string;
  previousCoordinatorChats: string[];
  workers: InternWorker[];
  decisions: InternDecision[];
  issues: InternIssue[];
  /** Set on the lead only. */
  lead?: Lead;
  /** Created folders, empty ones included; engines before folders omit it. */
  folders?: string[];
  folderIds?: Record<string, string>;
}
export interface InternFile {
  itemId?: string;
  path: string;
  version: number;
  content: string;
  /** When this version was written; versions from before dates were kept have none. */
  updatedAt?: number;
  /** This version deleted the file; only histories list deletions. */
  deleted?: boolean;
}
export interface InternFileVersion {
  itemId?: string;
  path: string;
  version: number;
}
export interface InternEvent {
  id: string;
  internId: string;
  workerChatId: string;
  kind: string;
  summary: string;
  acknowledged: boolean;
}
export type InternAction =
  | { type: "create" | "configure"; config: InternConfig }
  | { type: "setIdentity"; name?: string; mascot?: string; color?: string }
  | { type: "setStatus"; status: InternStatus }
  | { type: "adoptWorker"; worker: InternWorker }
  | {
      type: "delegate";
      issueId?: string;
      worker: InternWorker;
      model: InternModel;
      base: string;
    }
  | { type: "messageWorker"; chatId: string; text: string; automatic: boolean }
  | { type: "stopWorker" | "archiveWorker" | "releaseWorker"; chatId: string }
  | { type: "decide"; decision: InternDecision }
  | {
      type: "writeFile";
      path: string;
      content: string;
      expectedVersion: number;
    }
  | {
      type: "restoreFile";
      path: string;
      version: number;
      expectedVersion: number;
    }
  | { type: "deleteFile"; path: string; expectedVersion: number }
  | { type: "moveFile"; path: string; to: string; expectedVersion: number }
  | { type: "createFolder"; path: string }
  | { type: "moveFolder"; path: string; to: string; files: InternFileVersion[] }
  | { type: "deleteFolder"; path: string; files: InternFileVersion[] }
  | {
      type: "createIssue" | "editIssue";
      issueId: string;
      details: IssueDetails;
    }
  | {
      type: "linkIssueThread" | "unlinkIssueThread";
      issueId: string;
      chatId: string;
    }
  | {
      type: "linkIssuePullRequest";
      issueId: string;
      url: string;
      title: string;
    }
  | { type: "unlinkIssuePullRequest"; issueId: string; url: string }
  | {
      type: "commentIssue";
      issueId: string;
      text: string;
      replyTo?: string | null;
    }
  | { type: "askUser"; issueId: string; question: string; recommendation?: string }
  | { type: "closeIssue"; issueId: string; outcome: "merged" | "dropped"; note: string }
  | { type: "lead"; lead: LeadCommand }
  | { type: "freshConversation" | "delete" };
export interface InternCommand {
  commandId: string;
  internId: string;
  expectedRevision: number | null;
  action: InternAction;
}
