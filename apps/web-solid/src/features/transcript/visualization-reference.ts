export interface VisualizationReference { path: string; wide: boolean }

/** Only complete standalone Visualize references can request a host file. */
export function visualizationReference(source: string): VisualizationReference | null {
  const match = /^\uE200visualize\uE202([\s\S]*)\uE201$/.exec(source.trim());
  if (!match) return null;
  try {
    const value: unknown = JSON.parse(match[1]!);
    if (!value || typeof value !== "object" || !("path" in value) || typeof value.path !== "string") return null;
    if (!value.path.startsWith("/") || /[\0\n\r\\]/.test(value.path) || !/\.html?$/i.test(value.path)) return null;
    return { path: value.path, wide: "mode" in value && value.mode === "wide" };
  } catch { return null; }
}
