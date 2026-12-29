// @ts-expect-error The project has no types for bun:test; `bun test` provides the module.
import { mock } from "bun:test";
import { describe, test } from "node:test";
import assert from "node:assert/strict";
import type { MessagePart, SessionMessageEntry } from "@/core/protocol";

// The transcript model re-exports a harness icon helper, whose module needs the Solid JSX compiler; bun has none.
mock.module("@/ui/harness", () => ({ harnessIcon: () => "" }));
const { attachmentsOf, buildExport, exportStem, fileLink, filePath, formatWhen, groupSteps, outputRefs, parseAnswers, planFiles, stepsLabel, SUMMARY_MAX } = await import("./model");
const { codeBlocksIn, highlightKey, resolveColor, segments, shikiCss } = await import("./code-colors");
const { renderHtml } = await import("./render-html");
const { renderJson } = await import("./render-json");
const { fenced, hardBreaks, renderMarkdown } = await import("./render-md");
const { pdfDocument, CJK_FONT, decodeEntities } = await import("./render-pdf");

const entry = (id: string, role: SessionMessageEntry["role"], parts: MessagePart[], createdAt = Date.UTC(2026, 6, 1, 15, 45)): SessionMessageEntry => ({
  id, role, parts, createdAt, deviceId: "d1", status: "complete",
});

const text = (id: string, value: string): MessagePart => ({ kind: "text", id, text: value });

/** The text a PDF document shows, in reading order. */
const textOf = (node: unknown): string =>
  typeof node === "string"
    ? node
    : Array.isArray(node)
      ? node.map(textOf).join("")
      : node && typeof node === "object"
        ? ["text", "stack", "ul", "ol", "table", "body", "content"].map((key) => textOf((node as Record<string, unknown>)[key])).join("")
        : "";

const entries: SessionMessageEntry[] = [
  entry("m1", "user", [text("p1", "Look at this\n\nAttached images (local files, read them from disk):\n- /up/1a2b3c4d-shot.png\n- /up/5e6f7a8b-notes.pdf")]),
  entry("m2", "assistant", [
    { kind: "reasoning", id: "p2", text: "Thinking about it" },
    { kind: "tool", id: "p3", call: { kind: "exec", command: "ls `dir`" } as never, output: "short", outputRef: "c1/p3" },
    text("p4", "Done.\n\n```ts\nlet a = 1;\n```"),
    { kind: "image", id: "p5", path: "/work/out.png", name: "out.png", mimeType: "image/png" },
    { kind: "error", id: "p6", message: "boom" },
  ]),
];

const chat = buildExport({ id: "c1", title: " My chat ", exportedAt: Date.UTC(2026, 6, 2), utcOffset: () => 0 }, entries, new Map([["c1/p3", "full output\nline 2"]]));

describe("buildExport", () => {
  test("splits the attachment trailer off a user message", () => {
    const blocks = chat.messages[0]!.blocks;
    assert.deepEqual(blocks[0], { kind: "text", markdown: "Look at this" });
    assert.deepEqual(blocks.slice(1).map((b) => b.kind === "attachment" && [b.attachment.name, b.attachment.image]), [["shot.png", true], ["notes.pdf", false]]);
  });

  test("prefers the full tool output over the stored summary", () => {
    const tool = chat.messages[1]!.blocks.find((b) => b.kind === "tool");
    assert.equal(tool?.kind === "tool" && tool.output, "full output\nline 2");
    assert.equal(outputRefs(entries).join(), "c1/p3");
  });

  test("keeps the summary when the full output could not be read", () => {
    const fallback = buildExport({ id: "c1" }, entries);
    const tool = fallback.messages[1]!.blocks.find((b) => b.kind === "tool");
    assert.equal(tool?.kind === "tool" && tool.output, "short");
  });

  test("lists each attachment once and names zip files without clashes", () => {
    const twice = [...attachmentsOf(chat), { path: "/other/shot.png", name: "shot.png", mime: "image/png", image: true }];
    assert.equal(attachmentsOf(chat).length, 3);
    assert.deepEqual([...planFiles(twice).values()], ["shot.png", "notes.pdf", "out.png", "2-shot.png"]);
  });

  test("names the file from the title and the date", () => {
    assert.equal(exportStem(chat), "My-chat-2026-07-02");
    assert.equal(exportStem(buildExport({ id: "x", title: "What? 说明书 ```ts", exportedAt: Date.UTC(2026, 6, 2), utcOffset: () => 0 }, [])), "What-说明书-ts-2026-07-02");
  });
});

