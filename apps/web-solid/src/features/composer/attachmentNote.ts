const IMAGE = /\.(png|jpe?g|gif|webp|svg|bmp|tiff?)$/i;
export const attachmentOnlyText = (paths: string[]) => (paths.every((p) => IMAGE.test(p)) ? "See the attached image(s)." : "See the attached file(s).");
/** The text as the agent reads it, with the paths of its files. */
export function withAttachments(text: string, paths: string[]) {
  if (!paths.length) return text;
  const body = text.trim() ? text : attachmentOnlyText(paths);
  return `${body}\n\nAttached images (local files — open them to view):\n${paths.map((p) => `- ${p}`).join("\n")}`;
}
