import { createEffect, createSignal, Show } from "solid-js";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import type { WorkspaceFileText } from "@/features/workspace/types";
import { HtmlPreview } from "./HtmlPreview";
import { HTML_PREVIEW_LIMIT } from "./html-preview";
import type { VisualizationReference as Reference } from "./visualization-reference";

export function VisualizationReference(props: { chatId: string; reference: Reference }) {
  const [source, setSource] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [retry, setRetry] = createSignal(0);
  createEffect(() => [props.chatId, props.reference.path, state.chats[props.chatId]?.deviceId, state.connection.kind, retry(), state.epoch, state.transportGeneration] as const,
    ([chatId, path, device, connection]) => {
      setSource(null); setError(null);
      if (connection !== "connected") return;
      let current = true;
      void rpc.call<WorkspaceFileText>(M.READ_WORKSPACE_FILE, { chatId, targetDeviceId: device ?? null, path }).then(file => {
        if (!current) return;
        if (file.truncated || typeof file.text !== "string" || file.text.length > HTML_PREVIEW_LIMIT) setError("This visualization is too large or isn't a text document.");
        else setSource(file.text);
      }, () => { if (current) setError("Couldn't load this visualization from its computer."); });
      return () => { current = false; };
    });
  return <div class="md-block" data-visualization={props.reference.wide ? "wide" : "normal"}>
    <Show when={source() !== null} fallback={<div role="status">
      <Show when={error()} fallback={state.connection.kind === "connected" ? "Loading visualization…" : "Waiting for the connection to load this visualization…"}>
        {(message) => <><span>{message()}</span>{" "}<button type="button" onClick={() => setRetry(retry() + 1)}>Retry visualization</button></>}
      </Show>
    </div>}>
      <HtmlPreview code={source()!} ready source={<pre class="code-body"><code>{source()}</code></pre>} />
    </Show>
  </div>;
}
