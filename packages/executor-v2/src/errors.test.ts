import assert from "node:assert/strict";
import { test } from "node:test";
import {
	operationErrorCode,
	pluginErrorCode,
	pluginErrorDetails,
} from "./errors.ts";

const serialized = (error: unknown) =>
	JSON.parse(JSON.stringify(pluginErrorDetails(error)));

test("evaluation diagnostics retain SDK categories and correlation ids", () => {
	const error = {
		_tag: "AppEvaluationFailed",
		reason: "App evaluation failed",
		app: "app_fixture",
		deployment: "dpl_fixture",
		mcp: { phase: "call", reason: "invalid_response", status: 502 },
		skills: { reason: "request", status: 503 },
		failure: { source: "app", errorName: "TypeError", code: "E_SCHEMA" },
	};
	assert.equal(pluginErrorCode(error), "app_evaluation_failed");
	const { _tag, ...details } = error;
	assert.deepEqual(serialized(error), details);
});

test("diagnostics drop payloads and free-form text at every level", () => {
	const secret = "https://example.test/?token=DO_NOT_LOG";
	const error = {
		message: secret,
		reason: secret,
		arguments: { token: secret },
		outputs: secret,
		app: secret,
		deployment: secret,
		cause: { message: secret },
		mcp: { phase: secret, reason: secret, status: secret, message: secret },
		skills: { reason: secret, status: Infinity, message: secret },
		failure: {
			source: secret,
			errorName: secret,
			code: secret,
			message: secret,
		},
	};
	assert.deepEqual(serialized(error), { mcp: {}, skills: {}, failure: {} });
	for (const value of [undefined, null, "error", new Error(secret)]) {
		assert.deepEqual(serialized(value), {});
	}
});

test("protocol diagnostics retain codes and fixed messages without provider text", () => {
	assert.deepEqual(
		serialized({
			mcp: {
				phase: "discover",
				reason: "json_rpc",
				rpcCode: -32603,
				message: "Internal error",
			},
		}),
		{
			mcp: {
				phase: "discover",
				reason: "json_rpc",
				rpcCode: -32603,
				message: "Internal error",
			},
		},
	);
	assert.deepEqual(
		serialized({
			mcp: {
				phase: "discover",
				reason: "network",
				message: "Bearer secret",
				rpcCode: Infinity,
			},
		}),
		{ mcp: { phase: "discover", reason: "network" } },
	);
});

test("failures on Zuse's side are busy, provider failures keep their codes", () => {
	const network = {
		_tag: "AppEvaluationFailed",
		mcp: { phase: "discover", reason: "network", message: "Network error" },
	};
	assert.equal(pluginErrorCode(network), "app_evaluation_failed");
	assert.equal(operationErrorCode(network, false), "app_evaluation_failed");
	assert.equal(operationErrorCode(network, true), "busy");
	assert.equal(operationErrorCode(new Error("x"), true), "busy");
	assert.equal(
		pluginErrorCode({ _tag: "AppEvaluationFailed", failure: { source: "storage" } }),
		"busy",
	);
	assert.equal(
		pluginErrorCode({ _tag: "AppEvaluationFailed", failure: { source: "app" } }),
		"app_evaluation_failed",
	);
	// Specific outcomes stay specific even if a request also failed.
	assert.equal(
		operationErrorCode({ _tag: "OAuthReconnectRequired" }, true),
		"needs_auth",
	);
	assert.equal(operationErrorCode({ _tag: "InputInvalid" }, true), "invalid_input");
});
