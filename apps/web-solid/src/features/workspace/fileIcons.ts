// File identity icons, resolved like crates/ui/src/file_icons.rs: the tree icon set (crates/icons) names most files,
// and the complete theme (crates/ui/assets/file-icons) covers what the tree set only knows as a generic page.
import { createSignal } from "solid-js";
import { type IconSets, parseTreeIcons, resolveIcon, type ThemeManifest } from "./file-icon-names";

const byName = (urls: Record<string, string>) =>
  new Map(Object.entries(urls).map(([path, url]) => [path.slice(path.lastIndexOf("/") + 1, -4), url]));

const treeUrls = byName(import.meta.glob("../../../../../crates/icons/assets/files/*.svg", { query: "?no-inline", import: "default", eager: true }) as Record<string, string>);
const themeUrls = byName(import.meta.glob("../../../../../crates/ui/assets/file-icons/files/*.svg", { query: "?no-inline", import: "default", eager: true }) as Record<string, string>);

const [sets, setSets] = createSignal<IconSets | null>(null);
let loading = false;

function ensureSets() {
  if (loading) return;
  loading = true;
  // Desktop's own tables, in chunks of their own to stay off the first paint.
  void Promise.all([
    import("../../../../../crates/icons/src/files.rs?raw") as Promise<{ default: string }>,
    import("../../../../../crates/ui/src/file-icons.json?raw") as Promise<{ default: string }>,
  ]).then(([tree, theme]) => {
    // The theme file is JSONC.
    setSets({ tree: parseTreeIcons(tree.default), theme: JSON.parse(theme.default.replace(/,(\s*[}\]])/g, "$1")) as ThemeManifest });
  }).catch(() => {
    // Generic icons remain.
  });
}

/** URL of a file's identity icon, reactive to the tables arriving. */
export function fileIconUrl(name: string): string | undefined {
  ensureSets();
  const generic = treeUrls.get("default");
  const loaded = sets();
  if (!loaded) return generic;
  const icon = resolveIcon(name, loaded);
  return (icon.set === "tree" ? treeUrls : themeUrls).get(icon.name) ?? generic;
}
