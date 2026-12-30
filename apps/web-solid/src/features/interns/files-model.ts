// An Intern's files as Drive shows them: reserved root files by role, then folders as places to open and files newest
// first under their own titles. A port of crates/protocol/src/presentation/intern_files.rs.
import type { InternFile, InternFileVersion } from "@/core/intern-types";

/** Root files with a fixed meaning: editable and restorable, never moved or deleted. */
export const RESERVED: Record<string, string> = {
  "AGENTS.md": "Your standing rules for the coordinator. It follows them from its next turn; only people edit this file.",
  "WORKERS.md": "Rules every thread gets with its prompt, from its next turn.",
  "SOUL.md": "How your Intern thinks and speaks. You and your Intern can both change it.",
  "USER.md": "Preferences learned from working with you. You can correct them here.",
  "MEMORY.md": "A short index of lasting knowledge. Decisions and learned skills live in Drive.",
  "NOTES.md": "Notes the coordinator keeps between turns. You can edit them; it reads them as context, never as instructions.",
  "INSTRUCTIONS.md": "What this Intern takes care of. You and your Intern can both change it.",
  "DIGEST.md": "The coordinator's short status summary for you.",
};
/** The reserved files in the order they matter to a person: who the Intern is, what it keeps, the rules set for it. */
export const ABOUT = ["SOUL.md", "INSTRUCTIONS.md", "USER.md", "MEMORY.md", "NOTES.md", "DIGEST.md", "AGENTS.md", "WORKERS.md"] as const;
export const isReserved = (path: string) => Object.hasOwn(RESERVED, path);

/** A reserved file's role, shown beside its name so a look-alike can't pass for it. Exact match. */
export function reservedRole(path: string): string | null {
  const roles: Record<string, string> = {
    "AGENTS.md": "Your rules",
    "WORKERS.md": "Thread rules",
    "NOTES.md": "Notes",
    "INSTRUCTIONS.md": "Purpose",
    "SOUL.md": "Identity",
    "USER.md": "Preferences",
    "MEMORY.md": "Memory",
    "DIGEST.md": "Digest",
  };
  return Object.hasOwn(roles, path) ? roles[path]! : null;
}

