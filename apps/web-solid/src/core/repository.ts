import type { Space } from "./protocol";

/** Normalize cloud repository identities and checkout remotes. */
export function repositoryKey(spelling: string | null | undefined): string | null {
  if (!spelling) return null;
  let text = spelling.trim().toLowerCase();
  const scheme = /^(https?|ssh|git):\/\//.test(text);
  text = text.replace(/^(https?|ssh|git):\/\//, "").replace(/^[^/@]+@/, "");
  const colon = text.indexOf(":"), slash = text.indexOf("/");
  const split = !scheme && colon >= 0 && (slash < 0 || colon < slash) ? colon : slash;
  if (split < 0) return null;
  const host = text.slice(0, split).split(":")[0];
  const path = text.slice(split + 1).replace(/\/+$/, "").replace(/\.git$/, "").split("/").filter(Boolean);
  return host?.includes(".") && path.length >= 2 ? `${host}/${path.join("/")}` : null;
}

/** The repository a space is a checkout of: its remote, with the in-repository path for a subfolder. Clones share
 *  the remote, while `repositoryId` changes form with a shallow clone, so the id only stands in without one.
 *  Mirrors crates/protocol view.rs `project_repository`. */
export function projectRepository(space: Pick<Space, "repositoryId" | "remoteRepository">): string | null {
  const id = space.repositoryId || null;
  const remote = repositoryKey(space.remoteRepository);
  if (!remote) return id;
  const base = id?.replace(/^(commit|local):/, "") ?? "";
  const colon = base.indexOf(":");
  return colon < 0 ? remote : `${remote}:${base.slice(colon + 1)}`;
}

/** Spaces of one project share this key: its repository, else the space itself. */
export function projectKey(space: Space): string {
  const repository = projectRepository(space);
  return repository ? `repo:${repository}` : space.id;
}
