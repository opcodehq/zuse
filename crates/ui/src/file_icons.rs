//! Deterministic file and folder identity icons backed by Symbols.
//!
//! Resolution preserves the VS Code theme's semantics: exact basenames win,
//! followed by the longest matching compound extension, an optional
//! syntax-language or MIME hint, and finally the generic file/folder icon. The
//! authored SVG colors are preserved in light mode; dark mode lifts the
//! palette's darker accents without replacing polychrome artwork with a tint.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use gpui::{App, AssetSource, Img, RenderImage, Result, SharedString, Styled as _, img};
use rust_embed::RustEmbed;
use serde::Deserialize;
use zuse_syntax::LanguageId;

use crate::theme::{Appearance, Theme};

const ASSET_PREFIX: &str = "file-icons/";

fn dark_icon_svg(svg: &str) -> String {
    // Lift shared palette accents, preserving bright colors, transparency,
    // gradients, and the contrasting black/white details within brand marks.
    let mut svg = svg.to_owned();
    for (original, brighter) in [
        ("#64748B", "#CBD5E1"),
        ("#71717A", "#D4D4D8"),
        ("#2563EB", "#60A5FA"),
        ("#EA580C", "#FB923C"),
        ("#16A34A", "#4ADE80"),
        ("#8B5CF6", "#A78BFA"),
        ("#A855F7", "#C084FC"),
    ] {
        svg = svg
            .replace(original, brighter)
            .replace(&original.to_ascii_lowercase(), brighter);
    }
    svg
}

/// Neutral seat for a polychrome file icon. Callers choose where a well is
/// appropriate; its counter-shade stays visible in both appearances without
/// tinting the authored artwork. Frost needs more coverage because the
/// backdrop beneath the translucent surface can vary.
pub(crate) fn well_bg(theme: &Theme) -> gpui::Hsla {
    let alpha = if theme.is_frost() { 0.32 } else { 0.16 };
    match theme.appearance {
        Appearance::Dark => crate::theme::grey(0).opacity(alpha),
        Appearance::Light => crate::theme::grey(255).opacity(alpha),
    }
}

#[derive(RustEmbed)]
#[folder = "assets/file-icons"]
struct EmbeddedFileIcons;

