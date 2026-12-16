// The uploads of new cloud chats, kept for as long as this page lives so a chat's page can show and repeat them.
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { bound, type Owner } from "@/features/plugins-cloud/account";
import { createStore } from "solid-js";
import type { Attachment } from "./drafts";
import { startProgress, uploadDetail, UploadFailure, uploadFailed, uploadFiles, uploadLabel, type Progress, type UploadFile } from "./cloudUpload";

export interface LaunchUpload { state: "uploading" | "failed"; title: string; detail: string }
interface Job { who: Owner; files: UploadFile[]; staged: Attachment[]; text: string; progress?: Progress; failed?: string }
const jobs = new Map<string, Job>();
const [uploads, setUploads] = createStore<Record<string, LaunchUpload | undefined>>({});
export const launchUpload = (workspaceId: string) => uploads[workspaceId];

export function startUpload(workspaceId: string, job: Omit<Job, "progress" | "failed">) {
  jobs.set(workspaceId, job);
  void run(workspaceId);
}
export const retryUpload = (workspaceId: string) => { if (uploads[workspaceId]?.state === "failed") void run(workspaceId); };

async function run(workspaceId: string) {
  const job = jobs.get(workspaceId);
  if (!job) return;
  const progress = startProgress(job.files, job.progress);
  job.progress = progress;
  const show = () => setUploads(draft => { draft[workspaceId] = { state: "uploading", title: uploadLabel(job.files, progress), detail: uploadDetail(progress) }; });
  show();
  const call = async (method: string, params: Record<string, unknown>, timeoutMs: number) =>
    (await rpc.call<{ data?: unknown }>(M.CLOUD_TASK_ASSET, bound(job.who, { workspaceId, method, params }), { timeoutMs }))?.data;
  try {
    await uploadFiles(call, job.files, progress, show);
    jobs.delete(workspaceId);
    setUploads(draft => { delete draft[workspaceId]; });
  } catch (error) {
    if (jobs.get(workspaceId) !== job) return;
    job.failed = error instanceof UploadFailure ? error.uploadId : undefined;
    setUploads(draft => { draft[workspaceId] = { state: "failed", title: uploadFailed(error instanceof UploadFailure ? error.fileName : "the files"), detail: error instanceof Error ? error.message : "" }; });
  }
}

/** Gives up on a failed upload: the message and the files that can still go, for the draft. */
export function takeUpload(workspaceId: string): { text: string; files: Attachment[] } | null {
  const job = jobs.get(workspaceId);
  if (!job) return null;
  jobs.delete(workspaceId);
  if (job.progress) job.progress.stopped = true;
  setUploads(draft => { delete draft[workspaceId]; });
  const failed = job.files.findIndex(file => file.uploadId === job.failed);
  return { text: job.text, files: job.staged.filter((_, index) => index !== failed) };
}
