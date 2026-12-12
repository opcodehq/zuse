import { json, jsonSchema, mutation, query, router } from "apps";
import { callAdapter, inputSchema, validateAdapter } from "./adapter.ts";
import type { EngineOptions } from "./types.ts";

/** Expose the validated declaration through the same SDK router as MCP tools. */
export function adapterRouter(
	definition: unknown,
	signal: AbortSignal,
	headers: Record<string, string>,
	options: Pick<EngineOptions, "allowLoopbackHttp" | "fetch">,
) {
	const adapter = validateAdapter(definition, options.allowLoopbackHttp);
	return router(
		Object.fromEntries(
			adapter.tools.map((tool) => [
				tool.name,
				(tool.readOnly ? query : mutation)(
					{
						description: tool.description,
						input: jsonSchema(inputSchema(tool)),
						output: json(),
						annotations: { readOnlyHint: tool.readOnly },
					},
					async (_context, input) =>
						callAdapter(adapter, tool, input, headers, signal, options.fetch),
				),
			]),
		),
	);
}
