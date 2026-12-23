import type { WorktreeEnvironment } from "@/features/projects/types";

export const portRange = (ports: readonly number[]) => (ports.length > 1 ? `${ports[0]}–${ports[ports.length - 1]}` : `${ports[0] ?? ""}`);

/** The variables as rows, ports first; the numbered ports share one row. */
export function variableRows(environment: Pick<WorktreeEnvironment, "ports" | "variables">) {
  const numbered = environment.variables.filter((v) => /^ZUSE_PORT_\d+$/.test(v.name));
  const rest = environment.variables.filter((v) => !v.name.startsWith("ZUSE_PORT"));
  const base = environment.variables.filter((v) => v.name === "ZUSE_PORT");
  const extra = numbered.length
    ? [{ name: numbered.length > 1 ? `ZUSE_PORT_1–${numbered.length}` : "ZUSE_PORT_1", value: portRange(environment.ports.slice(1)) }]
    : [];
  return [...base, ...extra, ...rest];
}
