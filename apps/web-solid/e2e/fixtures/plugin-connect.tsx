// Component acceptance fixture: use the real card, plugin state and secure credential form.
import { render } from "@solidjs/web";
import { createSignal, Show } from "solid-js";
import { setState } from "@/core/store";
import { rpc } from "@/core/connection";
import type { Transport } from "@/core/transport";
import { plugins } from "@/features/plugins-cloud/plugins/state";
import { UiBlockNotice } from "@/features/transcript/parts";
import { Detail } from "@/features/plugins-cloud/plugins/Detail";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/features/transcript/transcript.css";
import "@/features/plugins-cloud/plugins-cloud.css";
const plugin = { id: "custom-00000000000000000000000000000123", name: "Reports", description: "Hosted by Zuse · https://api.example.com · read_report (read), create_report (write)", domain: "example.com", custom: true, url: "https://api.example.com/me", apiKeyHeader: "Authorization" };
const transport: Transport = {
  open: async () => {},
  close() {},
  onClose: null,
  send(text: string) {
    const req = JSON.parse(text);
    queueMicrotask(() => transport.onMessage?.(JSON.stringify({ id: req.id, ok: { kind: "snapshot", tenantId: "personal:fixture-user", tenants: [{ id: "personal:fixture-user", kind: "personal", name: "Personal" }], endpoint: "https://api.example.com/mcp", catalog: [plugin], connections: [], canManage: true } })));
  },
  onMessage: null,
};
rpc.attach(transport);
setState(draft => { draft.account = { user: { id: "fixture-user", email: "fixture@example.com" } }; });
const [secondCard, setSecondCard] = createSignal(false);
export const showSecondCard = () => setSecondCard(true);
render(() => <main style={{ width: "620px", margin: "50px auto", padding: "20px" }}><Show when={plugins.selected} fallback={<UiBlockNotice part={{ kind: "uiBlock", id: "fixture-card", spec: 'root = Connect("custom-00000000000000000000000000000123", "Connect Reports to use your generated tools in desktop, cloud and automations.")' }} />}><Detail plugin={plugin} /></Show><Show when={secondCard()}><UiBlockNotice part={{ kind: "uiBlock", id: "second-card", spec: 'root = Connect("custom-00000000000000000000000000000123", "Another integration card arrived while you were entering a key.")' }} /></Show></main>, document.getElementById("root")!);
