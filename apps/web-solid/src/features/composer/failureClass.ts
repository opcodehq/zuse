// Why a turn failed, as the fixed classes and copy of crates/protocol/src/failure_class.rs.
export type FailureClass = "model_capacity" | "cli_model_unsupported" | "auth_failed" | "harness_crash" | "runtime_lost" | "network" | "timeout" | "stalled" | "not_started" | "stopped" | "unknown";
export interface Wording { title: string; next: string }

const WORDING: Record<Exclude<FailureClass, "unknown">, Wording> = {
  cli_model_unsupported: { title: "Model needs a newer Codex", next: "Update Codex on this computer or choose another model." },
  model_capacity: { title: "Model at capacity", next: "The model's provider is busy right now. Retry in a minute, or pick another model." },
  auth_failed: { title: "Agent sign-in failed", next: "The agent's account was refused or expired. Reconnect it, then Retry." },
  harness_crash: { title: "Agent stopped unexpectedly", next: "The agent exited before finishing. Retry to send your message again." },
  runtime_lost: { title: "Computer lost this turn", next: "The computer restarted while the agent worked. Retry to send your message again." },
  network: { title: "Agent couldn't reach its provider", next: "The connection to the model failed. Retry in a moment." },
  timeout: { title: "Agent timed out", next: "A request to the model took too long. Retry to send your message again." },
  stalled: { title: "Agent stopped responding", next: "It made no progress for a long time, so the turn was ended and your queue moved on. Retry to send it again." },
  not_started: { title: "Agent didn't start", next: "Nothing ran on the computer. Retry to send your message again." },
  stopped: { title: "Message stopped", next: "It was stopped before the agent read it. Retry to send it again." },
};

/** The class a server record names; null for anything this build doesn't know. */
export const failureClass = (value: unknown): FailureClass | null =>
  typeof value === "string" && (value === "unknown" || Object.hasOwn(WORDING, value)) ? (value as FailureClass) : null;

/** Null for `unknown`, which keeps the generic wording. */
export const failureWording = (value: FailureClass | null): Wording | null => (value && value !== "unknown" ? WORDING[value] : null);

const KEYWORDS: [FailureClass, string[]][] = [
  ["model_capacity", ["capacity", "overloaded", "rate limit", "rate-limit", "ratelimit", "too many requests", "429", "529", "quota", "usage limit", "resource_exhausted", "server is busy", "credits are temporarily unavailable", "managed_inference_http_5"]],
  ["auth_failed", ["unauthorized", "401", "403", "forbidden", "authentication", "not authenticated", "invalid api key", "invalid_api_key", "api key", "please log in", "please login", "log in again", "login required", "token expired", "expired token", "credential", "oauth"]],
  ["timeout", ["timed out", "timeout", "deadline exceeded"]],
  ["network", ["could not resolve", "dns", "connection refused", "connection reset", "network", "unreachable", "econnreset", "econnrefused", "enotfound", "tls", "broken pipe", "error sending request", "could not be reached"]],
  ["stalled", ["stopped responding"]],
  ["harness_crash", ["exited", "exit code", "exit status", "crashed", "signal", "panicked", "stream ended", "closed unexpectedly", "eof", "failed to spawn", "no such file"]],
];

export function classifyFailure(message: string): FailureClass {
  const text = message.toLowerCase();
  if (text === "cli_model_unsupported" || (text.includes("model") && text.includes("not supported") && text.includes("codex")) || text.includes("unsupported_model")) return "cli_model_unsupported";
  return KEYWORDS.find(([, needles]) => needles.some(needle => text.includes(needle)))?.[0] ?? "unknown";
}

export type ErrorKind = "usage" | "reconnecting" | "signIn" | "generic";

/** crates/ui/src/composer/tray.rs classify_provider_error. */
export function classifyError(message: string): ErrorKind {
  const text = message.toLowerCase();
  const any = (needles: string[]) => needles.some(needle => text.includes(needle));
  if (any(["usage limit", "rate limit", "rate_limit", "ratelimit", "quota", "limit reached", "hit your limit", "too many requests", " 429", "429 "])) return "usage";
  if (any(["not logged in", "not signed in", "please run /login", "please log in", "please sign in", "signed out", "log in again", "sign in again", "unauthorized", "unauthenticated", "authentication", "invalid api key", "invalid_api_key", "oauth token", " 401"])) return "signIn";
  if (any(["reconnecting", "retrying"])) return "reconnecting";
  return "generic";
}

/** The error row's text: the CLI's own words for an unsupported model say nothing a person can act on. */
export const providerErrorMessage = (message: string) =>
  classifyFailure(message) === "cli_model_unsupported" ? "This model needs a newer Codex on this computer. Update Codex or choose another model." : message;
