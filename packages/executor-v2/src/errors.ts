/** Only fixed codes cross the worker boundary; never forward SDK messages or payloads. */
export function pluginErrorCode(error: unknown): string {
	if (typeof error !== "object" || error === null) return "operation_failed";
	const value = error as { _tag?: unknown; code?: unknown };
	switch (value._tag) {
		case "OAuthReconnectRequired":
			return "needs_auth";
		case "InputInvalid":
			return "invalid_input";
		case "ToolNotFound":
			return "tool_not_found";
		case "ToolBlocked":
			return "tool_blocked";
		case "ToolApprovalRequired":
			return "approval_required";
		case "ToolPolicyFailed":
			return "tool_policy_failed";
		case "ToolCallFailed":
			return "tool_execution_failed";
		case "AppEvaluationFailed": {
			// Storage is Zuse's database: busy or briefly down, not the app.
			const failure = (value as { failure?: { source?: unknown } }).failure;
			return failure?.source === "storage" ? "busy" : "app_evaluation_failed";
		}
		case "RuntimeProtocolFailed":
			return "protocol_failed";
	}
	switch (value.code) {
		case "client_registration_unsupported":
		case "auth_unsupported":
		case "unreachable":
		case "approval_required":
			return value.code;
		default:
			return "operation_failed";
	}
}

/** Codes that only say the operation failed somewhere, not who refused it. */
const UNATTRIBUTED = new Set([
	"app_evaluation_failed",
	"operation_failed",
	"unreachable",
	"protocol_failed",
	"tool_execution_failed",
]);

/**
 * The code for a failed operation. When one of its requests failed on Zuse's
 * side (the egress proxy refused or the request timed out or broke before
 * reaching the provider), a generic failure is reported as `busy` so people
 * retry instead of reconnecting a healthy connection. Specific outcomes
 * (sign-in required, invalid input, blocked tools) keep their codes.
 */
export function operationErrorCode(error: unknown, ourSide: boolean): string {
	const code = pluginErrorCode(error);
	return ourSide && UNATTRIBUTED.has(code) ? "busy" : code;
}

/** Allowlisted SDK metadata only. Never serialize an error, message or cause. */
export function pluginErrorDetails(error: unknown) {
	const record = (value: unknown): Record<string, unknown> =>
		typeof value === "object" && value !== null
			? (value as Record<string, unknown>)
			: {};
	const value = record(error);
	const pick = (item: unknown, allowed: readonly string[]) =>
		typeof item === "string" && allowed.includes(item) ? item : undefined;
	const symbol = (item: unknown) =>
		typeof item === "string" && /^[A-Za-z0-9_.:-]{1,128}$/.test(item)
			? item
			: undefined;
	const status = (item: unknown) =>
		typeof item === "number" && Number.isSafeInteger(item) ? item : undefined;
	const mcp = record(value.mcp),
		skills = record(value.skills),
		failure = record(value.failure);
	return {
		// SDK reasons on other error types can contain provider text.
		reason: pick(value.reason, ["App evaluation failed"]),
		...(value.mcp === undefined
			? {}
			: {
					mcp: {
						phase: pick(mcp.phase, [
							"connect",
							"discover",
							"call",
							"schema",
							"transport",
						]),
						reason: pick(mcp.reason, [
							"request",
							"json_rpc",
							"http",
							"network",
							"unauthorized",
							"invalid_response",
							"timeout",
							"invalid_input",
						]),
						status: status(mcp.status),
						rpcCode: status(mcp.rpcCode),
						message: pick(mcp.message, [
							"Parse error",
							"Invalid request",
							"Method not found",
							"Invalid params",
							"Internal error",
							"Protocol error",
							"HTTP error",
							"Network error",
						]),
					},
				}),
		...(value.skills === undefined
			? {}
			: {
					skills: {
						reason: pick(skills.reason, [
							"source",
							"request",
							"rate_limited",
							"document",
							"limit",
							"changed",
							"encoding",
						]),
						status: status(skills.status),
					},
				}),
		...(value.failure === undefined
			? {}
			: {
					failure: {
						source: pick(failure.source, ["app", "storage", "service"]),
						errorName: symbol(failure.errorName),
						code: symbol(failure.code),
					},
				}),
		app:
			typeof value.app === "string" &&
			/^app_[a-zA-Z0-9_-]{1,128}$/.test(value.app)
				? value.app
				: undefined,
		deployment:
			typeof value.deployment === "string" &&
			/^dpl_[a-zA-Z0-9_-]{1,128}$/.test(value.deployment)
				? value.deployment
				: undefined,
	};
}
