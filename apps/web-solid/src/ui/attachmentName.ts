export function attachmentName(name: string) {
  const compound = /\.(tar\.(?:gz|bz2|xz|zst))$/i.exec(name);
  const dot = compound ? name.length - compound[0].length : name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) return { stem: name, type: "FILE" };
  return { stem: name.slice(0, dot), type: name.slice(dot + 1).toUpperCase() };
}
export const attachmentSize = (bytes: number) => bytes < 1024 ? `${bytes} B` : bytes < 1024 * 1024 ? `${(bytes / 1024).toFixed(0)} KB` : `${(bytes / 1024 / 1024).toFixed(1).replace(/\.0$/, "")} MB`;