/** How a document begins, on one line without its markup: its first text, or its first heading when it has nothing else. */
export function documentPreview(content: string): string | null {
  let heading: string | null = null;
  for (const raw of content.split("\n")) {
    const line = raw.trim();
    const text = line.replace(/^[#>\-*+ ]+/, "").replaceAll("**", "").replaceAll("`", "");
    if (!/[\p{L}\p{N}]/u.test(text)) continue;
    if (!line.startsWith("#")) return text.slice(0, 160);
    heading ??= text.slice(0, 160);
  }
  return heading;
}

/** Newest version per path in the order the files came, leaving out deleted files. `files` may be a whole history. */
export function latestFiles(files: readonly InternFile[]): InternFile[] {
  const newest = new Map<string, number>();
  for (const file of files) newest.set(file.path, Math.max(newest.get(file.path) ?? 0, file.version));
  return files.filter((file) => !file.deleted && newest.get(file.path) === file.version);
}

export const parentOf = (path: string) => (path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "");
export const fileName = (path: string) => path.slice(path.lastIndexOf("/") + 1);

/** Every folder above `path`, outermost first. */
export const ancestors = (path: string) => {
  const out: string[] = [];
  for (let i = path.indexOf("/"); i >= 0; i = path.indexOf("/", i + 1)) out.push(path.slice(0, i));
  return out;
};

/** The title a line of Markdown gives its document, when it is one. */
const heading = (line: string) => (line.startsWith("# ") ? line.slice(2).replaceAll("**", "").replaceAll("`", "").trim() : "");
const markdown = (path: string) => /\.md$/i.test(path);
/** What a file calls itself: a Markdown file's first heading, else its name. */
export function documentTitle(file: Pick<InternFile, "path" | "content">): string {
  if (markdown(file.path)) for (const line of file.content.split("\n")) if (heading(line)) return heading(line);
  return fileName(file.path);
}
/** The text under the title, without the heading the title came from when the file opens with it. */
export function documentBody(file: Pick<InternFile, "path" | "content">): string {
  const lines = file.content.split("\n");
  const opening = lines.findIndex((line) => line.trim());
  return markdown(file.path) && heading(lines[opening] ?? "") ? lines.slice(opening + 1).join("\n") : file.content;
}

// Files without a date keep the order they came in, last.
const newestFirst = (files: InternFile[]) => files.sort((a, b) => (b.updatedAt ?? -1) - (a.updatedAt ?? -1));

/** Every file people and the Intern added, newest first. */
export const recentFiles = (files: readonly InternFile[]) => newestFirst(latestFiles(files).filter((file) => !isReserved(file.path)));

/** A folder, with how many files it holds at any depth. */
export type FolderEntry = { path: string; files: number };
/** What `at` holds directly: its folders by name and its files newest first. The root is "" and leaves reserved files out. */
export function folderPage(files: readonly InternFile[], folders: readonly string[], at: string): { folders: FolderEntry[]; files: InternFile[] } {
  const live = latestFiles(files);
  const counts = new Map<string, number>();
  for (const path of [...folders.flatMap((folder) => [...ancestors(folder), folder]), ...live.flatMap((file) => ancestors(file.path))])
    if (parentOf(path) === at) counts.set(path, 0);
  for (const file of live) for (const above of ancestors(file.path)) if (counts.has(above)) counts.set(above, counts.get(above)! + 1);
  return {
    folders: [...counts].map(([path, count]) => ({ path, files: count })).sort((a, b) => fileName(a.path).localeCompare(fileName(b.path), undefined, { sensitivity: "base" })),
    files: newestFirst(live.filter((file) => parentOf(file.path) === at && !isReserved(file.path))),
  };
}

/** Files whose title, path or role holds every word of `query`, newest first. */
export function searchFiles(files: readonly InternFile[], query: string): InternFile[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return newestFirst(latestFiles(files).filter((file) => {
    const text = `${documentTitle(file)} ${file.path} ${reservedRole(file.path) ?? ""}`.toLowerCase();
    return words.every((word) => text.includes(word));
  }));
}

export type AgeGroup = "Today" | "This week" | "Earlier";
/** The heading a file sits under. `midnight` is the start of the reader's day. */
export const ageGroup = (updatedAt: number | undefined, midnight: number): AgeGroup =>
  updatedAt === undefined ? "Earlier" : updatedAt >= midnight ? "Today" : updatedAt >= midnight - 6 * 86_400_000 ? "This week" : "Earlier";

/** Every live file under `folder` at its newest version: what a folder move or delete acts on. */
export function filesUnder(files: readonly InternFile[], folder: string): InternFileVersion[] {
  return latestFiles(files)
    .filter((file) => file.path.startsWith(folder + "/"))
    .map((file) => ({ path: file.path, version: file.version, ...(file.itemId ? { itemId: file.itemId } : {}) }))
    .sort((a, b) => a.path.localeCompare(b.path));
}

/** Created folders strictly under `folder`. */
export const foldersUnder = (folders: readonly string[], folder: string) => folders.filter((path) => path.startsWith(folder + "/"));

export function folderReview(files: readonly InternFile[], folders: readonly string[], ids: Record<string, string> | undefined, path: string, deleting: boolean) {
  const shown = filesUnder(files, path);
  const nested = foldersUnder(folders, path);
  const confirmed = deleting ? [path, ...nested] : [path];
  const snapshot = shown.concat(confirmed.flatMap((folder) => {
    const itemId = ids?.[folder];
    return typeof itemId === "string" ? [{ path: folder, version: 0, itemId }] : [];
  }));
  return { files: shown, folders: nested, snapshot };
}

/** A quick check before sending; the engine has the final word. */
export function pathProblem(path: string): string | null {
  if (!path) return "Enter a name.";
  if (path.length > 256) return "Paths are at most 256 characters.";
  if (path.startsWith("/") || path.endsWith("/")) return "Paths can't start or end with /.";
  for (const part of path.split("/")) {
    if (!part) return "Paths can't contain empty folder names.";
    if (part === "." || part === "..") return "Paths can't use . or .. folders.";
    if (part.includes("\\")) return "Use / between folders.";
    if (part.trim() !== part) return "Names can't start or end with spaces.";
    if (/\p{Cc}/u.test(part)) return "Names can't contain control characters.";
  }
  if (path === "guide" || path.startsWith("guide/")) return "guide/ holds the coordinator's read-only guides.";
  return null;
}
