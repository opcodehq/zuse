// How each code host names its pull requests and what it offers. The engine sends this with everything it
// reads; a missing `host` is GitHub. Lists that only hold a link name the host from the link's shape.
export type CodeHostKind = "github" | "gitlab" | "bitbucket" | "gitea" | "azure";
export type MergeMethod = "squash" | "merge" | "rebase";

export interface CodeHostInfo {
  kind: CodeHostKind;
  name: string;
  /** "pull request" or "merge request". */
  noun: string;
  /** "PR" or "MR". */
  abbreviation: string;
  /** What precedes a number: `#`, or `!`. */
  prefix: string;
  mergeMethods: MergeMethod[];
  autoMerge: boolean;
  /** Whether a closed request can be opened again. */
  reopen: boolean;
  /** Whether its activity can reach a linked chat, and Zuse Review can post there. */
  chatLinks: boolean;
}

export const GITHUB: CodeHostInfo = {
  kind: "github",
  name: "GitHub",
  noun: "pull request",
  abbreviation: "PR",
  prefix: "#",
  mergeMethods: ["squash", "merge", "rebase"],
  autoMerge: true,
  reopen: true,
  chatLinks: true,
};

export const capitalized = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** The host a link belongs to, from its path alone (`CodeHostKind::of_url` in the protocol). */
export function hostOfUrl(url: string): CodeHostKind | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  const parts = parsed.pathname.replace(/^\/+|\/+$/g, "").split("/");
  const marker = parts[parts.length - 2];
  if (marker === "pull" && parsed.hostname === "github.com") return "github";
  if (marker === "merge_requests" && parts.length >= 5 && parts[parts.length - 3] === "-") return "gitlab";
  if (marker === "pullrequest" && parts.length >= 4 && parts[parts.length - 4] === "_git") return "azure";
  if (marker === "pull-requests") return "bitbucket";
  if (marker === "pulls") return "gitea";
  return null;
}

/** `#12`, or `!12` where the host writes it that way. */
export function requestNumber(url: string, number: number) {
  const kind = hostOfUrl(url);
  return `${kind === "gitlab" || kind === "azure" ? "!" : "#"}${number}`;
}

export const requestNoun = (url: string) => (hostOfUrl(url) === "gitlab" ? "merge request" : "pull request");

/** Activity on these reaches a linked chat. */
export const linksToChats = (url: string) => (hostOfUrl(url) ?? "github") === "github";

/** `Icon` name for a host's mark. */
export const hostIcon = (kind: CodeHostKind) => `site-${kind}`;
