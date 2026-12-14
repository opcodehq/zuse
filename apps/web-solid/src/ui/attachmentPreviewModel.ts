export type AttachmentPreviewKind = "pdf" | "text" | "markdown" | "audio" | "video";
const AUDIO: Record<string, string> = { mp3: "audio/mpeg", wav: "audio/wav", m4a: "audio/mp4", aac: "audio/aac", ogg: "audio/ogg", oga: "audio/ogg", opus: "audio/ogg", flac: "audio/flac" };
const VIDEO: Record<string, string> = { mp4: "video/mp4", m4v: "video/mp4", webm: "video/webm", ogv: "video/ogg", mov: "video/quicktime" };
const TEXT = new Set("txt text log csv tsv json jsonl ndjson yaml yml toml xml html htm css scss js jsx ts tsx mjs cjs py rs c h cpp hpp java go rb php sh bash zsh sql ini cfg conf env diff patch srt vtt".split(" "));
export function attachmentPreview(name: string): { kind: AttachmentPreviewKind; mime?: string } | null {
  const ext = name.split(".").pop()?.toLowerCase() ?? "";
  if (ext === "pdf") return { kind: "pdf" };
  if (["md", "markdown", "mdown"].includes(ext)) return { kind: "markdown" };
  if (AUDIO[ext]) return { kind: "audio", mime: AUDIO[ext] };
  if (VIDEO[ext]) return { kind: "video", mime: VIDEO[ext] };
  if (TEXT.has(ext) || /^(readme|license|makefile|dockerfile)$/i.test(name)) return { kind: "text" };
  return null;
}

export function attachmentText(bytes: Uint8Array): string {
  const encoding = bytes[0] === 0xff && bytes[1] === 0xfe ? "utf-16le" : bytes[0] === 0xfe && bytes[1] === 0xff ? "utf-16be" : "utf-8";
  const text = new TextDecoder(encoding, { fatal: true }).decode(bytes);
  if (/[\x00-\x08\x0b\x0c\x0e-\x1f]/.test(text)) throw new Error("This file contains binary data. Download it to open it.");
  return text;
}
