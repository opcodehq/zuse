// Component acceptance fixture: the widget cards of a chat, from blocks as the engine writes them.
import { render } from "@solidjs/web";
import { UiBlockNotice } from "@/features/transcript/parts";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/features/transcript/transcript.css";

const widgets = [
  { title: "Open pull requests", items: [
    { type: "row", items: [{ type: "number", value: "4", label: "Open" }, { type: "number", value: "1", label: "Checks failed", tone: "bad" }, { type: "number", value: "2", label: "To review", tone: "warn" }] },
    { type: "list", items: [
      { text: "Fix the login page", detail: "Checks failed", tone: "bad", link: "https://example.com/pulls/41" },
      { text: "Add dark mode to the charts on every page", detail: "Approved", tone: "good", link: "https://example.com/pulls/38" },
      { text: "Update the setup guide", detail: "In review", link: "https://example.com/pulls/35" },
    ] },
    { type: "button", label: "Open all", link: "https://example.com/pulls" },
  ] },
  { title: "Release 2.4", items: [
    { type: "text", text: "Ships on Friday", style: "title" },
    { type: "gauge", label: "Tests", value: 0.92, text: "184 of 200", tone: "good" },
    { type: "gauge", label: "Translations", value: 0.6 },
    { type: "list", items: [{ text: "Write the release notes", done: true }, { text: "Ask design for the pictures", done: false }] },
    { type: "text", text: "Checked this morning at 8:00", style: "caption" },
    { type: "button", label: "Ask about it" },
  ] },
];

render(() => <main style={{ display: "flex", gap: "32px", padding: "32px" }}>{widgets.map((widget, index) => <UiBlockNotice part={{ kind: "uiBlock", id: `widget-${index}`, spec: `root = PhoneWidget(${JSON.stringify(JSON.stringify(widget))})` }} />)}</main>, document.getElementById("root")!);
