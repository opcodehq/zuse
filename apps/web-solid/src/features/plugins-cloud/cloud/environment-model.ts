// Rules and copy of the Environments page (crates/viewport/src/cloud_repositories/{environment,secrets}), without requests.
export interface EnvironmentService { name: string; command: string; port?: number | null; timeoutSeconds?: number }
export interface EnvironmentRecipe {
  version: number;
  scripts: { initialize?: string | null; refresh?: string | null };
  startup: EnvironmentService[];
  environment: Record<string, string>;
  secretBindings: string[];
  setupTimeoutSeconds: number;
}
export interface EnvironmentVersion {
  projectId: string;
  revision: number;
  source: "project" | "repository";
  recipe: EnvironmentRecipe;
  createdAt: number;
  canEdit?: boolean;
  history?: { revision: number; createdAt: number; source: string; recipe: EnvironmentRecipe }[];
}
export interface SecretRow { secretId: string; name: string; revision: number; revoked?: boolean; scope?: "personal" | "shared" }
export type EnvironmentFields = Pick<EnvironmentRecipe, "startup" | "environment" | "secretBindings"> & { initialize: string; refresh: string };
export const ENVIRONMENT_FIELDS: Record<string, string> = { initialize: "Install", refresh: "Refresh dependencies", startup: "services", environment: "variables", secretBindings: "which secrets setup commands get" };

export const environmentFields = (recipe: EnvironmentRecipe): EnvironmentFields => ({
  initialize: recipe.scripts?.initialize ?? "", refresh: recipe.scripts?.refresh ?? "", startup: recipe.startup ?? [], environment: recipe.environment ?? {}, secretBindings: recipe.secretBindings ?? [],
});
/** Blank commands are left out: the server refuses an empty one. Fields this page doesn't edit are kept. */
export function environmentRecipe(saved: EnvironmentRecipe, fields: EnvironmentFields): EnvironmentRecipe {
  return {
    ...saved,
    scripts: { ...(fields.initialize.trim() ? { initialize: fields.initialize } : {}), ...(fields.refresh.trim() ? { refresh: fields.refresh } : {}) },
    startup: fields.startup, environment: fields.environment, secretBindings: fields.secretBindings,
  };
}

const MAX_COMMAND = 65_536;
const bytes = (text: string) => new TextEncoder().encode(text).length;
const commandOk = (text: string) => bytes(text) <= MAX_COMMAND && !text.includes("\0");
export const validName = (name: string) => /^[A-Za-z_][A-Za-z0-9_]{0,127}$/.test(name);
/** Names the server only takes as secrets. */
export const needsSecret = (name: string) => /TOKEN|SECRET|PASSWORD|PRIVATE|CREDENTIAL|API_KEY/i.test(name);

export function serviceProblem(service: { name: string; port: string; command: string }, existing: readonly EnvironmentService[]): string | null {
  const port = service.port.trim();
  if (port && (!/^\d{1,5}$/.test(port) || Number(port) < 1 || Number(port) > 65_535)) return "Enter a port between 1 and 65535.";
  const name = service.name.trim();
  if (!/^[A-Za-z0-9_-]{1,80}$/.test(name) || !service.command.trim() || !commandOk(service.command) || existing.length >= 16 || existing.some(row => row.name === name)) return "Use a unique service name, a command and at most 16 startup services.";
  return null;
}
export function variableProblem(name: string, value: string): string | null {
  if (!/^[A-Z_][A-Z0-9_]{0,127}$/.test(name)) return "Plain variable names use capital letters, digits and _. Turn Secret on for other names.";
  if (needsSecret(name)) return "Store credentials in a secret binding, not in ordinary environment values.";
  return bytes(value) > 8192 ? "Keep each plain value under 8 KiB." : null;
}
export function environmentProblem(fields: EnvironmentFields): string | null {
  if (!commandOk(fields.initialize) || !commandOk(fields.refresh)) return "Check the setup commands and startup services.";
  if (Object.keys(fields.environment).length > 128) return "A repository can have up to 128 plain variables.";
  return fields.secretBindings.length > 64 ? "Setup commands can use up to 64 secrets." : null;
}
/** Adds a command that worked elsewhere to the end of Install; null when it can't be used. */
export function appendCommand(install: string, command: string): string | null {
  const next = command.trim();
  if (!next || bytes(next) > 32 * 1024) return null;
  return install.trim() ? `${install.trimEnd()}\n${next}` : next;
}

export interface ParsedEnv { rows: [string, string][]; skipped: number[] }
/** `KEY=value` per line; blank lines and `#` comments are ignored, `export` and matching quotes stripped; a later duplicate wins. */
export function parseEnv(text: string): ParsedEnv {
  const rows = new Map<string, string>();
  const skipped: number[] = [];
  text.split(/\r?\n/).forEach((raw, index) => {
    const line = raw.trim().replace(/^export /, "").trimStart();
    if (!line || line.startsWith("#")) return;
    const at = line.indexOf("=");
    const name = line.slice(0, at).trim();
    if (at < 0 || !validName(name)) { skipped.push(index + 1); return; }
    let value = line.slice(at + 1).trim();
    for (const quote of ['"', "'"]) if (value.length >= 2 && value.startsWith(quote) && value.endsWith(quote)) value = value.slice(1, -1);
    rows.delete(name);
    rows.set(name, value);
  });
  return { rows: [...rows], skipped };
}
export const skippedLabel = (skipped: readonly number[]) => `Skipping line${skipped.length === 1 ? "" : "s"} ${skipped.join(", ")} (not NAME=value)`;

const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
/** "Install · Refresh · 2 services · 3 variables" */
export function recipeSummary(recipe: EnvironmentRecipe): string {
  const services = recipe.startup?.length ?? 0;
  const variables = Object.keys(recipe.environment ?? {}).length;
  return [recipe.scripts?.initialize ? "Install" : "", recipe.scripts?.refresh ? "Refresh" : "", services ? count(services, "service") : "", variables ? count(variables, "variable") : ""].filter(Boolean).join(" · ") || "Empty";
}
export const savingNotice = (n: number) => `Saving ${count(n, "secret")}…`;
export const addedNotice = (n: number) => `Added ${count(n, "variable")}. Save changes to use them on new computers.`;
