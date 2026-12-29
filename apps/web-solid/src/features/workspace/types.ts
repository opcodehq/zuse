// Wire shapes used only by the workspace area, transcribed from crates/protocol (camelCase on the wire).

export type GitFileState =
  | "unchanged"
  | "added"
  | "modified"
  | "deleted"
  | "renamed"
  | "copied"
  | "unmerged"
  | "untracked"
  | "typeChanged";

export interface GitFileStatus {
  path: string;
  oldPath?: string | null;
  index: GitFileState;
  worktree: GitFileState;
}

export interface CheckoutGitStatus {
  checkoutId: string;
  deviceId: string;
  revision: string;
  complete: boolean;
  files: GitFileStatus[];
}

export interface GitWorkspace {
  chatId: string;
  checkoutId: string;
  cwd: string;
  branch: string;
  headSha?: string | null;
  upstream?: string | null;
  ahead: number;
  behind: number;
  files: GitFileStatus[];
  complete: boolean;
  revision: string;
  createdPullRequestUrl?: string | null;
  /** Said beside it, such as that it was opened as the user, not as Zuse. */
  createdPullRequestNote?: string | null;
  /** How the user's settings open a new pull request. */
  openAs?: "ready" | "draft";
}

export interface SourceControlFrame {
  reset?: boolean;
  snapshot?: GitWorkspace | null;
  updatedAt?: number | null;
  refreshing: boolean;
  error?: string | null;
  lastFetchAt?: number | null;
  fetchError?: string | null;
}

/** What `WriteGitText` writes about, and its reply. */
export type GitTextKind = { kind: "commitMessage" } | { kind: "pullRequest"; base: string; baseRepository: string | null };
export interface GitText {
  title: string;
  body: string;
}

export type GitOperation =
  | { action: "stage"; paths: string[] }
  | { action: "unstage"; paths: string[] }
  | { action: "commit"; message: string }
  | { action: "push" }
  | { action: "pull" }
  | { action: "fetch" }
  | { action: "createBranch"; name: string }
  | { action: "switchBranch"; name: string }
  | { action: "createPullRequest"; title: string; body: string; base: string; baseRepository: string | null; draft: boolean };

export interface DiffFileSummary {
  path: string;
  oldPath?: string | null;
  status: string;
  additions: number;
  deletions: number;
  binary?: boolean;
}

export interface CheckoutDiff {
  checkoutId: string;
  deviceId: string;
  cwd: string;
  patch: string;
  files: DiffFileSummary[];
  additions: number;
  deletions: number;
  truncated: boolean;
  checksum: string;
  updatedAt: string;
}

export type WorkspaceEntryKind = "file" | "directory" | "symlink";

export interface WorkspaceEntry {
  mutationRevision?: string | null;
  path: string;
  name: string;
  kind: WorkspaceEntryKind;
  size?: number | null;
  modifiedAt?: string | null;
  ignored: boolean;
  readOnly: boolean;
}

export interface WorkspaceDirectoryPage {
  checkoutId?: string | null;
  directory: string;
  entries: WorkspaceEntry[];
  nextCursor?: string | null;
  truncated: boolean;
}

export interface WorkspaceFileSearchMatch {
  path: string;
  name: string;
  kind: WorkspaceEntryKind;
  score: number;
}

export type ReadOnlyReason =
  | "archived"
  | "binary"
  | "unsupportedEncoding"
  | "mixedLineEndings"
  | "symlink"
  | "tooLarge"
  | "permissionDenied"
  | "notRegularFile"
  | "outsideWorkspace";

export interface WorkspaceFileText {
  checkoutId: string;
  path: string;
  text?: string | null;
  contentHash?: string | null;
  size: number;
  modifiedAt?: string | null;
  encoding: "utf8" | "utf8Bom" | "binary" | "unsupported";
  lineEnding?: "lf" | "crlf" | "mixed" | "none" | null;
  readOnlyReason?: ReadOnlyReason | null;
  truncated: boolean;
}

export type WriteOutcome =
  | { status: "written"; file: { path: string; contentHash: string; size: number; modifiedAt?: string | null } }
  | { status: "conflict"; reason: "changed" | "deleted" | "replaced" | "notRegularFile"; currentContentHash?: string | null };

export interface WorkspaceFileChanges {
  sequence: number;
  resyncRequired: boolean;
  changes: { kind: "created" | "modified" | "removed" | "renamed"; path: string; oldPath?: string | null }[];
}

export interface TerminalSession {
  id: string;
  cwd: string;
  shell: string;
}

export type TerminalEvent =
  | { type: "data"; seq: number; data: string }
  | { type: "exit"; seq: number; exitCode: number; signal?: string | null };

export interface GitHistoryRef {
  kind: "branch" | "remote" | "tag";
  label: string;
}

export interface GitHistoryCommit {
  sha: string;
  parentShas: string[];
  subject: string;
  authorName: string;
  authorEmail: string;
  authoredAt: string;
  refs: GitHistoryRef[];
}

export interface GitHistoryPage {
  commits: GitHistoryCommit[];
  branchTips?: GitHistoryCommit[];
  headSha?: string | null;
  nextCursor?: number | null;
  totalCount?: number | null;
  headCommitCount?: number | null;
  comparison?: { base: string; ahead: number; behind: number } | null;
}

export type ChangeRequestState = "open" | "closed" | "merged";

export interface ChangeRequestSummary {
  provider: string;
  number: number;
  title: string;
  url: string;
  state: ChangeRequestState;
  baseRef: string;
  headRef: string;
  isDraft?: boolean;
  reviewDecision?: string;
}

