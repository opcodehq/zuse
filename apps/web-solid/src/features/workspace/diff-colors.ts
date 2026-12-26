// Syntax colours for a diff. Each hunk side is tokenized as one piece of code, off the main thread, and its
// colours are handed back per line.
import { highlight } from "@/features/transcript/highlight";
import type { DiffLine, FileDiff, Token } from "./diff";

/** Extensions whose name is not already a language id or alias the tokenizer knows. */
const LANGUAGES: Record<string, string> = {
  h: "c", hpp: "cpp", hh: "cpp", cc: "cpp", cxx: "cpp", mts: "ts", cts: "ts", htm: "html", svg: "xml", plist: "xml",
  gradle: "groovy", bash: "sh", conf: "ini", env: "ini", lock: "", txt: "", ex: "elixir", exs: "elixir", tf: "hcl",
};
const NAMES: Record<string, string> = { dockerfile: "docker", makefile: "make", gemfile: "ruby", rakefile: "ruby" };

export function languageOf(path: string): string | undefined {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase();
  if (NAMES[name]) return NAMES[name];
  const dot = name.lastIndexOf(".");
  if (dot < 0) return undefined;
  const ext = name.slice(dot + 1);
  return (LANGUAGES[ext] ?? ext) || undefined;
}

const SAFE_COLOR = /^[#\w\s(),.%-]+$/;

/** Colours for every line of `file`; unknown languages give an empty map and the diff stays plain. */
export async function fileColors(file: FileDiff): Promise<Map<DiffLine, Token[]>> {
  const out = new Map<DiffLine, Token[]>();
  const lang = languageOf(file.path);
  if (!lang) return out;
  const paint = async (lines: DiffLine[]) => {
    const result = await highlight(lines.map((line) => line.text).join("\n"), lang);
    if (!result) return;
    const { data, colors } = result;
    let i = 0;
    let start = 0;
    for (const line of lines) {
      const end = start + line.text.length;
      const tokens: Token[] = [];
      for (; i < data.length && data[i]! < end; i += 4) {
        const from = data[i]!;
        const color = colors[data[i + 2]!];
        tokens.push([from - start, from - start + data[i + 1]!, color && SAFE_COLOR.test(color) ? color : undefined, data[i + 3]!]);
      }
      out.set(line, tokens);
      start = end + 1;
    }
  };
  await Promise.all(
    file.hunks.flatMap((hunk) => [
      paint(hunk.lines.filter((line) => line.kind === "del" || line.kind === "context")),
      // Second, so a context line keeps the colours of the new file.
      paint(hunk.lines.filter((line) => line.kind === "add" || line.kind === "context")),
    ]),
  );
  return out;
}
