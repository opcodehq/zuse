// Rules and copy of the base computer page (crates/viewport/src/cloud_repositories/machine.rs), without requests.
export interface MachineSkill { name: string; content: string }
export interface MachineFile { path: string; content: string }
export interface MachineRecipe { version: number; setupScript: string; skills: MachineSkill[]; instructions: string; files: MachineFile[]; setupTimeoutSeconds: number }
export interface ImageRepository { repositoryIdentity: string; state: string; commit?: string | null; reason?: string | null }
export interface MachineImage {
  state?: string;
  phase?: string | null;
  reason?: string;
  recipeRevision?: number;
  builtAt?: number | null;
  startedAt?: number | null;
  error?: string | null;
  logExcerpt?: string | null;
  updatedAt?: number;
  repositories?: ImageRepository[];
}
export interface PersonalMachine { revision: number; instructions: string; skills: MachineSkill[]; createdAt: number }
export interface MachineHistory { revision: number; createdAt: number; byYou?: boolean; restoredFrom?: number | null; summary?: string }
export interface MachineVersion {
  revision: number;
  recipe: MachineRecipe;
  createdAt: number;
  /** "none" | "queued" | "building" | "ready" | "failed" */
  imageState: string;
  imageError?: string | null;
  image?: MachineImage | null;
  lastGoodImage?: MachineImage | null;
  canEdit?: boolean;
  history?: MachineHistory[];
  personal?: PersonalMachine | null;
}
/** The shared fields this page edits. */
export type SharedFields = Pick<MachineRecipe, "setupScript" | "instructions" | "setupTimeoutSeconds">;
export type PersonalFields = Pick<PersonalMachine, "instructions" | "skills">;
export const FIELD_NAMES: Record<string, string> = { setupScript: "the setup script", instructions: "the instructions", setupTimeoutSeconds: "the time limit", skills: "your skills" };

const MAX_TEXT = 64 * 1024;
const MIN_TIMEOUT = 60;
const MAX_TIMEOUT = 3600;
const bytes = (text: string) => new TextEncoder().encode(text).length;

export const sharedFields = (recipe: MachineRecipe): SharedFields => ({ setupScript: recipe.setupScript, instructions: recipe.instructions, setupTimeoutSeconds: recipe.setupTimeoutSeconds });
export const personalFields = (personal: PersonalMachine | null | undefined): PersonalFields => ({ instructions: personal?.instructions ?? "", skills: personal?.skills ?? [] });
/** A personal save carries only instructions and skills; everything else stays at its default. */
export const personalRecipe = (fields: PersonalFields): MachineRecipe => ({ version: 1, setupScript: "", skills: fields.skills, instructions: fields.instructions, files: [], setupTimeoutSeconds: 1800 });

export function sharedProblem(fields: SharedFields): string | null {
  if (bytes(fields.setupScript) > MAX_TEXT || bytes(fields.instructions) > MAX_TEXT) return "Keep the setup script and instructions under 64 KiB each.";
  if (!Number.isInteger(fields.setupTimeoutSeconds) || fields.setupTimeoutSeconds < MIN_TIMEOUT || fields.setupTimeoutSeconds > MAX_TIMEOUT) return "Choose a time limit from 1 to 60 minutes.";
  return null;
}
export function personalProblem(fields: PersonalFields): string | null {
  if (bytes(fields.instructions) > MAX_TEXT || fields.skills.some(skill => bytes(skill.content) > MAX_TEXT)) return "Keep your instructions and each skill under 64 KiB.";
  if (fields.skills.length > 64) return "You can keep up to 64 skills.";
  const names = new Set(fields.skills.map(skill => skill.name));
  if (names.size !== fields.skills.length || fields.skills.some(skill => !/^[a-z0-9_][a-z0-9_-]{0,63}$/.test(skill.name))) return "Skill names use lowercase letters, digits, - and _, and must be unique.";
  return null;
}
/** Whole minutes, or NaN for anything that isn't a number the server takes. */
export function minutesToSeconds(value: string): number {
  return /^\d{1,3}$/.test(value.trim()) ? Number(value.trim()) * 60 : Number.NaN;
}
/** The `description:` line of a SKILL.md, else its length. */
export function skillSummary(content: string): string {
  const line = content.split("\n").find(row => row.trim().startsWith("description:"));
  const text = line?.trim().slice("description:".length).trim().replace(/^["']|["']$/g, "");
  if (text) return text;
  const count = content.split("\n").length;
  return `${count} line${count === 1 ? "" : "s"}`;
}

export function savedNotice(recipe: MachineRecipe, imageState: string): string {
  const script = !!recipe.setupScript.trim() && imageState !== "ready";
  const files = !!recipe.instructions.trim() || recipe.skills.length > 0 || recipe.files.length > 0;
  if (script && files) return "Saved. New chats get your instructions, skills and files now; your setup script runs once your machine image is built.";
  if (script) return "Saved. Your setup script runs once your machine image is built.";
  return files ? "Saved. New chats get your instructions, skills and files." : "Saved. Computers use the standard machine.";
}
export function imageStatus(state: string): { label: string; tone: "ok" | "warn" | "error" | "outline"; detail: string | null } {
  switch (state) {
    case "queued": return { label: "Waiting to build", tone: "warn", detail: "Your machine image will be built from these settings. Until then, computers use the standard machine." };
    case "building": return { label: "Building", tone: "warn", detail: null };
    case "ready": return { label: "Ready", tone: "ok", detail: null };
    case "failed": return { label: "Build failed", tone: "error", detail: "Computers keep using your last working image. Fix the setup script and save again." };
    default: return { label: "Standard machine", tone: "outline", detail: null };
  }
}
/** "Jun 3, 14:05 · by you · restored version 2 · Setup script" */
export const historyDetail = (entry: MachineHistory, date: string) =>
  [date, entry.byYou ? "by you" : "by a teammate", entry.restoredFrom ? `restored version ${entry.restoredFrom}` : "", entry.summary ?? ""].filter(Boolean).join(" · ");

export const revisionConflict = (error: string) => /revision_changed|changed elsewhere/.test(error);
/** A machine request's failure in words; server codes are never shown. */
export function machineErrorText(error: string): string {
  if (revisionConflict(error)) return "These settings changed somewhere else while you were editing.";
  if (/machine_.*too_large|machine_invalid|invalid_machine/.test(error)) return "Check the machine settings and try again.";
  if (/cloud_billing|cloud_usage_hold|shared_credit_exhausted/.test(error)) return "Image builds use cloud compute. Check your plan to rebuild.";
  return error;
}
