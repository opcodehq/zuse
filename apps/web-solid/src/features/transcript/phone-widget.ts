/** A widget an agent made for a phone's Home Screen: `zuse_protocol::phone_widgets`. */
export type Tone = "good" | "warn" | "bad";
export type ListItem = { text: string; detail?: string; done?: boolean; link?: string; tone?: Tone };
export type WidgetItem =
  | { type: "text"; text: string; style?: "title" | "caption"; tone?: Tone }
  | { type: "number"; value: string; label: string; tone?: Tone }
  | { type: "gauge"; label: string; value: number; text: string; tone?: Tone }
  | { type: "list"; items: ListItem[] }
  | { type: "button"; label: string; link?: string }
  | { type: "row"; items: WidgetItem[] };
export interface PhoneWidget { title: string; items: WidgetItem[] }

type Fields = Record<string, unknown>;
const fields = (value: unknown): Fields | null => typeof value === "object" && value !== null && !Array.isArray(value) ? value as Fields : null;
const text = (value: unknown) => typeof value === "string" && value.trim() ? value : undefined;
const list = (value: unknown) => Array.isArray(value) ? value : [];
const tone = (value: unknown): Tone | undefined => value === "good" || value === "warn" || value === "bad" ? value : undefined;

/** Links open in a browser tab: only whole https addresses. */
function link(value: unknown): string | undefined {
  try { return typeof value === "string" && new URL(value).protocol === "https:" ? value : undefined; } catch { return undefined; }
}

/** The items this client can draw; those of a newer Zuse are left out. */
function readItem(value: unknown): WidgetItem[] {
  const item = fields(value);
  const label = text(item?.label);
  switch (item?.type) {
    case "text": {
      const said = text(item.text);
      return said ? [{ type: "text", text: said, style: item.style === "title" || item.style === "caption" ? item.style : undefined, tone: tone(item.tone) }] : [];
    }
    case "number": {
      const number = text(item.value);
      return number && label ? [{ type: "number", value: number, label, tone: tone(item.tone) }] : [];
    }
    case "gauge": {
      if (!label || typeof item.value !== "number") return [];
      const share = Math.min(1, Math.max(0, item.value));
      return [{ type: "gauge", label, value: share, text: text(item.text) ?? `${Math.round(share * 100)}%`, tone: tone(item.tone) }];
    }
    case "list":
      return [{ type: "list", items: list(item.items).flatMap(value => {
        const entry = fields(value);
        const said = text(entry?.text);
        return entry && said ? [{ text: said, detail: text(entry.detail), done: typeof entry.done === "boolean" ? entry.done : undefined, link: link(entry.link), tone: tone(entry.tone) }] : [];
      }) }];
    case "button": return label ? [{ type: "button", label, link: link(item.link) }] : [];
    case "row": return [{ type: "row", items: list(item.items).flatMap(readItem) }];
    default: return [];
  }
}

/** The widget of a `PhoneWidget("…")` block, or null for any other block. */
export function parsePhoneWidget(spec: string): PhoneWidget | null {
  const match = /^\s*root\s*=\s*PhoneWidget\(\s*("(?:[^"\\]|\\.)*")\s*\)\s*$/.exec(spec);
  if (!match) return null;
  try {
    const widget = fields(JSON.parse(JSON.parse(match[1]!) as string));
    const title = text(widget?.title);
    return widget && title ? { title, items: list(widget.items).flatMap(readItem) } : null;
  } catch { return null; }
}
