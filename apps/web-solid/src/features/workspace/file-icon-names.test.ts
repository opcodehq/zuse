// @ts-expect-error The project has no types for bun:test; `bun test` provides the module.
import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { parseTreeIcons, resolveIcon } from "./file-icon-names";

const read = (path: string): string => readFileSync(new URL(`../../../../../crates/${path}`, import.meta.url), "utf8");
const sets = { tree: parseTreeIcons(read("icons/src/files.rs")), theme: JSON.parse(read("ui/src/file-icons.json").replace(/,(\s*[}\]])/g, "$1")) };
const icon = (path: string) => { const { set, name } = resolveIcon(path, sets); return `${set}/${name}`; };

test("files get desktop's icons", () => {
  expect(icon("src/config.ts")).toBe("tree/typescript");
  expect(icon("src/config.ts:12-50")).toBe("tree/typescript");
  expect(icon("README.md")).toBe("tree/markdown");
  expect(icon("vite.config.ts")).toBe("tree/vite");
  expect(icon(".gitignore")).toBe("tree/git");
  expect(icon("no-such-kind.qqq")).toBe("tree/default");
});

test("what the tree set only knows as a page comes from the full theme", () => {
  expect(icon("Main.java")).toStartWith("theme/");
  expect(icon("Cargo.toml")).toStartWith("theme/");
});