describe("renderMarkdown", () => {
  test("names attachments without a path when nothing is bundled", () => {
    const md = renderMarkdown(chat);
    assert.match(md, /^# My chat\n\nExported 2026-07-02 00:00 UTC\n/);
    assert.match(md, /- shot\.png\n- notes\.pdf/);
    assert.ok(!md.includes("/up/"));
  });

  test("links bundled attachments into the attachments folder", () => {
    const md = renderMarkdown(chat, planFiles(attachmentsOf(chat)));
    assert.match(md, /- \[shot\.png\]\(attachments\/shot\.png\)/);
  });

  test("a fence outgrows the backticks inside it", () => {
    assert.equal(fenced("a ```b``` c"), "````text\na ```b``` c\n````");
  });

  test("folds tool output and reasoning in details, with an HTML summary", () => {
    const md = renderMarkdown(chat);
    assert.ok(md.includes("<details>\n<summary><b>Run</b> <code>ls `dir`</code></summary>\n\n```text\nfull output\nline 2\n```\n\n</details>"));
    assert.ok(md.includes("<details>\n<summary>Reasoning</summary>\n\n> Thinking about it\n\n</details>"));
  });

  test("nests the folds of a run of steps inside one outer fold", () => {
    const md = renderMarkdown(chat);
    const outer = md.indexOf("<details>\n<summary><b>2 steps</b> · 1 tool call · 1 reasoning</summary>");
    assert.ok(outer >= 0);
    assert.ok(md.indexOf("<summary>Reasoning</summary>") > outer && md.indexOf("<summary><b>Run</b>") > outer);
    assert.equal(md.match(/<details>/g)?.length, 3);
    assert.equal(md.match(/<\/details>/g)?.length, 3);
    // The reply text that follows the steps is outside every fold.
    assert.ok(md.indexOf("Done.") > md.lastIndexOf("</details>", md.indexOf("Done.")));
  });

  test("a single step gets no outer fold, and a failed step is counted", () => {
    const one = renderMarkdown(buildExport({ id: "x" }, [entry("m", "assistant", [{ kind: "reasoning", id: "r", text: "hm" }, text("t", "ok")])]));
    assert.equal(one.match(/<details>/g)?.length, 1);
    const two = renderMarkdown(buildExport({ id: "x" }, [entry("m", "assistant", [
      { kind: "tool", id: "a", call: { kind: "exec", command: "a" } as never, output: "x", isError: true },
      { kind: "tool", id: "b", call: { kind: "exec", command: "b" } as never, output: "y" },
    ])]));
    assert.ok(two.includes("<b>2 steps</b> · 2 tool calls · 1 failed"));
  });

  test("escapes HTML in a tool summary and leaves a tool without output unfolded", () => {
    const md = renderMarkdown(buildExport({ id: "x" }, [entry("m", "assistant", [{ kind: "tool", id: "t", call: { kind: "exec", command: "a < b && c" } as never }])]));
    assert.ok(md.includes("<b>Run</b> <code>a &lt; b &amp;&amp; c</code>"));
    assert.ok(!md.includes("<details>"));
  });
});

describe("renderJson", () => {
  test("carries names, types and zip links, never device paths", () => {
    const json = renderJson(chat, new Map([["/up/1a2b3c4d-shot.png", "shot.png"]]));
    const parsed = JSON.parse(json);
    const files = parsed.messages[0].blocks.filter((b: { kind: string }) => b.kind === "attachment");
    assert.deepEqual(files, [
      { kind: "attachment", name: "shot.png", mime: "image/png", file: "attachments/shot.png" },
      { kind: "attachment", name: "notes.pdf", mime: "application/octet-stream" },
    ]);
    assert.ok(!json.includes("/up/"));
    assert.equal(parsed.format, "zuse-chat-export");
  });
});

describe("renderHtml", () => {
  const options = { images: new Map([["/up/1a2b3c4d-shot.png", "data:image/png;base64,AAAA"]]), markdown: (s: string) => `<p>${s}</p>` };

  test("embeds images and lists other files by name", () => {
    const html = renderHtml(chat, options);
    assert.match(html, /<figure><img src="data:image\/png;base64,AAAA" alt="shot\.png">/);
    assert.match(html, /<li>notes\.pdf<\/li>/);
    assert.ok(!html.includes("<a href"));
  });

  test("inside the zip an embedded image links to its file", () => {
    const html = renderHtml(chat, { ...options, files: new Map([["/up/1a2b3c4d-shot.png", "shot.png"]]) });
    assert.match(html, /<a href="attachments\/shot\.png"><img /);
  });

  test("escapes the title and tool output", () => {
    const html = renderHtml(buildExport({ id: "x", title: "<b>t</b>" }, [entry("m", "assistant", [{ kind: "tool", id: "t", call: { kind: "exec", command: "echo <x>" } as never, output: "<script>" }])]), options);
    assert.ok(html.includes("&lt;b&gt;t&lt;/b&gt;") && html.includes("&lt;script&gt;") && !html.includes("<script>"));
  });
});

describe("pdfDocument", () => {
  const doc = (images: Map<string, string>, files?: Map<string, string>, detailed = false) =>
    JSON.stringify(pdfDocument(chat, { images, files, detailed }), (_, v) => (typeof v === "function" ? undefined : v));

  test("embeds an image with a link into the zip, and no link outside it", () => {
    const images = new Map([["/up/1a2b3c4d-shot.png", "data:image/png;base64,AAAA"]]);
    assert.match(doc(images, new Map([["/up/1a2b3c4d-shot.png", "shot.png"]])), /"image":"data:image\/png;base64,AAAA".*"link":"attachments\/shot\.png"/);
    assert.ok(!doc(images).includes('"link"'));
  });

  test("lists attachments that are not embedded by name", () => {
    assert.match(doc(new Map()), /Attachment: notes\.pdf/);
  });

  test("the brief form leaves out tool calls, tool output and reasoning", () => {
    const long = buildExport({ id: "x" }, [entry("m", "assistant", [
      { kind: "reasoning", id: "r", text: "private thoughts" },
      { kind: "tool", id: "t", call: { kind: "exec", command: "seq" } as never, output: "secret output" },
      text("a", "The answer."),
    ])]);
    const plain = JSON.stringify(pdfDocument(long, { images: new Map(), files: new Map() }));
    assert.ok(!plain.includes("private thoughts") && !plain.includes("secret output") && !plain.includes('"Run"') && !plain.includes("seq"));
    assert.ok(plain.includes("The answer."));
  });

  test("the detailed form keeps reasoning and far more output", () => {
    const long = buildExport({ id: "x" }, [entry("m", "assistant", [
      { kind: "reasoning", id: "r", text: "private thoughts" },
      { kind: "tool", id: "t", call: { kind: "exec", command: "seq" } as never, output: Array.from({ length: 400 }, (_, i) => `line ${i}`).join("\n") },
    ])]);
    const detailed = textOf(pdfDocument(long, { images: new Map(), files: new Map(), detailed: true }));
    assert.ok(detailed.includes("private thoughts") && detailed.includes("line 299") && !detailed.includes("line 300"));
    assert.ok(detailed.includes("… 100 more lines"));
  });

  test("lays markdown out as text, code and lists", () => {
    const out = doc(new Map(), undefined, true);
    assert.ok(out.includes('"text":"let a = 1;"'));
    assert.ok(out.includes("full output"));
  });
});

const asked = (answer: string | null) => buildExport({ id: "x" }, [entry("m", "assistant", [
  { kind: "tool", id: "q", resolved: true, call: { kind: "unknown", name: "AskUserQuestion" } as never, ...(answer === null ? {} : { output: answer }) },
  { kind: "input", id: "i", requestId: "r", resolved: answer !== null, questions: [
    { id: "1", header: "Scope", question: "Which scope?", options: ["Markdown", "JSON"] },
    { id: "2", header: "Format", question: "Which format?", options: [] },
  ] },
  { kind: "tool", id: "t", call: { kind: "exec", command: "ls" } as never, output: "x" },
])]);
const ANSWER = 'The user answered: "Which scope?"="Markdown and JSON", "Which format?"="PDF\n(brief)". Read the answers carefully — they may request changes.';

describe("questions and answers", () => {
  test("cuts each answer out of the question tool's output", () => {
    assert.deepEqual(parseAnswers(ANSWER, [{ question: "Which scope?" }, { question: "Which format?" }]), ["Markdown and JSON", "PDF\n(brief)"]);
  });

  test("keeps the whole text for the first question when the output has another shape", () => {
    assert.deepEqual(parseAnswers("Free text.", [{ question: "A?" }, { question: "B?" }]), ["Free text.", null]);
  });

  test("shows the question and answer, and hides the tool call that carried the answer", () => {
    const blocks = asked(ANSWER).messages[0]!.blocks;
    assert.deepEqual(blocks.map((b) => b.kind), ["question", "tool"]);
    const question = blocks[0]!;
    assert.ok(question.kind === "question" && question.items[0]!.answer === "Markdown and JSON" && question.items[0]!.options.join() === "Markdown,JSON");
    assert.ok(blocks[1]!.kind === "tool" && blocks[1]!.detail === "ls");
  });

  test("an answer's files follow it, without the paths its agent was given", () => {
    const output = 'The user answered: "Which layout?"="This one\n\nAttached images (local files):\n- /up/1a2b3c4d-shot.png".';
    const chat = buildExport({ id: "x" }, [entry("m", "assistant", [
      { kind: "tool", id: "q", resolved: true, call: { kind: "unknown", name: "AskUserQuestion" } as never, output },
      { kind: "input", id: "i", requestId: "r", resolved: true, questions: [{ id: "1", question: "Which layout?" }, { id: "2", question: "Which logo?" }],
        answers: [{ questionId: "1", labels: ["This one"], attachments: ["/up/1a2b3c4d-shot.png"] }, { questionId: "2", labels: [], attachments: ["/up/logo.svg"] }] },
    ])]);
    const [question, ...files] = chat.messages[0]!.blocks;
    assert.ok(question?.kind === "question");
    assert.deepEqual(question.items.map((item) => item.answer), ["This one", "logo.svg"]);
    assert.deepEqual(files.map((block) => block.kind === "attachment" && block.attachment.path), ["/up/1a2b3c4d-shot.png", "/up/logo.svg"]);
    assert.ok(!renderMarkdown(chat).includes("/up/"));
  });

  test("an open question has no answer, and its tool call stays", () => {
    const blocks = asked(null).messages[0]!.blocks;
    assert.equal(blocks.filter((b) => b.kind === "tool").length, 2);
    const question = blocks.find((b) => b.kind === "question");
    assert.ok(question?.kind === "question" && question.items.every((item) => item.answer === null));
  });

  test("a permission request is not a question", () => {
    const approval = buildExport({ id: "x" }, [entry("m", "assistant", [{ kind: "input", id: "i", requestId: "r", resolved: true, questions: [{ id: "1", header: "Allow", question: "Run it?", options: [], approvalPrompt: {} }] }])]);
    assert.equal(approval.messages.length, 0);
  });

  test("every format shows them", () => {
    const chat = asked(ANSWER);
    const md = renderMarkdown(chat);
    assert.ok(md.includes("> **Question · Scope**\n>\n> Which scope?\n>\n> 1. Markdown\n> 2. JSON\n>\n> ---\n>\n> **Answer:** Markdown and JSON"));
    const html = renderHtml(chat, { images: new Map(), markdown: (source) => `<p>${source}</p>` });
    assert.match(html, /<div class="qa"><div class="q"><span class="tag">Question<\/span><span class="head">Scope<\/span><p>Which scope\?<\/p><ol class="opts"><li>Markdown<\/li><li>JSON<\/li><\/ol><\/div><div class="a"><span class="tag">Answer<\/span><p>Markdown and JSON<\/p><\/div><\/div>/);
    for (const detailed of [false, true]) {
      const pdf = JSON.stringify(pdfDocument(chat, { images: new Map(), detailed }));
      assert.ok(pdf.includes("Which scope?") && pdf.includes("Markdown and JSON"), `a ${detailed ? "detailed" : "brief"} PDF`);
    }
    assert.equal(JSON.parse(renderJson(chat)).messages[0].blocks[0].kind, "question");
  });
});

describe("Chinese text in the PDF", () => {
  const cjk = buildExport({ id: "x", title: "说明书 Manual" }, [entry("m", "assistant", [text("a", "Hello 世界, **粗体** and 日本語。")])]);

  test("each CJK run names the CJK font and the rest keeps the default", () => {
    const json = JSON.stringify(pdfDocument(cjk, { images: new Map() }));
    for (const run of ["说明书", "世界", "粗体", "日本語。"]) assert.ok(json.includes(`{"text":"${run}","font":"${CJK_FONT}"}`), run);
    assert.ok(!json.includes(`"font":"${CJK_FONT}"}]},{"text":"Hello`), "Latin text is not tagged");
    assert.ok(json.includes('"Hello "'));
  });

  test("a document without such text has no CJK font", () => {
    assert.ok(!JSON.stringify(pdfDocument(chat, { images: new Map() })).includes(CJK_FONT));
  });
});

describe("times", () => {
  const moment = Date.UTC(2026, 6, 1, 15, 45);

  test("are written in the exporter's zone, with its offset", () => {
    assert.equal(formatWhen(moment, () => 420), "2026-07-01 22:45 +07:00");
    assert.equal(formatWhen(moment, () => -330), "2026-07-01 10:15 -05:30");
    assert.equal(formatWhen(moment, () => 0), "2026-07-01 15:45 UTC");
  });

  test("move the date across midnight, and name the file by the local date", () => {
    assert.equal(formatWhen(Date.UTC(2026, 6, 1, 20, 0), () => 420), "2026-07-02 03:00 +07:00");
    assert.equal(exportStem(buildExport({ id: "x", title: "T", exportedAt: Date.UTC(2026, 6, 1, 20, 0), utcOffset: () => 420 }, [])), "T-2026-07-02");
  });

  test("an export carries the offset it was given", () => {
    assert.match(renderMarkdown(buildExport({ id: "x", exportedAt: moment, utcOffset: () => 420 }, [entry("m", "user", [text("a", "hi")], moment)])), /Exported 2026-07-01 22:45 \+07:00[\s\S]*## User · 2026-07-01 22:45 \+07:00/);
  });
});

describe("code colours", () => {
  const tokens = { colors: ["var(--shiki-token-keyword)", "var(--shiki-token-number)"], data: new Int32Array([0, 3, 0, 2, 8, 1, 1, 0]) };

  test("cut code into the runs its tokens name", () => {
    assert.deepEqual(segments("let a = 1;", tokens), [
      { text: "let", color: "var(--shiki-token-keyword)", bold: true, italic: false },
      { text: " a = " },
      { text: "1", color: "var(--shiki-token-number)", bold: false, italic: false },
      { text: ";" },
    ]);
    assert.deepEqual(segments("plain", null), [{ text: "plain" }]);
  });

  test("resolve the variables to the app's palette, and refuse anything else", () => {
    assert.equal(resolveColor("var(--shiki-token-keyword)"), "#7924b2");
    assert.equal(resolveColor("var(--shiki-token-keyword)", "dark"), "#c084fc");
    assert.equal(resolveColor("#abc"), "#abc");
    assert.equal(resolveColor("red; background:url(x)"), undefined);
    assert.equal(resolveColor("var(--other)"), undefined);
  });

  test("the page defines every variable, light and dark", () => {
    const css = shikiCss();
    assert.match(css, /^:root\{--shiki-foreground:#1b1b1b;/);
    assert.match(css, /prefers-color-scheme:dark\)\{:root\{--shiki-foreground:#dfdfdf;/);
    assert.ok(css.includes("--shiki-token-keyword:#7924b2") && css.includes("--shiki-token-keyword:#c084fc"));
  });

  test("find the fenced blocks in markdown, nested ones too", () => {
    const found = codeBlocksIn(["```ts extra\nlet a;\n```\n\n- item\n\n  ```sh\n  ls\n  ```", "```ts extra\nlet a;\n```"]);
    assert.deepEqual(found.map((b) => [b.lang, b.code]), [["ts", "let a;"], ["sh", "ls"]]);
    assert.equal(highlightKey("ts", "let a;"), "ts\u0000let a;");
  });

  test("the PDF sets a code block as one table of lines, coloured, in Courier", () => {
    const code = "let a = 1;\n\nreturn a;";
    const chat = buildExport({ id: "x" }, [entry("m", "assistant", [text("t", `\`\`\`ts\n${code}\n\`\`\``)])]);
    const doc = JSON.parse(JSON.stringify(pdfDocument(chat, { images: new Map(), highlights: new Map([[highlightKey("ts", code), tokens]]) })));
    const table = doc.content.find((node: { table?: unknown }) => node.table).table;
    assert.equal(table.body.length, 3, "a row for each line, the empty one too");
    assert.deepEqual(table.body[0][0].text[0], { text: "let", color: "#7924b2", bold: true, italics: false, font: "Courier" });
    assert.equal(table.body[0][0].font, "Courier");
    assert.equal(textOf(table.body[1][0].text).trim(), "");
  });

  test("a long line wraps at a space, not in a word", () => {
    const line = `${"word ".repeat(30)}tail`;
    const chat = buildExport({ id: "x" }, [entry("m", "assistant", [text("t", `\`\`\`\n${line}\n\`\`\``)])]);
    const rows = JSON.parse(JSON.stringify(pdfDocument(chat, { images: new Map() }))).content.find((n: { table?: unknown }) => n.table).table.body;
    const lines = rows.map((row: { text: unknown }[]) => textOf(row[0]!.text));
    assert.ok(lines.length >= 2 && lines.every((l: string) => l.length <= 100), lines.map((l: string) => l.length).join());
    assert.ok(lines.slice(0, -1).every((l: string) => l.endsWith(" ")), "each cut follows a space");
    assert.equal(lines.join(""), line);
  });
});

describe("folds in HTML", () => {
  test("a run of steps is one fold around the folds of its steps", () => {
    const html = renderHtml(chat, { images: new Map(), markdown: (source) => `<p>${source}</p>` });
    const outer = html.indexOf('<details class="steps"><summary><b>2 steps</b> · 1 tool call · 1 reasoning</summary>');
    assert.ok(outer >= 0);
    assert.ok(html.indexOf("<summary>Reasoning</summary>") > outer && html.indexOf("<summary>Run <code>") > outer);
    assert.equal(html.match(/<details/g)?.length, 3);
    assert.ok(html.indexOf("Done.") > html.lastIndexOf("</details>", html.indexOf("Done.")), "the reply is outside every fold");
  });

  test("a single step has no outer fold", () => {
    const one = renderHtml(buildExport({ id: "x" }, [entry("m", "assistant", [{ kind: "reasoning", id: "r", text: "hm" }, text("t", "ok")])]), { images: new Map(), markdown: (source) => source });
    assert.equal(one.match(/<details/g)?.length, 1);
    assert.ok(!one.includes(`class="steps"`));
  });
});

describe("the zip", () => {
  test("holds the same documents as the single exports when nothing is attached", () => {
    const plain = buildExport({ id: "x", title: "T", exportedAt: Date.UTC(2026, 6, 2), utcOffset: () => 0 }, entries.slice(1));
    const images = new Map<string, string>();
    const markdown = (source: string) => `<p>${source}</p>`;
    assert.equal(renderMarkdown(plain, new Map()), renderMarkdown(plain));
    assert.equal(renderJson(plain, new Map()), renderJson(plain));
    assert.equal(renderHtml(plain, { images, files: new Map(), markdown }), renderHtml(plain, { images, markdown }));
    for (const detailed of [false, true]) {
      assert.equal(JSON.stringify(pdfDocument(plain, { images, files: new Map(), detailed })), JSON.stringify(pdfDocument(plain, { images, detailed })));
    }
  });
});

const LONG = `cd /home/me/project && ${"echo step; ".repeat(20)}ls`;
const longRun = buildExport({ id: "x", utcOffset: () => 0 }, [entry("m", "assistant", [
  { kind: "tool", id: "a", call: { kind: "exec", command: LONG } as never, output: "done" },
  { kind: "tool", id: "b", call: { kind: "exec", command: "echo one\necho two" } as never },
  { kind: "tool", id: "c", call: { kind: "exec", command: "ls" } as never, output: "x" },
])]);

describe("a long command", () => {
  test("is one short line in the summary, with the whole command inside the fold", () => {
    const [long, multi, short] = longRun.messages[0]!.blocks;
    assert.ok(long?.kind === "tool" && long.detail.length <= SUMMARY_MAX && long.detail.endsWith("…") && long.input === LONG && long.inputLang === "sh");
    assert.ok(multi?.kind === "tool" && multi.input === "echo one\necho two", "a command of several lines keeps its lines");
    assert.ok(short?.kind === "tool" && short.input === "" && short.detail === "ls", "a short command needs no second copy");
  });

  test("opens above its output in Markdown and HTML", () => {
    const md = renderMarkdown(longRun);
    assert.ok(md.includes(`\`\`\`sh\n${LONG}\n\`\`\`\n\n\`\`\`text\ndone\n\`\`\``));
    assert.ok(md.includes("<summary><b>Run</b> <code>cd /home/me/project &amp;&amp; echo step;"));
    const html = renderHtml(longRun, { images: new Map(), markdown: (source) => source });
    assert.ok(html.includes(`<pre class="in">${LONG.replace(/&/g, "&amp;")}</pre><pre>done</pre>`));
    assert.ok(html.includes('<details class="tool">'));
  });

  test("is in the detailed PDF whole, and in the brief one only as a count", () => {
    const detailed = textOf(pdfDocument(longRun, { images: new Map(), detailed: true }));
    assert.ok(detailed.includes(LONG));
    const brief = textOf(pdfDocument(longRun, { images: new Map() }));
    assert.ok(!brief.includes("echo step") && brief.includes("› 3 steps · 3 tool calls"));
  });
});

describe("runs of steps", () => {
  test("gather adjacent reasoning and tool blocks", () => {
    const blocks = chat.messages[1]!.blocks;
    assert.deepEqual(groupSteps(blocks).map((section) => section.kind), ["steps", "text", "attachment", "note"]);
  });

  test("are labelled as in the HTML fold, and a single step by what it is", () => {
    const steps = groupSteps(chat.messages[1]!.blocks)[0]!;
    assert.ok(steps.kind === "steps" && stepsLabel(steps.steps) === "2 steps · 1 tool call · 1 reasoning");
    assert.equal(stepsLabel([{ kind: "reasoning", markdown: "x" }]), "Reasoning");
    assert.equal(stepsLabel([{ kind: "tool", label: "Run", detail: "ls", input: "", inputLang: "text", output: "", failed: true, call: {} }]), "Run (failed) ls");
  });

  test("show in the brief PDF as one muted line, where the work was", () => {
    const text = textOf(pdfDocument(chat, { images: new Map() }));
    assert.ok(text.includes("› 2 steps · 1 tool call · 1 reasoning"));
    assert.ok(text.indexOf("› 2 steps") < text.indexOf("Done."), "before the reply that follows");
    assert.ok(!textOf(pdfDocument(chat, { images: new Map(), detailed: true })).includes("› 2 steps"));
  });
});

describe("a user's line breaks", () => {
  test("stay line breaks in Markdown, outside code blocks", () => {
    assert.equal(hardBreaks("one\ntwo\n\nthree"), "one  \ntwo\n\nthree");
    assert.equal(hardBreaks("a\nb\nc"), "a  \nb  \nc");
    assert.equal(hardBreaks("```\nx\ny\n```\nz\nw"), "```\nx\ny\n```\nz  \nw");
    assert.equal(hardBreaks("````md\n```\nx\ny\n````\nz"), "````md\n```\nx\ny\n````\nz");
    assert.equal(hardBreaks("done  \nnext\\\nmore"), "done  \nnext\\\nmore");
  });

  test("apply to what the user typed, not to the agent's reply", () => {
    const md = renderMarkdown(buildExport({ id: "x", utcOffset: () => 0 }, [
      entry("u", "user", [text("a", "line one\nline two")]),
      entry("a", "assistant", [text("b", "reply one\nreply two")]),
    ]));
    assert.ok(md.includes("line one  \nline two") && md.includes("reply one\nreply two"));
  });
});

describe("the PDF library", () => {
  test("writes the words of a line as one text run, not one run per word", async () => {
    // The browser bundle is patched (patches/pdfmake@0.3.16.patch): pdfmake wrote every word as its own text object, which
    // made selecting text in a viewer slow and left the spaces out. An update that loses the patch fails here.
    const { createRequire } = await import("node:module");
    const require = createRequire(import.meta.url);
    const pdfMake = require("pdfmake/build/pdfmake.js");
    pdfMake.addFontContainer(require("pdfmake/build/fonts/Roboto.js"));
    const words = "the quick brown fox jumps over the lazy dog ".repeat(12).trim();
    const bytes = new Uint8Array(await pdfMake.createPdf({ content: [{ text: words }] }).getBuffer());
    const { inflateSync } = await import("node:zlib");
    const raw = Buffer.from(bytes).toString("latin1");
    let operations = 0;
    for (const match of raw.matchAll(/stream\r?\n([\s\S]*?)\r?\nendstream/g)) {
      try {
        operations += (inflateSync(Buffer.from(match[1]!, "latin1")).toString("latin1").match(/\b(Tj|TJ)\b/g) ?? []).length;
      } catch {
        // Not a compressed stream.
      }
    }
    assert.ok(operations > 0 && operations <= words.split(/\s+/).length / 4, `${operations} text operations for ${words.split(/\s+/).length} words`);
  });
});

describe("review fixes", () => {
  test("a Claude Code answer loses its closing sentence", () => {
    const raw = `User has answered your questions: "A?"="one", "B?"="two". You can now continue with the user's answers in mind.`;
    assert.deepEqual(parseAnswers(raw, [{ question: "A?" }, { question: "B?" }]), ["one", "two"]);
  });

  test("a call keeps its input when the summary changed it, and a clipped path is kept whole", () => {
    const path = `/home/me/${"deep/".repeat(30)}file.ts`;
    const built = buildExport({ id: "x", utcOffset: () => 0 }, [entry("m", "assistant", [
      { kind: "tool", id: "a", call: { kind: "exec", command: "printf 'a  b'" } as never },
      { kind: "tool", id: "b", call: { kind: "readFile", path } as never },
    ])]);
    const [spaced, read] = built.messages[0]!.blocks;
    assert.ok(spaced?.kind === "tool" && spaced.input === "printf 'a  b'");
    assert.ok(read?.kind === "tool" && read.detail.endsWith("…") && read.input === path);
  });

  test("hard breaks leave a fence inside a quote alone, and a fence closes only with its own character", () => {
    assert.equal(hardBreaks("> ```\n> a\n> b\n> ```\nx\ny"), "> ```\n> a\n> b\n> ```\nx  \ny");
    assert.equal(hardBreaks("```\na\n```~~~\nb\n```\nx\ny"), "```\na\n```~~~\nb\n```\nx  \ny");
  });

  test("a link to a file name with parentheses keeps the whole name", () => {
    const attachment = { path: "/up/a).txt", name: "a).txt", mime: "text/plain", image: false } as never;
    assert.equal(fileLink(new Map([["/up/a).txt", "a).txt"]]), attachment), "attachments/a%29.txt");
  });

  test("the JSON holds the plain path of a file, not a link", () => {
    const attachment = { path: "/up/a b (1).txt", name: "a b (1).txt", mime: "text/plain", image: false } as never;
    assert.equal(filePath(new Map([["/up/a b (1).txt", "a b (1).txt"]]), attachment), "attachments/a b (1).txt");
    assert.equal(filePath(undefined, attachment), null);
  });

  test("the PDF shows character references as the characters", () => {
    assert.equal(decodeEntities("A &amp; B &lt;c&gt; &#39;d&#x27; &unknown;"), "A & B <c> 'd' &unknown;");
  });
});

describe("compact form", () => {
  const turn = buildExport({ id: "x", utcOffset: () => 0 }, [entry("m", "assistant", [
    text("a", "First I look."),
    { kind: "tool", id: "b", call: { kind: "exec", command: "ls" } as never, output: "x" },
    text("c", "Now I read."),
    { kind: "reasoning", id: "d", text: "Hmm" },
    text("e", "The answer."),
    text("f", "More of it."),
  ])]);
  const blocks = turn.messages[0]!.blocks;

  test("one fold holds the steps and the narration, and the last run of text stays outside", () => {
    const sections = groupSteps(blocks, true);
    assert.deepEqual(sections.map((section) => section.kind), ["steps", "text", "text"]);
    const fold = sections[0]!;
    assert.ok(fold.kind === "steps" && fold.steps.length === 2 && fold.body.map((b) => b.kind).join() === "text,tool,text,reasoning");
  });

  test("normal form keeps each run of steps where it was", () => {
    assert.deepEqual(groupSteps(blocks).map((section) => section.kind), ["text", "steps", "text", "steps", "text", "text"]);
  });

  test("the brief PDF hides the narration in one line and the detailed PDF shows it", () => {
    assert.ok(!textOf(pdfDocument(turn, { images: new Map() })).includes("Now I read."));
    assert.ok(textOf(pdfDocument(turn, { images: new Map() })).includes("› 2 steps"));
    assert.ok(textOf(pdfDocument(turn, { images: new Map(), detailed: true })).includes("Now I read."));
  });

  test("Markdown folds the turn once", () => {
    assert.equal((renderMarkdown(turn).match(/<details>/g) ?? []).length, 3);
  });

  test("the PDF asks the browser for the names it knows, and keeps text that names nothing", () => {
    const names: Record<string, string> = { "&copy;": "\u00a9", "&hearts;": "\u2665" };
    const area = { value: "", set innerHTML(reference: string) { this.value = names[reference] ?? reference; } };
    const saved = (globalThis as { document?: unknown }).document;
    (globalThis as { document?: unknown }).document = { createElement: () => area };
    try {
      assert.equal(decodeEntities("&copy; 2026 &hearts; &nope; AT&T a&para=1"), "\u00a9 2026 \u2665 &nope; AT&T a&para=1");
    } finally {
      (globalThis as { document?: unknown }).document = saved;
    }
  });
});
