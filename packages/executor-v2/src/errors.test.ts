import { describe, expect, test } from "bun:test";
import { pluginErrorCode } from "./errors.ts";

describe("safe plugin failures", () => {
	test.each([
		["InputInvalid", "invalid_input"],
		["OAuthReconnectRequired", "needs_auth"],
		["ToolNotFound", "tool_not_found"],
		["ToolBlocked", "tool_blocked"],
		["ToolApprovalRequired", "approval_required"],
		["ToolPolicyFailed", "tool_policy_failed"],
		["ToolCallFailed", "tool_execution_failed"],
		["AppEvaluationFailed", "app_evaluation_failed"],
		["RuntimeProtocolFailed", "protocol_failed"],
	])("classifies %s without forwarding its payload", (tag, code) => {
		expect(
			pluginErrorCode({ _tag: tag, message: "private", problems: ["private"] }),
		).toBe(code);
	});

	test("does not trust arbitrary codes, tags, or messages", () => {
		for (const value of [
			null,
			"private",
			new Error("private"),
			{ code: "private", _tag: "private" },
		]) {
			expect(pluginErrorCode(value)).toBe("operation_failed");
		}
		for (const code of [
			"client_registration_unsupported",
			"auth_unsupported",
			"unreachable",
		]) {
			expect(pluginErrorCode({ code })).toBe(code);
		}
	});
});
