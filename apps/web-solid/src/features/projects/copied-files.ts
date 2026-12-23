import type { WorktreeEnvironment } from "./types";

/** One line on what became of the files a project copies into a new worktree. */
export function copiedFiles(files: WorktreeEnvironment["files"]): string {
  const copied = files.filter((file) => !file.skipped);
  const skipped = files.filter((file) => file.skipped);
  const lines: string[] = [];
  const [first] = copied;
  if (first) lines.push(copied.length === 1 ? `Copied ${first.path}` : `Copied ${copied.length} files`);
  const [missed] = skipped;
  if (missed) lines.push(skipped.length === 1 ? `Skipped ${missed.path}: ${missed.skipped}` : `Skipped ${skipped.length} files`);
  return lines.join(". ");
}
