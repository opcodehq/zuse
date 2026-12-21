// Desktop's harness_brand_icon (crates/ui pickers.rs), shared by every area that shows an agent mark.
import { hasIcon } from "./Icon";

const MARKS: Record<string, string> = {
  zuse: "chat-round-line",
  "claude-code": "claude-mark",
  cliproxyapi: "claude-mark",
  mock: "claude-mark",
  codex: "codex-mark",
  cursor: "cursor-mark",
  devin: "devin-mark",
  gemini: "gemini-mark",
  "acp-gemini": "gemini-mark",
  grok: "grok-mark",
  hermes: "hermes-mark",
  kiro: "kiro-mark",
  muse: "muse-mark",
  opencode: "opencode-mark",
  pi: "pi-mark",
  omp: "omp-mark",
  antigravity: "antigravity-mark",
};

/** Resolve a model id/label to its maker's icon mark (mirrors desktop `ModelMaker::of`). */
export function modelMakerIcon(model: string | null | undefined): string | null {
  if (!model) return null;
  const text = model.toLowerCase();
  if (/(claude|anthropic|opus|sonnet|haiku)/.test(text)) return "claude-mark";
  if (/(grok|x-ai|xai\/)/.test(text)) return "grok-mark";
  if (/(gemini|gemma)/.test(text)) return "gemini-mark";
  if (/deepseek/.test(text)) return "deepseek-mark";
  if (/(kimi|moonshot)/.test(text)) return "kimi-mark";
  if (/(glm|zhipu|z-ai)/.test(text)) return "glm-mark";
  if (/(qwen|qwq)/.test(text)) return "qwen-mark";
  if (/minimax/.test(text)) return "minimax-mark";
  if (/(gpt|codex|openai)/.test(text) || /\bo\d+\b/.test(text)) return "codex-mark";
  return null;
}

/** The bundled mark for a harness id; unknown ids try the `<id>-mark` convention, then `fallback`. */
export function harnessIcon(harness: string | null | undefined, fallback = "terminal") {
  if (!harness) return fallback;
  const known = MARKS[harness];
  if (known) return known;
  const id = harness.replace(/^acp-/, "");
  for (const name of [`${id}-mark`, `${id.split("-")[0]}-mark`]) if (hasIcon(name)) return name;
  return fallback;
}

/** The mark a chat or subagent wears: Zuse chats show their model's maker; other harnesses show their own mark. */
export function agentIcon(harness: string | null | undefined, model?: string | null, fallback = "terminal") {
  if (harness === "zuse" && model) {
    const maker = modelMakerIcon(model);
    if (maker && hasIcon(maker)) return maker;
  }
  return harnessIcon(harness, fallback);
}

/** Brand tint for a harness/model pair. */
export const harnessTint = (harness: string | null | undefined) => (harness === "claude-code" || harness === "mock" ? "#d97757" : undefined);

export function agentTint(harness: string | null | undefined, model?: string | null) {
  if (harness === "zuse" && model) {
    const maker = modelMakerIcon(model);
    if (maker === "claude-mark") return "#d97757";
    if (maker === "gemini-mark") return "#4285f4";
    if (maker === "deepseek-mark") return "#4d6bfe";
    if (maker === "qwen-mark") return "#615ced";
    if (maker === "minimax-mark") return "#e2167e";
    return undefined;
  }
  return harnessTint(harness);
}

export const CONNECTION = "zuseClaudeConnection";
const ACCOUNT = "zuseAgentAccount";

export function chatProvider(config: { harness: string; modelOptions?: Record<string, unknown> | null } | null | undefined) {
  if (!config) return null;
  const connection = config.modelOptions?.[CONNECTION];
  return config.harness === "claude-code" && typeof connection === "string" && connection.startsWith("proxy") ? "cliproxyapi" : config.harness;
}

export const without = <T>(options: Record<string, T>, id: string) => Object.fromEntries(Object.entries(options).filter(([key]) => key !== id));

export function toWire(harness: string, modelOptions: Record<string, unknown>) {
  if (harness === "cliproxyapi") return { harness: "claude-code", modelOptions: { ...without(modelOptions, ACCOUNT), [CONNECTION]: "proxy" } };
  if (harness === "claude-code") return { harness, modelOptions: ACCOUNT in modelOptions ? without(modelOptions, CONNECTION) : { ...modelOptions, [CONNECTION]: modelOptions[CONNECTION] ?? "direct" } };
  return { harness, modelOptions };
}

export const wireHarness = (harness: string) => toWire(harness, {}).harness;
