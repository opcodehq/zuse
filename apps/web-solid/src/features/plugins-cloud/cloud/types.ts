// Cloud wire shapes from crates/protocol (cloud_billing, cloud_projects, cloud) and crates/model/src/cloud.rs.
import type { SessionMessageEntry } from "@/core/protocol";

export type BillingStatus = "active" | "grace" | "billing-hold" | "ended" | "manual";
export interface BillingSummary {
  currency: string;
  status: BillingStatus;
  periodStart: number;
  periodEnd: number;
  basePriceMicros: number;
  includedProviderCostMicros: number;
  providerCostMicros: number;
  storageCostMicros: number;
  includedUsedMicros: number;
  includedRemainingMicros: number;
  overageProviderCostMicros: number;
  overageChargeMicros: number;
  overageCapMicros: number;
  markupBasisPoints: number;
  currentInvoiceEstimateMicros: number;
  usageProvisional: boolean;
  /** Plan allowance and usage in machine minutes; absent for periods billed before machine-minute plans. */
  plan?: PlanUsage | null;
}
export type HoldReason = "trial-allowance-used" | "trial-unavailable" | "cap-reached";
export type PlanId = "cloud" | "cloud-trial" | "cloud-max" | "cloud-max-2x" | "cloud-max-4x" | "legacy";
/** A machine minute is one minute of a 1 vCPU / 4 GB machine; the default 4 vCPU / 16 GB machine uses 4 per awake minute. */
export interface PlanUsage {
  planId: PlanId;
  planName: string;
  priceMicros: number;
  trial: boolean;
  trialEndsAt?: number | null;
  /** The plan renews (or the trial converts) at the end of the period. */
  renewsAt: number;
  includedMachineMinutes: number;
  usedMachineMinutes: number;
  remainingMachineMinutes: number;
  extraMachineMinutes: number;
  extraChargeMicros: number;
  overageCapMicros: number;
  payAsYouGo: boolean;
  usageHold: boolean;
  holdReason?: HoldReason | null;
  /** Machine minutes the default machine uses per awake minute (4). */
  defaultMachineRate: number;
  maxVcpus: number;
  maxMemoryMib: number;
}
export interface PlanOffer {
  offerId: string;
  planId: PlanId;
  name: string;
  priceMicros: number;
  includedMachineMinutes: number;
  maxVcpus: number;
  maxMemoryMib: number;
  payAsYouGo: boolean;
  available: boolean;
}
export interface PlanCatalog {
  plans: PlanOffer[];
  trialAvailable: boolean;
  trialDays: number;
  trialPriceMicros: number;
  trialMachineMinutes: number;
  enterpriseContactUrl: string;
  /** The unlimited open models add-on; absent from servers that don't sell it. */
  unlimited?: AddonOffer | null;
}
export type AddonStatus = "active" | "canceling" | "suspended";
export interface AddonOffer {
  offerId: string;
  priceMicros: number;
  /** Checkout can sell it right now. */
  available: boolean;
  /** The account's add-on while it has one; `until` is when it renews, ends or was paid through. */
  subscription?: { status: AddonStatus; until: number } | null;
}
export interface SizeOption {
  id: string;
  label: string;
  vcpus: number;
  memoryMib: number;
  /** Machine minutes per awake minute. */
  machineRate: number;
  available: boolean;
  requiresPlan?: PlanId | null;
}
/** Internal provider ids are sent back when creating and never shown. */
export interface CloudCapabilities {
  providers?: { id: string; configured?: boolean; managedBaseReady?: boolean; preservesDisk?: boolean; sizes?: unknown[] }[];
  defaultProvider?: string | null;
  computerSizes?: SizeOption[];
}
export interface BillingUsageItem {
  entryId: string;
  resourceKind: string;
  usageKind?: string | null;
  resourceId: string;
  provider: string;
  startedAt: number;
  endedAt: number;
  vcpuCount: number;
  memoryMib: number;
  providerCostMicros: number;
  status: string;
  /** Time the computer was awake in this entry. */
  awakeMs?: number | null;
  /** Machine minutes the computer used per awake minute (4 for 4 vCPU / 16 GB). */
  machineRate?: number | null;
  /** Machine minutes this entry used from the allowance. */
  machineMinutes?: number | null;
}
export interface PrepaidBalance {
  available: boolean;
  creditCents: number;
  debitCents: number;
  currency: string;
}
/** Hosted phones for agents (crates/protocol/src/cloud_phones.rs `PhoneSettings`). */
export interface PhoneSettings {
  enabled: boolean;
  canManage: boolean;
  available: boolean;
  /** Why phones cannot start, as an error code, when `available` is false. */
  reason: string | null;
  billing: "credits" | "own-key";
  /** Last characters of the connected Revyl key, never the key. */
  ownKeyHint: string | null;
  rateMicrosPerMinute: number;
  maxPhones: number;
  running: number;
}