/** A pull request a chat owns: it receives the pull request's comments, reviews and check results. */
export interface OwnedPullRequest {
  chatKey: string;
  repository: string;
  number: number;
  url: string;
  title: string;
  state: "open" | "closed" | "merged";
  draft?: boolean;
  headRef?: string | null;
  claimedBy: "created" | "pushed" | "manual" | "branch";
  claimedAt: number;
  checks?: "failed" | "passed" | null;
  /** What each kind of activity does: start a turn, add context, or nothing. */
  policy?: PullRequestPolicy;
  /** The cloud computer hosting the chat, for cloud chats. */
  workspaceId?: string | null;
}

export type PullRequestEventAction = "wake" | "context" | "ignore";
export interface PullRequestPolicy {
  actions?: Partial<Record<string, PullRequestEventAction>>;
  bots?: PullRequestEventAction;
}

export interface CheckoutChangeRequestStatus {
  error?: string | null;
  checkoutId: string;
  deviceId: string;
  cwd: string;
  branch: string;
  changeRequest: ChangeRequestSummary | null;
  updatedAt: string;
}

export interface ChangeRequestComment {
  id: string;
  url: string;
  author: { login: string };
  body: string;
  state: string;
  createdAt: string;
  submittedAt: string;
  diffHunk: string;
}

export interface ChangeRequestCheck {
  name: string;
  context: string;
  status: string;
  conclusion: string;
  state: string;
  detailsUrl: string;
  targetUrl: string;
}

export interface ChangeRequestDetail {
  title: string;
  body: string;
  url: string;
  number: number;
  author: { login: string };
  baseRefName: string;
  baseRefOid?: string;
  headRefName: string;
  headRefOid: string;
  ci?: { state: CiState; totalCount: number };
  state: string;
  isDraft: boolean;
  reviewDecision: string;
  mergeable: string;
  additions: number;
  deletions: number;
  comments: ChangeRequestComment[];
  reviews: ChangeRequestComment[];
  /** `diffSide`: `LEFT` when `line` counts in the base file, `RIGHT` in the head. `zuseFinding`: the Zuse Review
   * finding the thread was posted for, parsed by the engine. */
  reviewThreads?: { id: string; isResolved: boolean; isOutdated: boolean; path: string; line?: number | null; diffSide?: string; zuseFinding?: string | null; viewerCanReply?: boolean; viewerCanResolve?: boolean; viewerCanUnresolve?: boolean; comments: ChangeRequestComment[] }[] | null;
  files: { path: string; additions: number; deletions: number }[];
  statusCheckRollup: ChangeRequestCheck[];
  autoMergeRequest?: { mergeMethod: string } | null;
  viewerLogin?: string | null;
}

export type CiState = "noChecks" | "pending" | "passed" | "skipped" | "failed" | "unknown";

export interface ChangeRequestListItem {
  repository?: string;
  headRefOid?: string;
  ci?: { state: CiState; totalCount: number };
  number: number;
  title: string;
  url: string;
  state: ChangeRequestState;
  isDraft: boolean;
  author: { login: string };
  additions: number;
  deletions: number;
  createdAt?: string;
  updatedAt: string;
  reviewDecision?: string;
  mergeability?: string;
  viewerDidAuthor?: boolean | null;
  viewerReviewRequested?: boolean | null;
}

export interface ChangeRequestPage {
  items: ChangeRequestListItem[];
  nextCursor?: string | null;
  totalCount?: number | null;
}

export type ChangeRequestUpdate =
  | { kind: "merge"; method: "squash" | "merge" | "rebase" }
  | { kind: "enableAutoMerge"; method: "squash" | "merge" | "rebase" }
  | { kind: "disableAutoMerge" }
  | { kind: "markReady" }
  | { kind: "markDraft" }
  | { kind: "close" }
  | { kind: "reopen" };

export interface PreviewService {
  url?: string | null;
  id: string;
  projectId: string;
  projectName: string;
  projectCwd: string;
  deviceId: string;
  deviceName: string;
  hostname: string;
  name: string;
  port: number;
  pid: number;
  cwd: string;
  startedAt: number;
  zuseOwned: boolean;
}

export interface PreviewSnapshot {
  services: PreviewService[];
  proxyPort: number;
  error?: string | null;
  projectName?: string | null;
  remote?: boolean;
}

export interface BackgroundTask {
  id: string;
  kind: "shell" | "agent" | "other";
  description: string;
  command?: string | null;
  startedAt: string;
  endedAt?: string | null;
  outcome?: string | null;
  stoppable?: boolean;
}

/** Durable output served independently of the source computer's lifecycle. */
export interface Publication {
  id: string;
  name: string;
  url: string;
  visibility: "private" | "public";
  state: string;
  revision: number;
  versionId?: string | null;
  recipients?: string[];
  versions?: { id: string }[];
  /** The reader is the owner or a team admin, who alone may switch it between private and public. */
  canChangeVisibility?: boolean;
  /** Who last switched it between private and public: a person through these controls, or the agent on the computer that published it. */
  visibilityChangedBy?: { kind: "person" | "computer"; id: string; name?: string; at: number };
}

export interface PublicationVersion {
  versionId: string;
  state: string;
  sizeBytes: number;
}

export interface CloudPreviewService {
  id: string;
  name: string;
  url: string;
  state: "ready" | "sleeping" | "starting" | "stopped" | "revoked" | "unavailable";
  port: number;
  startCommand?: string | null;
  relativeCwd?: string | null;
}

export interface CloudPreviewList {
  workspaceId: string;
  state: string;
  revision: number;
  recipients: string[];
  services: CloudPreviewService[];
}
