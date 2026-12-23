// Wire shapes for the projects area, transcribed from crates/protocol (project_creation.rs, entities.rs).

export type ProjectTemplate = "empty" | "nextjs" | "turborepo";

export type ProjectSource = { kind: "clone"; url: string } | { kind: "create"; template: ProjectTemplate; publish: boolean };

export interface StartProjectCreation {
  id: string;
  name: string;
  parent: string;
  source: ProjectSource;
}

export type ProjectCreationStatus = "running" | "ready" | "failed" | "cancelled" | "interrupted";

export interface ProjectCreation {
  id: string;
  deviceId: string;
  destination: string;
  request: StartProjectCreation;
  stage: string;
  status: ProjectCreationStatus;
  percent: number | null;
  filesReady: boolean;
  error: string | null;
  warning: string | null;
  publishError: string | null;
}

export interface GithubProjectStatus {
  installed: boolean;
  authenticated: boolean;
}

export interface GithubProjectRepository {
  nameWithOwner: string;
  description: string | null;
  sshUrl: string;
  httpsUrl: string;
  private: boolean;
}

export interface GithubProjectRepositories {
  repositories: GithubProjectRepository[];
  nextPage: number | null;
}

export interface FolderEntry {
  name: string;
  isDir: boolean;
  isRepo: boolean;
}

export interface FolderListing {
  path: string;
  entries: FolderEntry[];
  truncated?: boolean;
}

export interface HomeFolderMatch {
  path: string;
  relative: string;
  isRepo: boolean;
}

export interface HomeFolderSearchResult {
  matches: HomeFolderMatch[];
  indexing: boolean;
}

export interface DriveEntry {
  name: string;
  path: string;
}

export interface WorktreeSettings {
  useCustomDirectory: boolean;
  customDirectory: string | null;
}

export interface WorktreeSettingsStatus {
  settings: WorktreeSettings;
  defaultDirectory: string;
  effectiveDirectory: string;
  environmentOverride: string | null;
}

export type ProjectActionIcon = "play" | "test" | "lint" | "configure" | "build" | "debug";

export interface ProjectAction {
  id: string;
  name: string;
  command: string;
  icon: ProjectActionIcon;
  runOnWorktreeCreate: boolean;
  runOnWorktreeRemove?: boolean;
}

export interface ProjectActionDraft {
  name: string;
  command: string;
  icon: ProjectActionIcon;
  runOnWorktreeCreate: boolean;
  runOnWorktreeRemove?: boolean;
}

/** What a new worktree of the project gets besides its files. */
export interface ProjectEnvironment {
  portCount: number;
  copyFiles: string[];
}

export interface ProjectEnvironmentSettings {
  environment: ProjectEnvironment;
  /** Saved on this computer, and so used instead of zuse.json. */
  saved: boolean;
  inProjectFile: boolean;
}

export interface ProjectActionsSnapshot {
  spaceId: string;
  actions: ProjectAction[];
  importableActions: ProjectActionDraft[];
  projectFileIssue: string | null;
  /** Absent from hosts that predate worktree environments. */
  environment?: ProjectEnvironmentSettings;
}

export interface TerminalSession {
  id: string;
  cwd: string;
  shell: string;
  title?: string;
}

export interface ProjectActionRun {
  actionId: string;
  actionName: string;
  terminal: TerminalSession;
}

/** What CreateWorktree reports about the project's setup action. */
export interface WorktreeSetup {
  setupAction?: ProjectActionRun | null;
  setupError?: string | null;
}

/** How a worktree's teardown action ended. */
export interface WorktreeTeardown {
  actionName: string;
  error?: string;
  terminalId?: string;
}

export interface WorktreeEnvironment {
  name: string;
  path: string;
  /** Empty once the worktree is removed. */
  ports: number[];
  variables: { name: string; value: string }[];
  files: { path: string; skipped?: string }[];
  teardown?: WorktreeTeardown;
}

export interface FileArchiveStatus {
  chatId: string;
  phase: string | null;
  storageReclaimed?: boolean;
  changedPaths?: string[];
}

export type Loadable<T> =
  | { state: "idle" }
  | { state: "loading" }
  | { state: "ready"; value: T }
  | { state: "error"; message: string };

// Fresh objects each time: a store merges into the object it holds, so shared constants would be mutated.
export const idle = (): Loadable<never> => ({ state: "idle" });
export const loading = (): Loadable<never> => ({ state: "loading" });
export const ready = <T,>(value: T): Loadable<T> => ({ state: "ready", value });
export const failed = (message: string): Loadable<never> => ({ state: "error", message });
export const readyValue = <T,>(value: Loadable<T>): T | undefined => (value.state === "ready" ? value.value : undefined);
