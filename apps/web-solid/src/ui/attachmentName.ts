import prettyBytes from "pretty-bytes";

export function attachmentName(name: string) {
  const compound = /\.(tar\.(?:gz|bz2|xz|zst))$/i.exec(name);
  const dot = compound ? name.length - compound[0].length : name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) return { stem: name, type: "FILE" };
  return { stem: name.slice(0, dot), type: name.slice(dot + 1).toUpperCase() };
}

export function attachmentSize(bytes: number) {
  // Keep Zuse's compact KB/MB labels for binary sizes.
  return prettyBytes(bytes, { binary: true }).replace(/iB$/, "B");
}
