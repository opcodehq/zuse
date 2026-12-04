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
		case "AppEvaluationFailed":
			return "app_evaluation_failed";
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
