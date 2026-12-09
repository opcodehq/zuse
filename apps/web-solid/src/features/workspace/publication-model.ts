import type { Owner } from "@/features/plugins-cloud/account";
import { bound, boundReply, ownerKey } from "@/features/plugins-cloud/account";
import type { Publication } from "./types";

/** Only HTTPS links without credentials are opened outside the workspace surface. */
export function publicationUrl(value: string): string {
  const url = new URL(value);
  if (url.protocol !== "https:" || url.username || url.password) throw new Error("Published links require HTTPS without embedded credentials.");
  return url.href;
}

export function outputPath(value: string): string {
  const path = value.trim();
  if (!path || path === "." || path.startsWith("/") || path.includes("\\") || path.split("/").some(part => part === ".." || part === "")) {
    throw new Error("Choose a file or output folder inside the checkout, such as dist or report.pdf.");
  }
  return path;
}

/** Account replies must match both the request and the account still selected when they arrive. */
export async function publicationRequest<T>(
  call: (method: string, params: unknown) => Promise<unknown>,
  currentOwner: () => Owner | null,
  who: Owner,
  method: string,
  params: Record<string, unknown>,
): Promise<T | null> {
  const reply = await call(method, bound(who, params));
  if (ownerKey(currentOwner()) !== ownerKey(who)) return null;
  if (!boundReply(reply, who)) throw new Error("The publication response did not match your account. Refresh to retry.");
  if (!Object.hasOwn(reply, "data")) throw new Error("The publication response was incomplete. Refresh to retry.");
  return (reply as { data: T }).data;
}

export function activePublications(rows: Publication[]) {
  return rows.filter(row => row.state !== "unpublished");
}

/** A sleeping workspace takes precedence over a last-known running service snapshot. */
export function previewSleeping(workspaceState: string | undefined, serviceState: string) {
  return serviceState === "sleeping" || ["paused", "sleeping", "stopped"].includes(workspaceState ?? "");
}

/** Preview configuration and stop commands compare against the entire registry revision. */
export function previewServiceMutation(
  metadata: { revision: number },
  service: { id: string },
  values: Record<string, unknown> = {},
) {
  return { ...values, serviceId: service.id, expectedRevision: metadata.revision };
}

/** Saving a recipient list always applies the private access policy. */
export function privatePublicationAccess(publication: { id: string; revision: number }, text: string) {
  const recipients = [...new Set(text.split(",").map(value => value.trim()).filter(Boolean))];
  if (recipients.length > 64 || recipients.some(value => !/^[A-Za-z0-9_-]{1,128}$/.test(value))) {
    throw new Error("Enter up to 64 account IDs, separated by commas.");
  }
  return { publicationId: publication.id, expectedRevision: publication.revision, visibility: "private", recipients };
}

/** Observe startup for a bounded period, stopping when the account or workspace changes. */
export async function pollPreviewWake(
  read: () => Promise<import("./types").CloudPreviewList | null>,
  serviceId: string,
  active: () => boolean,
  pause: (milliseconds: number) => Promise<void>,
  attempts = 10,
): Promise<"ready" | "timeout" | "cancelled"> {
  for (let attempt = 0; attempt < attempts; attempt++) {
    if (!active()) return "cancelled";
    const metadata = await read();
    if (!active() || !metadata) return "cancelled";
    const service = metadata.services.find(row => row.id === serviceId);
    if (service?.state === "ready" && !previewSleeping(metadata.state, service.state)) return "ready";
    if (attempt + 1 < attempts) await pause(2000);
  }
  return "timeout";
}
