// Vite and release builds use the same control-icon mapping and palette as desktop.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../..", import.meta.url));

export function controlIcons() {
  const solid = !!process.env.HUGEICONS_LICENSE_KEY?.trim();
  const directory = solid ? resolve(repo, process.env.CARGO_TARGET_DIR ?? "target", "web-icons/solid") : resolve(repo, "crates/icons/assets/free");
  if (solid) execFileSync(process.execPath, [resolve(repo, "scripts/prepare-icons.mjs"), "--reuse", "--output", directory], { stdio: "inherit" });
  const names = readFileSync(resolve(repo, "crates/icons/mapping.tsv"), "utf8").trim().split("\n").map(row => row.split("\t")[0]);
  // Zuse's own glyphs take precedence over the mapped fallback set, as on desktop.
  const own = resolve(repo, "crates/icons/assets/zuse");
  const icon = name => existsSync(resolve(own, `${name}.svg`)) ? resolve(own, `${name}.svg`) : resolve(directory, `${name}.svg`);
  return { style: solid ? "solid-rounded" : "free-rounded", icons: Object.fromEntries(names.map(name => [name, readFileSync(icon(name), "utf8")])) };
}

export function nativeIconsPlugin() {
  const id = "virtual:zuse-control-icons";
  let selected;
  return {
    name: "zuse-native-icons",
    resolveId(source) { if (source === id) return `\0${id}`; },
    load(source) {
      if (source !== `\0${id}`) return;
      selected ??= controlIcons();
      return `export const icons = ${JSON.stringify(selected.icons)}; export const style = ${JSON.stringify(selected.style)};`;
    },
  };
}

export function paletteCss(themes) {
  const kebab = value => value.replace(/[A-Z]/g, letter => `-${letter.toLowerCase()}`);
  return "/* Generated from crates/theme. Run node scripts/native-assets.mjs to update. */\n" + Object.entries(themes).map(([id, theme]) => {
    const variables = Object.fromEntries(Object.entries(theme.colors).map(([role, color]) => [role === "background" ? "bg" : kebab(role), color]));
    Object.assign(variables, { accent: theme.accent.primary, "accent-strong": theme.accent.strong, "accent-wash": theme.accent.wash, "on-accent": theme.accent.on, selection: theme.accent.selection, caret: theme.accent.caret, busy: theme.accent.activity,
      "glyph-light": theme.accent.glyph[0], "glyph-mid": theme.accent.glyph[1], "glyph-deep": theme.accent.glyph[2], terminal: theme.terminal.background, "terminal-foreground": theme.terminal.foreground, "terminal-selection": theme.terminal.selection });
    for (const [role, color] of Object.entries(theme.syntax)) variables[`syntax-${kebab(role)}`] = color;
    const selector = id === "zuse-dark" ? ':root, [data-theme="dark"]' : '[data-theme="light"]';
    return `${selector} {\n${Object.entries(variables).map(([role, color]) => `  --${role}: ${color};`).join("\n")}\n}\n`;
  }).join("\n");
}

// Read the native type ladder and compact settings metrics so every route stays on the same scale.
export function metricsCss() {
  const typography = readFileSync(resolve(repo, "crates/ui/src/typography.rs"), "utf8");
  const settings = readFileSync(resolve(repo, "crates/viewport/src/settings_style.rs"), "utf8");
  const value = (source, name) => {
    const match = source.match(new RegExp(`pub const ${name}: f32 = ([\\d.]+)`));
    if (!match) throw new Error(`Native metric missing: ${name}`);
    return `${Number(match[1])}px`;
  };
  const variables = Object.fromEntries(["XS", "SM", "MD", "LG", "XL", "2XL"].map(size => [`text-${size.toLowerCase()}`, value(typography, `TEXT_${size}`)]));
  variables["text-base"] = variables["text-sm"];
  for (const [role, name] of Object.entries({ "settings-row-title": "TITLE_SIZE", "settings-row-description": "DESCRIPTION_SIZE" })) variables[role] = value(settings, name);
  return `/* Generated from native typography and settings metrics. */\n:root {\n${Object.entries(variables).map(([role, metric]) => `  --${role}: ${metric};`).join("\n")}\n}\n`;
}

function checkIconNames() {
  const ui = resolve(repo, "crates/ui/assets/icons");
  const known = new Set(readdirSync(ui).filter(file => file.endsWith(".svg")).map(file => file.slice(0, -4)));
  for (const row of readFileSync(resolve(repo, "crates/icons/mapping.tsv"), "utf8").trim().split("\n")) known.add(row.split("\t")[0]);
  const src = resolve(repo, "apps/web-solid/src");
  const aliases = Object.fromEntries([...readFileSync(resolve(src, "ui/Icon.tsx"), "utf8").matchAll(/"([^"]+)": "([^"]+)"/g)].map(match => [match[1], match[2]]));
  for (const file of readdirSync(src, { recursive: true }).filter(file => file.endsWith(".tsx"))) {
    for (const match of readFileSync(resolve(src, file), "utf8").matchAll(/<(?:Icon|Glyph)\s+name="([^"]+)"|\bicon="([^"]+)"|\bicon:\s*"([^"]+)"/g)) {
      const name = match[1] ?? match[2] ?? match[3];
      if (name !== "true" && !known.has(aliases[name] ?? name)) throw new Error(`Unknown icon ${name} in ${file}`);
    }
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  checkIconNames();
  const palette = execFileSync("cargo", ["run", "--quiet", "--locked", "-p", "zuse-theme", "--bin", "zuse-theme-web"], { cwd: repo, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] }).trim() + "\n";
  for (const [file, content] of [["native-palette.json", palette], ["native-palette.css", paletteCss(JSON.parse(palette))], ["native-metrics.css", metricsCss()]]) {
    const destination = resolve(repo, "apps/web-solid/src/ui", file);
    if (process.argv.includes("--check")) {
      if (readFileSync(destination, "utf8") !== content) throw new Error("Browser assets differ from desktop. Run node scripts/native-assets.mjs.");
    } else writeFileSync(destination, content);
  }
}
