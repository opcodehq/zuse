import { boundReply, ownerKey, type Owner } from "@/features/plugins-cloud/account";
import type { Publication } from "./types";

/** Only HTTPS links without credentials are opened outside the workspace surface. */
export function safeLink(value: string): string {
  const url = new URL(value);
  if (url.protocol !== "https:" || url.username || url.password) throw new Error("Links require HTTPS without embedded credentials.");
  return url.href;
}

export function outputPath(value: string): string {
  const path = value.trim();
  if (!path || path === "." || path.startsWith("/") || path.includes("\\") || path.split("/").some(part => part === ".." || part === "")) {
    throw new Error("Choose a file or output folder inside the checkout, such as dist or report.pdf.");
  }
  return path;
}

/** A reply is null once the selected account changed, and rejected unless it names the account that asked. */
export function accountReply<T>(reply: unknown, who: Owner, current: Owner | null): T | null {
  if (ownerKey(current) !== ownerKey(who)) return null;
  if (!boundReply(reply, who) || !Object.hasOwn(reply, "data")) throw new Error("The response did not match your account. Refresh to retry.");
  return reply.data as T;
}

export function recipientIds(text: string): string[] {
  const ids = [...new Set(text.split(",").map(value => value.trim()).filter(Boolean))];
  if (ids.length > 64 || ids.some(value => !/^[A-Za-z0-9_-]{1,128}$/.test(value))) throw new Error("Enter up to 64 account IDs, separated by commas.");
  return ids;
}

/** A sleeping workspace takes precedence over a last-known running service snapshot. */
export function previewSleeping(workspaceState: string | undefined, serviceState: string) {
  return serviceState === "sleeping" || ["paused", "sleeping", "stopped"].includes(workspaceState ?? "");
}

/** "Made public by Captain": who last switched a publication's visibility. */
export function visibilityChangedBy(row: Publication): string | null {
  const actor = row.visibilityChangedBy;
  if (!actor) return null;
  const made = row.visibility === "public" ? "Made public" : "Made private";
  if (actor.kind === "computer") return `${made} by ${actor.name?.trim() || "the agent on its computer"}`;
  return `${made} by an account admin`;
}