/// File-icon half of the application's composite gpui asset source.
pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = zuse_icons::load_file_icon(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        let Some(path) = path.strip_prefix(ASSET_PREFIX) else {
            return Ok(None);
        };
        if let Some(path) = path.strip_prefix("dark/") {
            return EmbeddedFileIcons::get(path)
                .map(|asset| {
                    let svg = std::str::from_utf8(&asset.data)?;
                    Ok(Cow::Owned(dark_icon_svg(svg).into_bytes()))
                })
                .transpose();
        }
        Ok(EmbeddedFileIcons::get(path).map(|asset| asset.data))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(EmbeddedFileIcons::iter()
            .map(|path| format!("{ASSET_PREFIX}{path}"))
            .filter(|asset_path| asset_path.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileIconKind {
    File,
    Directory,
    /// The workspace protocol does not currently expose a symlink target kind,
    /// so links resolve by filename and otherwise use the generic file glyph.
    Symlink,
}

#[derive(Debug, Clone, Copy)]
pub struct FileIconIdentity<'a> {
    pub kind: FileIconKind,
    pub name: &'a str,
    pub expanded: bool,
    pub language: Option<LanguageId>,
    pub mime_type: Option<&'a str>,
}

impl<'a> FileIconIdentity<'a> {
    pub fn file(path: &'a str) -> Self {
        Self {
            kind: FileIconKind::File,
            name: strip_line_suffix(path),
            expanded: false,
            language: None,
            mime_type: None,
        }
    }

    pub fn directory(path: &'a str, expanded: bool) -> Self {
        Self {
            kind: FileIconKind::Directory,
            name: path,
            expanded,
            language: None,
            mime_type: None,
        }
    }

    pub fn symlink(path: &'a str) -> Self {
        Self {
            kind: FileIconKind::Symlink,
            name: path,
            expanded: false,
            language: None,
            mime_type: None,
        }
    }

    pub fn with_language(mut self, language: LanguageId) -> Self {
        self.language = Some(language);
        self
    }

    pub fn with_mime_type(mut self, mime_type: &'a str) -> Self {
        self.mime_type = Some(mime_type);
        self
    }
}

#[derive(Debug, Deserialize)]
struct Manifest {
    #[serde(rename = "iconDefinitions")]
    icon_definitions: HashMap<String, IconDefinition>,
    file: Option<String>,
    folder: Option<String>,
    #[serde(default, rename = "fileExtensions")]
    file_extensions: HashMap<String, String>,
    #[serde(default, rename = "fileNames")]
    file_names: HashMap<String, String>,
    #[serde(default, rename = "folderNames")]
    folder_names: HashMap<String, String>,
    #[serde(default, rename = "languageIds")]
    language_ids: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct IconDefinition {
    #[serde(rename = "iconPath")]
    icon_path: String,
}

static MANIFEST: LazyLock<Manifest> = LazyLock::new(|| {
    let mut manifest: Manifest = serde_json::from_str(include_str!("file-icons.json"))
        .expect("bundled file-icon manifest must be valid");
    manifest.file_extensions = lowercase_keys(manifest.file_extensions);
    manifest.file_names = lowercase_keys(manifest.file_names);
    manifest.folder_names = lowercase_keys(manifest.folder_names);
    manifest
});

fn lowercase_keys(values: HashMap<String, String>) -> HashMap<String, String> {
    values
        .into_iter()
        .map(|(key, value)| (key.to_ascii_lowercase(), value))
        .collect()
}

/// Resolve an identity to the asset path registered with gpui.
pub fn asset_path(identity: FileIconIdentity<'_>, appearance: Appearance) -> SharedString {
    let name = basename(identity.name).to_ascii_lowercase();
    let asset = match identity.kind {
        FileIconKind::Directory => resolve_directory(&name, identity.expanded),
        FileIconKind::File | FileIconKind::Symlink => resolve_file(&name, identity),
    };
    let variant = if appearance == Appearance::Dark {
        "dark/"
    } else {
        ""
    };
    SharedString::from(format!("{ASSET_PREFIX}{variant}{asset}"))
}

/// Build a decorative, polychrome file-theme image.
///
/// GPUI's [`gpui::Svg`] element is intentionally monochrome: it extracts only
/// an alpha mask and requires a `text_color` before it paints. Loading the same
/// embedded SVG through [`gpui::img`] rasterizes its authored fills into a
/// polychrome image, preserving the VS Code theme artwork.
pub fn icon(identity: FileIconIdentity<'_>, appearance: Appearance) -> Img {
    let path = if matches!(identity.kind, FileIconKind::File | FileIconKind::Symlink) {
        file_icon_asset(identity, appearance)
    } else {
        asset_path(identity, appearance)
    };
    img(path).flex_none()
}

/// A file's glyph from the tree icon set, or from the complete theme when the
/// tree set has only its generic page for it (`.toml`, `.java`, `.env`, …).
fn file_icon_asset(identity: FileIconIdentity<'_>, appearance: Appearance) -> SharedString {
    let tree = zuse_icons::file_icon_path(identity.name);
    // The tree set draws an archive as a plain grey folder.
    let vague = tree == TREE_GENERIC_FILE || tree == TREE_ARCHIVE;
    if vague && has_specific_file_icon(identity.name) {
        asset_path(identity, appearance)
    } else {
        SharedString::from(tree)
    }
}

/// The tree icon set's page for a file it has no identity for.
const TREE_GENERIC_FILE: &str = "file-icons/tree/default.svg";
const TREE_ARCHIVE: &str = "file-icons/tree/zip.svg";

/// A file-theme icon rasterized for painting straight into a text layout,
/// where no [`Img`] element can sit. Rasterized once per asset path.
pub(crate) fn raster(path: &SharedString, cx: &App) -> Option<Arc<RenderImage>> {
    static CACHE: LazyLock<Mutex<HashMap<SharedString, Arc<RenderImage>>>> =
        LazyLock::new(Default::default);
    let mut cache = CACHE.lock().unwrap();
    if let Some(image) = cache.get(path) {
        return Some(image.clone());
    }
    let svg = Assets.load(path).ok()??;
    let image = cx.svg_renderer().render_single_frame(&svg, 2.0).ok()?;
    cache.insert(path.clone(), image.clone());
    Some(image)
}

/// Whether a filename resolves to a themed identity rather than the generic
/// document fallback. This is intentionally stricter than [`asset_path`]: it
/// lets prose renderers decorate a standalone filename without treating every
/// dotted token as a file reference.
pub(crate) fn has_specific_file_icon(path: &str) -> bool {
    let name = basename(path).to_ascii_lowercase();
    let identity = FileIconIdentity::file(path);
    resolve_file(&name, identity) != generic_file_asset()
}

fn basename(path: &str) -> &str {
    strip_line_suffix(path)
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// Strip a trailing `:12`, `:12:5`, or `:12-50` line anchor so file-icon
/// lookups see the real extension (`mod.rs:1-200` → `mod.rs`).
fn strip_line_suffix(path: &str) -> &str {
    let Some((head, tail)) = path.rsplit_once(':') else {
        return path;
    };
    if head.is_empty() || tail.is_empty() {
        return path;
    }
    let is_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some((start, end)) = tail.split_once('-') {
        if is_digits(start) && is_digits(end) {
            return head;
        }
    } else if is_digits(tail) {
        if let Some((head2, mid)) = head.rsplit_once(':')
            && !head2.is_empty()
            && is_digits(mid)
        {
            return head2;
        }
        return head;
    }
    path
}

fn definition_asset(definition: &str) -> Option<&'static str> {
    // These two identifiers are referenced by the upstream manifest but do not
    // have icon definitions. Its language associations reveal the intended
    // aliases, so resolve them rather than falling back to a generic document.
    let definition = match definition {
        "less" => "brackets-sky",
        "yml" => "yaml",
        definition => definition,
    };
    MANIFEST
        .icon_definitions
        .get(definition)?
        .icon_path
        .strip_prefix("./icons/")
}

fn resolve_directory(name: &str, _expanded: bool) -> &'static str {
    MANIFEST
        .folder_names
        .get(name)
        .or(MANIFEST.folder.as_ref())
        .and_then(|definition| definition_asset(definition))
        .unwrap_or("folders/folder.svg")
}

fn resolve_file(name: &str, identity: FileIconIdentity<'_>) -> &'static str {
    if let Some(asset) = MANIFEST
        .file_names
        .get(name)
        .and_then(|definition| definition_asset(definition))
    {
        return asset;
    }

    for extension in compound_extensions(name) {
        if let Some(asset) = MANIFEST
            .file_extensions
            .get(extension)
            .and_then(|definition| definition_asset(definition))
        {
            return asset;
        }
    }

    language_asset(identity.language)
        .or_else(|| mime_asset(identity.mime_type))
        .unwrap_or_else(generic_file_asset)
}

fn generic_file_asset() -> &'static str {
    MANIFEST
        .file
        .as_deref()
        .and_then(definition_asset)
        .unwrap_or("files/document.svg")
}

fn compound_extensions(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('.')
        .map(|(index, _)| &name[index + 1..])
        .filter(|extension| !extension.is_empty())
}

fn language_asset(language: Option<LanguageId>) -> Option<&'static str> {
    let language_id = match language? {
        LanguageId::Rust => "rust",
        LanguageId::JavaScript => "javascript",
        LanguageId::Jsx => "javascriptreact",
        LanguageId::TypeScript => "typescript",
        LanguageId::Tsx => "typescriptreact",
        LanguageId::Python => "python",
        LanguageId::Go => "go",
        LanguageId::Json | LanguageId::Jsonc => "json",
        LanguageId::Bash => "shellscript",
        LanguageId::Toml => return definition_asset("gear"),
        LanguageId::Markdown => "markdown",
        LanguageId::Html => "html",
        LanguageId::Css => "css",
        LanguageId::Yaml => "yaml",
        LanguageId::C => "c",
        LanguageId::Cpp => "cpp",
        LanguageId::CSharp => "csharp",
        LanguageId::Java => "java",
        LanguageId::Kotlin => return definition_asset("kotlin"),
        LanguageId::Swift => "swift",
        LanguageId::Ruby => "ruby",
        LanguageId::Php => "php",
        LanguageId::Sql => "sql",
        LanguageId::Lua => "lua",
        LanguageId::Dockerfile => "dockerfile",
        LanguageId::Nix => "nix",
        LanguageId::Make => "makefile",
    };
    MANIFEST
        .language_ids
        .get(language_id)
        .and_then(|definition| definition_asset(definition))
}

fn mime_asset(mime_type: Option<&str>) -> Option<&'static str> {
    let mime_type = mime_type?.split(';').next()?.trim().to_ascii_lowercase();
    definition_asset(match mime_type.as_str() {
        mime if mime.starts_with("image/") => "image",
        mime if mime.starts_with("audio/") => "audio",
        mime if mime.starts_with("video/") => "video",
        "application/json" | "application/ld+json" => "brackets-yellow",
        "application/pdf" => "pdf",
        "application/zip" | "application/gzip" | "application/x-tar" => "compressed",
        "text/markdown" => "markdown",
        "text/css" => "brackets-sky",
        "text/html" => "brackets-orange",
        _ => return None,
    })
}
