/** Recognize only the single Connect expression emitted by plugins_connect; never evaluate a spec. */
export function parseConnectCard(spec: string): { plugin: string; reason?: string; reconnect: boolean } | null {
  if (spec.length > 2048) return null;
  const string = '"(?:[^"\\\\]|\\\\.)*"';
  const match = new RegExp(`^\\s*root\\s*=\\s*Connect\\(\\s*(${string})\\s*(?:,\\s*(${string}|null)\\s*(?:,\\s*(true|false)\\s*)?)?\\)\\s*$`).exec(spec);
  if (!match) return null;
  try {
    const plugin: unknown = JSON.parse(match[1]!);
    const reason: unknown = match[2] ? JSON.parse(match[2]) : null;
    if (typeof plugin !== "string" || !plugin.trim() || plugin.length > 120 || (reason !== null && (typeof reason !== "string" || reason.length > 300))) return null;
    return { plugin, ...(typeof reason === "string" ? { reason } : {}), reconnect: match[3] === "true" };
  } catch { return null; }
}
