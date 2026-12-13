export function attachmentName(name: string) {
  const compound = /\.(tar\.(?:gz|bz2|xz|zst))$/i.exec(name);
  const dot = compound ? name.length - compound[0].length : name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) return { stem: name, type: "FILE" };
  return { stem: name.slice(0, dot), type: name.slice(dot + 1).toUpperCase() };
}

export function attachmentSize(bytes: number) {
  if (bytes < 100) return `${bytes} B`;
  const kb = bytes / 1024;
  const useMB = Math.round(kb) >= 100;
  const value = useMB ? kb / 1024 : kb;
  const tenths = Math.round(value * 10);
  return `${tenths < 100 ? (tenths / 10).toFixed(1) : Math.round(value)} ${useMB ? "MB" : "KB"}`;
}
