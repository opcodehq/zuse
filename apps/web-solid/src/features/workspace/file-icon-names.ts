// Which icon a filename gets. Pure, so it is tested against desktop's own tables.
export interface TreeIcons {
  names: Map<string, string>;
  extensions: Map<string, string>;
}
export interface ThemeManifest {
  iconDefinitions: Record<string, { iconPath: string }>;
  fileExtensions: Record<string, string>;
  fileNames: Record<string, string>;
}
export interface IconSets {
  tree: TreeIcons;
  theme: ThemeManifest;
}

/** Reads the two match tables of crates/icons/src/files.rs: exact names first, then extensions. */
export function parseTreeIcons(source: string): TreeIcons {
  const split = source.indexOf(".match_indices('.')");
  const arms = (text: string) => new Map([...text.matchAll(/"([^"]+)" => Some\("([^"]+)"\)/g)].map((m) => [m[1]!, m[2]!]));
  return { names: arms(source.slice(0, split)), extensions: arms(source.slice(split)) };
}

function* extensionsOf(name: string) {
  for (let at = name.indexOf("."); at >= 0; at = name.indexOf(".", at + 1)) yield name.slice(at + 1);
}

function themeIcon(name: string, theme: ThemeManifest): string | null {
  const icon = (id: string | undefined) => {
    const path = id && theme.iconDefinitions[id === "less" ? "brackets-sky" : id === "yml" ? "yaml" : id]?.iconPath;
    return path ? path.slice(path.lastIndexOf("/") + 1, -4) : null;
  };
  const exact = icon(theme.fileNames[name]);
  if (exact) return exact;
  for (const ext of extensionsOf(name)) {
    const found = icon(theme.fileExtensions[ext]);
    if (found) return found;
  }
  return null;
}

export function resolveIcon(path: string, sets: IconSets): { set: "tree" | "theme"; name: string } {
  // A mention may carry a line: `mod.rs:12`, `mod.rs:12:5`, `mod.rs:12-50`.
  path = path.replace(/:\d+(?:[-:]\d+)?$/, "");
  const name = path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1).toLowerCase();
  let tree = sets.tree.names.get(name);
  if (!tree) for (const ext of extensionsOf(name)) if ((tree = sets.tree.extensions.get(ext))) break;
  // The tree set draws an archive as a plain grey folder.
  if (!tree || tree === "default" || tree === "zip") {
    const themed = themeIcon(name, sets.theme);
    if (themed && themed !== "document") return { set: "theme", name: themed };
  }
  return { set: "tree", name: tree ?? "default" };
}