export interface ProjectBuildStatus {
  buildId: string;
  providerId: string;
  state: string;
  errorCode?: string | null;
  createdAt: number;
  updatedAt: number;
}
export interface CloudProject {
  projectId: string;
  repositoryIdentity: string;
  repositoryUrl: string;
  displayName: string;
  defaultBranch: string;
  visibility: "public" | "private";
  state: string;
  createdAt: number;
  updatedAt: number;
}
export interface GithubRepository {
  nameWithOwner: string;
  description?: string | null;
  sshUrl: string;
  httpsUrl: string;
  isPrivate: boolean;
  defaultBranch: string;
  updatedAt: string;
  ownerAvatarUrl?: string | null;
}
export interface GithubInstallation {
  installationId: number;
  accountLogin: string;
  accountType: string;
  avatarUrl?: string | null;
  repositorySelection: string;
  suspended: boolean;
}
export interface GithubCatalog {
  configured: boolean;
  canManageInstallations?: boolean | null;
  /** The person's own GitHub authorization, which they can revoke here. */
  nativeAuthority?: boolean;
  /** "connected" | "revoking" */
  connectionState?: string | null;
  user?: { login: string; name: string; email: string } | null;
  installations: GithubInstallation[];
  repositories: GithubRepository[];
}

export interface ImageRepository {
  projectId: string;
  repositoryIdentity: string;
  displayName: string;
  defaultBranch: string;
  sourceCommit?: string | null;
}
export interface ImageBuild {
  buildId: string;
  state: string;
  mode: "update" | "rebuild";
  active: boolean;
  progressPhase?: string | null;
  errorCode?: string | null;
  logText?: string | null;
  runtimeVersion: string;
  configurationDigest: string;
  repositories: ImageRepository[];
  createdAt: number;
  updatedAt: number;
}
export interface ImageStorage {
  snapshotId: string;
  state: string;
  monthlyCostMicros: number;
  billingEnabled: boolean;
  lastError?: string | null;
}
export interface AccountImage {
  storage?: ImageStorage | null;
  state: string;
  generation?: string | null;
  providerId?: string | null;
  runtimeVersion?: string | null;
  progressPhase?: string | null;
  errorCode?: string | null;
  repositories: ImageRepository[];
  builds: ImageBuild[];
  builtAt?: number | null;
  updatedAt: number;
}

export type ArchivePhase = "uploading" | "verifying" | "retiring" | "restoring" | "retained" | "retired" | "failed" | string;
export interface ArchiveStatus {
  workspaceId: string;
  archived: boolean;
  machineRetained: boolean;
  backupVerified: boolean;
  computeRetired: boolean;
  retentionDeadline?: number | null;
  phase?: ArchivePhase | null;
  verifiedChunks: number;
  totalChunks: number;
  errorCode?: string | null;
}
export interface Workspace {
  createdAt?: number;
  updatedAt?: number;
  agent?: string;
  workspaceId: string;
  chatId: string;
  initialSessionId: string;
  branch: string;
  state: string;
  desiredState: string;
  statusCode: string;
  revision: number;
  title?: string | null;
  rpcProtocol?: string | null;
  localMirrorCleanup?: { state: string; removed: number; preserved: number; error?: string | null } | null;
  archiveStatus?: ArchiveStatus | null;
  projectId?: string;
  /** Who shares this chat, in an organization workspace. */
  sharing?: unknown;
  /** True for a setup chat, whose agent configures the machine image. */
  machineSetup?: boolean;
}

export interface HeadChat {
  id: string;
  title?: string | null;
  [key: string]: unknown;
}
export interface Head {
  workspaceId: string;
  sessionId: string;
  chat: HeadChat;
  conversations: HeadChat[];
  transcript: { reset?: SessionMessageEntry[] };
  queue: unknown;
  queuePaused: boolean;
}

export interface CloudModel {
  id: string;
  name?: string;
  label?: string;
  [key: string]: unknown;
}
export interface CloudAgent {
  id: string;
  name: string;
  defaultModel: string;
  models: CloudModel[];
}
export interface CloudContextProject {
  projectId: string;
  providerId: string;
  name?: string;
  displayName?: string;
  defaultBranch?: string;
  supportsModelConfiguration?: boolean;
  prepared?: boolean;
  [key: string]: unknown;
}
