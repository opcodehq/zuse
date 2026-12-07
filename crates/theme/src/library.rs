use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Cursor, Read as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::vscode::{
    CompileOptions, DetectedThemeSource, ImportReport, SourceCompilation,
    compile_extracted_package, compile_source, package_relative,
};
use crate::{ThemeFamily, ThemeRegistry, replace_custom_families};

const LIBRARY_FILE: &str = "theme-library.json";
const MAX_LIBRARY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LIBRARY_ENTRIES: usize = 256;
const MAX_LIBRARY_VARIANTS: usize = 1024;
const MAX_THEME_JSON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PACKAGE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PACKAGE_ENTRIES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    Snapshot,
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CustomThemeSource {
    ImportedSnapshot {
        imported_from: Option<PathBuf>,
    },
    LinkedFile {
        path: PathBuf,
    },
    LinkedPackage {
        path: PathBuf,
    },
    /// A native resolved-family file created by Zuse for direct editing.
    EditableFile {
        path: PathBuf,
    },
}

impl CustomThemeSource {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::ImportedSnapshot { imported_from } => imported_from.as_deref(),
            Self::LinkedFile { path }
            | Self::LinkedPackage { path }
            | Self::EditableFile { path } => Some(path),
        }
    }

    pub fn is_linked(&self) -> bool {
        matches!(
            self,
            Self::LinkedFile { .. } | Self::LinkedPackage { .. } | Self::EditableFile { .. }
        )
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::ImportedSnapshot { .. } => "Imported",
            Self::LinkedFile { .. } => "Linked file",
            Self::LinkedPackage { .. } => "Linked package",
            Self::EditableFile { .. } => "Editable file",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CustomThemeStatus {
    Ready,
    Warning { message: String },
}

impl Default for CustomThemeStatus {
    fn default() -> Self {
        Self::Ready
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomThemeEntry {
    pub id: String,
    pub name: String,
    pub source: CustomThemeSource,
    pub family: ThemeFamily,
    pub reports: BTreeMap<String, ImportReport>,
    pub selected_variant_ids: Vec<String>,
    #[serde(default)]
    pub status: CustomThemeStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomThemeLibrary {
    #[serde(default)]
    pub entries: Vec<CustomThemeEntry>,
}

impl CustomThemeLibrary {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(LIBRARY_FILE)
    }

    pub fn load(data_dir: &Path) -> Result<Self> {
        let path = Self::path(data_dir);
        let backup = backup_path(&path);
        let load_path = if path.exists() { &path } else { &backup };
        let source = match read_library_file(load_path) {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => {
                return Err(error).with_context(|| format!("could not read {}", path.display()));
            }
        };
        let library: Self = serde_json::from_str(&source)
            .with_context(|| format!("could not parse {}", load_path.display()))?;
        library.validate_capacity()?;
        Ok(library)
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        self.validate_capacity()?;
        fs::create_dir_all(data_dir)
            .with_context(|| format!("could not create {}", data_dir.display()))?;
        let path = Self::path(data_dir);
        let encoded = serde_json::to_vec_pretty(self)?;
        if encoded.len() as u64 > MAX_LIBRARY_BYTES {
            bail!("custom theme library exceeds the {MAX_LIBRARY_BYTES}-byte limit");
        }
        replace_file_recoverably(&path, &encoded)
    }

    pub fn install_runtime(&self) {
        replace_custom_families(
            self.entries
                .iter()
                .map(|entry| entry.family.clone())
                .collect(),
        );
    }

    pub fn entry(&self, id: &str) -> Option<&CustomThemeEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn compile(path: &Path, family_id: &str, family_name: &str) -> Result<SourceCompilation> {
        let options = CompileOptions {
            family_id: family_id.into(),
            family_name: family_name.into(),
            source_url: path.display().to_string(),
            revision: "local".into(),
            license: "User supplied".into(),
        };
        if path.is_file() && path.file_name().is_some_and(|name| name != "package.json") {
            let file = fs::File::open(path)?;
            let mut source = String::new();
            file.take(MAX_THEME_JSON_BYTES + 1)
                .read_to_string(&mut source)?;
            if source.len() as u64 > MAX_THEME_JSON_BYTES {
                bail!("theme JSON exceeds the {MAX_THEME_JSON_BYTES}-byte limit");
            }
            if let Ok(value) = json5::from_str(&source)
                && let Some(compilation) =
                    compile_own_format(&value, &path.canonicalize()?, &options.family_id)?
            {
                return Ok(compilation);
            }
        }
        compile_source(path, options)
    }

    pub fn compile_pasted(source: &str) -> Result<SourceCompilation> {
        if source.len() as u64 > MAX_THEME_JSON_BYTES {
            bail!("theme JSON exceeds the {MAX_THEME_JSON_BYTES}-byte limit");
        }
        let source = source.trim().trim_start_matches('\u{feff}').trim();
        let source = strip_code_fence(source).unwrap_or(source);
        let value: serde_json::Value = json5::from_str(source).context("invalid theme JSON")?;
        if let Some(compilation) = compile_own_format(&value, Path::new(""), "custom-theme")? {
            return Ok(compilation);
        }
        let has_workbench_colors = value
            .get("colors")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|colors| colors.keys().any(|key| key.contains('.')));
        if !has_workbench_colors
            && value.get("tokenColors").is_none()
            && value.get("semanticTokenColors").is_none()
        {
            bail!("expected Zuse, T3 Code, or VS Code theme JSON");
        }
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("pasted-theme.json");
        fs::write(&path, source)?;
        let mut compilation = compile_source(
            &path,
            CompileOptions {
                family_id: "custom-theme".into(),
                family_name: "Pasted theme".into(),
                source_url: "clipboard".into(),
                revision: "local".into(),
                license: "User supplied".into(),
            },
        )?;
        compilation.family.name = compilation.family.variants[0].name.clone();
        compilation.path.clear();
        for report in compilation.reports.values_mut() {
            report.source_files = vec!["clipboard".into()];
        }
        Ok(compilation)
    }

    pub fn compile_community_package(
        bytes: &[u8],
        options: CompileOptions,
    ) -> Result<SourceCompilation> {
        if bytes.len() as u64 > MAX_PACKAGE_BYTES {
            bail!("theme package exceeds the download limit");
        }
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
        if archive.len() > MAX_PACKAGE_ENTRIES {
            bail!("theme package contains too many files");
        }
        // Only referenced files are extracted. Some token files have no
        // extension, so index every safe path without guessing its format.
        let mut index = BTreeMap::new();
        let mut seen = HashSet::new();
        let mut ambiguous = HashSet::new();
        // ZipArchive indexes by name, so exact duplicates are collapsed. Walk
        // central-directory records independently before asking it to open any
        // local header. Associate first-seen raw names with zip's decoded names.
        let mut cursor = usize::try_from(archive.central_directory_start())?;
        let mut raw_names = BTreeMap::<Vec<u8>, usize>::new();
        let mut entries = 0usize;
        while bytes.get(cursor..cursor + 4) == Some(&[0x50, 0x4b, 0x01, 0x02]) {
            let header = bytes
                .get(cursor..cursor + 46)
                .context("truncated central directory")?;
            let field_len =
                |offset: usize| u16::from_le_bytes([header[offset], header[offset + 1]]) as usize;
            let (name_len, extra_len, comment_len) = (field_len(28), field_len(30), field_len(32));
            let end = cursor
                .checked_add(46 + name_len + extra_len + comment_len)
                .context("invalid central directory")?;
            let name = bytes
                .get(cursor + 46..cursor + 46 + name_len)
                .context("truncated central directory name")?;
            if end > bytes.len() {
                bail!("truncated central directory entry");
            }
            entries += 1;
            if entries > MAX_PACKAGE_ENTRIES {
                bail!("theme package contains too many files");
            }
            let next_index = raw_names.len();
            let position = *raw_names.entry(name.to_vec()).or_insert(next_index);
            let decoded = archive
                .name_for_index(position)
                .context("ambiguous ZIP entry names")?;
            let path = Path::new(decoded);
            if !decoded.ends_with('/')
                && let Ok(relative) = path.strip_prefix("extension")
                && !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|component| matches!(component, std::path::Component::Normal(_)))
                && !relative
                    .components()
                    .any(|part| part.as_os_str() == "node_modules")
            {
                let folded = relative.to_string_lossy().to_lowercase();
                if !seen.insert(folded.clone()) {
                    ambiguous.insert(folded);
                }
                index.insert(relative.to_path_buf(), position);
            }
            cursor = end;
        }
        if raw_names.len() != archive.len() {
            bail!("theme package contains ambiguous ZIP names");
        }
        // Extract the manifest, the themes it declares, and whatever those
        // files `include` or load `tokenColors` from, wherever they sit in the
        // package. Unrelated data never counts against the limits.
        let mut queue = std::collections::VecDeque::from([PathBuf::from("package.json")]);
        let scratch = tempfile::tempdir()?;
        let root = scratch.path().canonicalize()?;
        let mut visited = HashSet::new();
        let mut unavailable = BTreeMap::new();
        let mut available = MAX_PACKAGE_BYTES;
        while let Some(relative) = queue.pop_front() {
            if !visited.insert(relative.clone()) {
                continue;
            }
            let manifest = relative == Path::new("package.json");
            if ambiguous.contains(&relative.to_string_lossy().to_lowercase()) {
                if manifest {
                    bail!("theme package contains ambiguous manifest paths");
                }
                unavailable.insert(relative, "ambiguous path in theme package");
                continue;
            }
            let Some(&position) = index.get(&relative) else {
                if manifest {
                    bail!("theme package is missing its manifest");
                }
                // Preserve case-sensitive archive lookup on all file systems.
                unavailable.insert(relative, "file is missing from the theme package");
                continue;
            };
            let entry = match archive.by_index(position) {
                Ok(entry) => entry,
                Err(error) if manifest => return Err(error).context("could not open package.json"),
                Err(_) => {
                    unavailable.insert(relative, "could not open file from the theme package");
                    continue;
                }
            };
            if !entry.is_file() || entry.is_symlink() {
                if manifest {
                    bail!("package.json is not a regular file");
                }
                unavailable.insert(relative, "not a regular file in theme package");
                continue;
            }
            let mut contents = Vec::new();
            let file_result = if entry.size() > MAX_THEME_JSON_BYTES {
                Err("file exceeds the theme package per-file limit")
            } else if entry.size() > available {
                bail!("theme package exceeds the extracted data limit");
            } else {
                let limit = available.min(MAX_THEME_JSON_BYTES);
                let read = entry.take(limit + 1).read_to_end(&mut contents);
                let bytes_read = contents.len() as u64;
                if bytes_read > available {
                    bail!("theme package exceeds the extracted data limit");
                }
                available -= bytes_read;
                if bytes_read > MAX_THEME_JSON_BYTES {
                    Err("file exceeds the theme package per-file limit")
                } else {
                    read.map(|_| ())
                        .map_err(|_| "could not read file from the theme package")
                }
            };
            if let Err(reason) = file_result {
                if manifest {
                    bail!("package.json: {reason}");
                }
                unavailable.insert(relative, reason);
                continue;
            }
            let destination = root.join(&relative);
            fs::create_dir_all(destination.parent().context("theme file has no parent")?)?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination)?
                .write_all(&contents)?;
            if manifest {
                queue.extend(declared_theme_paths(&contents));
            } else {
                queue.extend(theme_dependencies(&relative, &contents));
            }
        }
        let manifest = root.join("package.json");
        let mut compilation = compile_extracted_package(&manifest, options, &unavailable)?;
        compilation.path.clear();
        for failure in &mut compilation.failures {
            if let Ok(relative) = failure.path.strip_prefix(&root) {
                failure.path = relative.to_path_buf();
            }
        }
        for report in compilation.reports.values_mut() {
            for source in &mut report.source_files {
                if let Ok(relative) = Path::new(source).strip_prefix(&root) {
                    *source = relative.to_string_lossy().into_owned();
                }
            }
        }
        Ok(compilation)
    }

    pub fn install(
        &mut self,
        compilation: SourceCompilation,
        selected_variant_ids: &[String],
        mode: InstallMode,
    ) -> Result<String> {
        let selected: HashSet<_> = selected_variant_ids.iter().collect();
        let mut family = compilation.family;
        family
            .variants
            .retain(|variant| selected.is_empty() || selected.contains(&variant.id));
        if family.variants.is_empty() {
            bail!("select at least one successfully compiled variant");
        }
        self.ensure_capacity_for(family.variants.len())?;
        let entry_id = unique_id(
            &family.id,
            self.entries.iter().map(|entry| entry.id.as_str()),
        );
        let old_variant_ids = family
            .variants
            .iter()
            .map(|variant| variant.id.clone())
            .collect::<Vec<_>>();
        if entry_id != family.id {
            rekey_family(&mut family, &entry_id);
        }
        let errors = validation_errors(&family);
        if !errors.is_empty() {
            bail!("theme validation failed: {}", errors.join("; "));
        }
        let selected_variant_ids = family
            .variants
            .iter()
            .map(|variant| variant.id.clone())
            .collect::<Vec<_>>();
        let mut reports = BTreeMap::new();
        for (old_id, variant) in old_variant_ids.iter().zip(&family.variants) {
            if let Some(report) = compilation.reports.get(old_id) {
                reports.insert(variant.id.clone(), report.clone());
            }
        }
        let path = compilation.path;
        if mode == InstallMode::Link && path.as_os_str().is_empty() {
            bail!("only local sources can be linked");
        }
        let source = match (mode, compilation.source_kind) {
            (InstallMode::Snapshot, _) => CustomThemeSource::ImportedSnapshot {
                imported_from: (!path.as_os_str().is_empty()).then_some(path),
            },
            (InstallMode::Link, DetectedThemeSource::File) => {
                CustomThemeSource::LinkedFile { path }
            }
            (InstallMode::Link, DetectedThemeSource::Package) => {
                CustomThemeSource::LinkedPackage { path }
            }
        };
        self.entries.push(CustomThemeEntry {
            id: entry_id.clone(),
            name: family.name.clone(),
            source,
            family,
            reports,
            selected_variant_ids,
            status: CustomThemeStatus::Ready,
        });
        self.validate_capacity()?;
        Ok(entry_id)
    }

    /// Reload a linked source. The existing compiled family is only replaced
    /// after a complete successful compile, preserving the last known good
    /// version on any source error.
    pub fn reload(&mut self, id: &str) -> Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or_else(|| anyhow!("unknown custom theme `{id}`"))?;
        let path = match &entry.source {
            CustomThemeSource::LinkedFile { path } | CustomThemeSource::LinkedPackage { path } => {
                path.clone()
            }
            CustomThemeSource::EditableFile { path } => {
                let path = path.clone();
                let family = match load_editable_family(&path, &entry.id) {
                    Ok(family) => family,
                    Err(error) => {
                        entry.status = CustomThemeStatus::Warning {
                            message: error.to_string(),
                        };
                        return Err(error);
                    }
                };
                entry.selected_variant_ids = family
                    .variants
                    .iter()
                    .map(|variant| variant.id.clone())
                    .collect();
                entry.name = family.name.clone();
                entry.family = family;
                entry.reports.clear();
                entry.status = CustomThemeStatus::Ready;
                return Ok(());
            }
            CustomThemeSource::ImportedSnapshot { .. } => bail!("imported snapshots cannot reload"),
        };
        let wanted: HashSet<_> = entry.selected_variant_ids.iter().cloned().collect();
        let compilation = match Self::compile(&path, &entry.id, &entry.name) {
            Ok(compilation) => {
                let selected_failures = compilation
                    .failures
                    .iter()
                    .filter(|failure| wanted.contains(&failure.id))
                    .map(|failure| format!("{}: {}", failure.name, failure.message))
                    .collect::<Vec<_>>();
                if selected_failures.is_empty() {
                    compilation
                } else {
                    let message = selected_failures.join("; ");
                    entry.status = CustomThemeStatus::Warning {
                        message: message.clone(),
                    };
                    return Err(anyhow!(message));
                }
            }
            Err(error) => {
                entry.status = CustomThemeStatus::Warning {
                    message: error.to_string(),
                };
                return Err(error);
            }
        };
        let mut family = compilation.family;
        family
            .variants
            .retain(|variant| wanted.contains(&variant.id));
        if family.variants.is_empty() {
            let message = "the linked source no longer contains any selected variants".to_string();
            entry.status = CustomThemeStatus::Warning {
                message: message.clone(),
            };
            bail!(message);
        }
        let errors = validation_errors(&family);
        if !errors.is_empty() {
            let message = format!("theme validation failed: {}", errors.join("; "));
            entry.status = CustomThemeStatus::Warning {
                message: message.clone(),
            };
            bail!(message);
        }
        entry.family = family;
        entry.reports = compilation
            .reports
            .into_iter()
            .filter(|(variant_id, _)| wanted.contains(variant_id))
            .collect();
        entry.status = CustomThemeStatus::Ready;
        Ok(())
    }

    pub fn unlink(&mut self, id: &str) -> Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or_else(|| anyhow!("unknown custom theme `{id}`"))?;
        let imported_from = entry.source.path().map(Path::to_path_buf);
        entry.source = CustomThemeSource::ImportedSnapshot { imported_from };
        entry.status = CustomThemeStatus::Ready;
        Ok(())
    }

    pub fn duplicate_as_snapshot(&mut self, id: &str) -> Result<String> {
        let original = self
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown custom theme `{id}`"))?;
        self.ensure_capacity_for(original.family.variants.len())?;
        let new_id = unique_id(
            &format!("{}-copy", original.id),
            self.entries.iter().map(|entry| entry.id.as_str()),
        );
        let mut duplicate = original;
        duplicate.id = new_id.clone();
        duplicate.name = format!("{} Copy", duplicate.name);
        let old_variant_ids = duplicate
            .family
            .variants
            .iter()
            .map(|variant| variant.id.clone())
            .collect::<Vec<_>>();
        rekey_family(&mut duplicate.family, &new_id);
        duplicate.reports = old_variant_ids
            .iter()
            .zip(&duplicate.family.variants)
            .filter_map(|(old_id, variant)| {
                duplicate
                    .reports
                    .get(old_id)
                    .cloned()
                    .map(|report| (variant.id.clone(), report))
            })
            .collect();
        duplicate.selected_variant_ids = duplicate
            .family
            .variants
            .iter()
            .map(|variant| variant.id.clone())
            .collect();
        duplicate.source = CustomThemeSource::ImportedSnapshot {
            imported_from: duplicate.source.path().map(Path::to_path_buf),
        };
        duplicate.status = CustomThemeStatus::Ready;
        self.entries.push(duplicate);
        Ok(new_id)
    }

    /// Duplicate a compiled family into a native, user-editable file. Reveal
    /// opens that file in the system file manager; Reload validates it and
    /// preserves the last known good family if an edit is invalid.
    pub fn duplicate_as_editable(&mut self, id: &str, data_dir: &Path) -> Result<String> {
        let mut family = self
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.family.clone())
            .or_else(|| {
                ThemeRegistry::builtin()
                    .families
                    .iter()
                    .find(|family| family.id == id)
                    .cloned()
            })
            .ok_or_else(|| anyhow!("unknown custom theme `{id}`"))?;
        family.name = format!("{} Copy", family.name);
        self.create_editable(family, data_dir)
    }

    pub fn create_editable(&mut self, mut family: ThemeFamily, data_dir: &Path) -> Result<String> {
        if family.id.is_empty()
            || !family
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            bail!("invalid editable theme identifier");
        }
        self.ensure_capacity_for(family.variants.len())?;
        let editable_dir = data_dir.join("custom-themes");
        fs::create_dir_all(&editable_dir)
            .with_context(|| format!("could not create {}", editable_dir.display()))?;
        let used_files = fs::read_dir(&editable_dir)?
            .filter_map(Result::ok)
            .filter_map(|file| file.file_name().into_string().ok())
            .filter_map(|name| name.strip_suffix(".zuse-theme.json").map(str::to_owned))
            .collect::<Vec<_>>();
        let new_id = unique_id(
            &format!("{}-copy", family.id),
            self.entries
                .iter()
                .map(|entry| entry.id.as_str())
                .chain(used_files.iter().map(String::as_str)),
        );
        rekey_family(&mut family, &new_id);
        let errors = validation_errors(&family);
        if !errors.is_empty() {
            bail!("theme validation failed: {}", errors.join("; "));
        }

        let path = editable_dir.join(format!("{new_id}.zuse-theme.json"));
        replace_file_recoverably(&path, &serde_json::to_vec_pretty(&family)?)?;

        let selected_variant_ids = family
            .variants
            .iter()
            .map(|variant| variant.id.clone())
            .collect();
        self.entries.push(CustomThemeEntry {
            id: new_id.clone(),
            name: family.name.clone(),
            source: CustomThemeSource::EditableFile { path },
            family,
            reports: BTreeMap::new(),
            selected_variant_ids,
            status: CustomThemeStatus::Ready,
        });
        Ok(new_id)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        self.entries.len() != before
    }

    fn validate_capacity(&self) -> Result<()> {
        if self.entries.len() > MAX_LIBRARY_ENTRIES {
            bail!("custom theme library is limited to {MAX_LIBRARY_ENTRIES} entries");
        }
        let variants = self
            .entries
            .iter()
            .try_fold(0usize, |count, entry| {
                count.checked_add(entry.family.variants.len())
            })
            .ok_or_else(|| anyhow!("custom theme variant count overflow"))?;
        if variants > MAX_LIBRARY_VARIANTS {
            bail!("custom theme library is limited to {MAX_LIBRARY_VARIANTS} variants");
        }
        Ok(())
    }

    fn ensure_capacity_for(&self, additional_variants: usize) -> Result<()> {
        if self.entries.len() >= MAX_LIBRARY_ENTRIES {
            bail!("custom theme library is limited to {MAX_LIBRARY_ENTRIES} entries");
        }
        let current = self
            .entries
            .iter()
            .try_fold(0usize, |count, entry| {
                count.checked_add(entry.family.variants.len())
            })
            .ok_or_else(|| anyhow!("custom theme variant count overflow"))?;
        if current
            .checked_add(additional_variants)
            .is_none_or(|total| total > MAX_LIBRARY_VARIANTS)
        {
            bail!("custom theme library is limited to {MAX_LIBRARY_VARIANTS} variants");
        }
        Ok(())
    }
}

/// The paths declared by the manifest. Compilation reports manifest errors.
fn declared_theme_paths(contents: &[u8]) -> Vec<PathBuf> {
    let Ok(text) = std::str::from_utf8(contents) else {
        return Vec::new();
    };
    let Ok(manifest) = json5::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    manifest["contributes"]["themes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|theme| package_relative(Path::new(""), theme["path"].as_str()?))
        .collect()
}

/// Files a theme loads by relative path: its `include` parent and a
/// `tokenColors` file reference.
fn theme_dependencies(theme: &Path, contents: &[u8]) -> Vec<PathBuf> {
    let Ok(text) = std::str::from_utf8(contents) else {
        return Vec::new();
    };
    let Ok(value) = json5::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let base = theme.parent().unwrap_or(Path::new(""));
    ["include", "tokenColors"]
        .into_iter()
        .filter_map(|key| package_relative(base, value.get(key)?.as_str()?))
        .collect()
}

/// The body of a Markdown code fence (``` or ~~~, any length of at least
/// three, optional info string), when the whole input is one. The closing
/// fence must use the opener's character, at least as many times, with only
/// whitespace after it.
fn strip_code_fence(source: &str) -> Option<&str> {
    let marker = source.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let opener = source.chars().take_while(|c| *c == marker).count();
    if opener < 3 {
        return None;
    }
    let (_, rest) = source.split_once('\n')?;
    let (body, closing) = rest
        .trim_end()
        .rsplit_once('\n')
        .unwrap_or(("", rest.trim_end()));
    let closing = closing.trim();
    let closes = closing.chars().all(|c| c == marker) && closing.chars().count() >= opener;
    closes.then(|| body.trim())
}

/// A Zuse export or a T3 Code palette, parsed leniently (comments and
/// trailing commas allowed); `None` hands the source to the VS Code compiler.
fn compile_own_format(
    value: &serde_json::Value,
    path: &Path,
    family_id: &str,
) -> Result<Option<SourceCompilation>> {
    match compile_native(value, path, family_id)? {
        Some(compilation) => Ok(Some(compilation)),
        None => crate::t3::compile(value, path, family_id),
    }
}

fn compile_native(
    value: &serde_json::Value,
    path: &Path,
    family_id: &str,
) -> Result<Option<SourceCompilation>> {
    if !value
        .get("variants")
        .is_some_and(serde_json::Value::is_array)
    {
        return Ok(None);
    }
    let mut family: ThemeFamily =
        serde_json::from_value(value.clone()).context("invalid Zuse theme JSON")?;
    if family.variants.is_empty() || family.variants.len() > MAX_LIBRARY_VARIANTS {
        bail!("a Zuse theme must contain between 1 and {MAX_LIBRARY_VARIANTS} variants");
    }
    if family.id != family_id {
        rekey_family(&mut family, family_id);
    }
    let errors = validation_errors(&family);
    if !errors.is_empty() {
        bail!("theme validation failed: {}", errors.join("; "));
    }
    Ok(Some(SourceCompilation {
        path: path.into(),
        source_kind: DetectedThemeSource::File,
        family,
        reports: BTreeMap::new(),
        failures: Vec::new(),
    }))
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

fn read_library_file(path: &Path) -> io::Result<String> {
    let size = fs::metadata(path)?.len();
    if size > MAX_LIBRARY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("custom theme library exceeds the {MAX_LIBRARY_BYTES}-byte limit"),
        ));
    }
    fs::read_to_string(path)
}

/// Replace `path` without relying on rename-over-existing semantics (which
/// Windows does not provide). The backup also lets startup recover if the
/// process stops between the two renames. Symlinks are not followed here: the
/// managed data-dir path itself is replaced.
fn replace_file_recoverably(path: &Path, contents: &[u8]) -> Result<()> {
    let temporary = path.with_extension("json.tmp");
    let backup = backup_path(path);
    let mut file = fs::File::create(&temporary)
        .with_context(|| format!("could not create {}", temporary.display()))?;
    file.write_all(contents)
        .with_context(|| format!("could not write {}", temporary.display()))?;
    file.sync_all()
        .with_context(|| format!("could not sync {}", temporary.display()))?;
    drop(file);

    if !path.exists() {
        fs::rename(&temporary, path)
            .with_context(|| format!("could not install {}", path.display()))?;
        return Ok(());
    }
    if backup.exists() {
        fs::remove_file(&backup)
            .with_context(|| format!("could not remove stale backup {}", backup.display()))?;
    }
    fs::rename(path, &backup).with_context(|| format!("could not back up {}", path.display()))?;
    if let Err(error) = fs::rename(&temporary, path) {
        let restore = fs::rename(&backup, path);
        return match restore {
            Ok(()) => Err(error).with_context(|| format!("could not replace {}", path.display())),
            Err(restore_error) => Err(anyhow!(
                "could not replace {}; recovery copy remains at {} ({error}); restore failed: {restore_error}",
                path.display(),
                backup.display()
            )),
        };
    }
    // The committed primary is authoritative. A stale backup is harmless and
    // will be cleared before the next save; cleanup failure must not make the
    // caller believe an already-committed replacement failed.
    let _ = fs::remove_file(&backup);
    Ok(())
}

fn load_editable_family(path: &Path, expected_id: &str) -> Result<ThemeFamily> {
    let source = read_library_file(path)
        .with_context(|| format!("could not read editable theme {}", path.display()))?;
    let family: ThemeFamily = serde_json::from_str(&source)
        .with_context(|| format!("could not parse editable theme {}", path.display()))?;
    if family.id != expected_id {
        bail!(
            "editable theme family id must remain `{expected_id}` (found `{}`)",
            family.id
        );
    }
    let errors = validation_errors(&family);
    if !errors.is_empty() {
        bail!("editable theme validation failed: {}", errors.join("; "));
    }
    Ok(family)
}

fn validation_errors(family: &ThemeFamily) -> Vec<String> {
    ThemeRegistry {
        families: vec![family.clone()],
    }
    .validate()
    .into_iter()
    .filter(|issue| issue.is_blocking())
    .map(|issue| format!("{}: {}", issue.variant_id, issue.message))
    .collect()
}

fn unique_id<'a>(base: &str, existing: impl Iterator<Item = &'a str>) -> String {
    let existing = existing.collect::<HashSet<_>>();
    if !existing.contains(base) {
        return base.into();
    }
    (2..)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|candidate| !existing.contains(candidate.as_str()))
        .expect("an unused numeric suffix always exists")
}

fn rekey_family(family: &mut ThemeFamily, new_id: &str) {
    let old_id = family.id.clone();
    family.id = new_id.into();
    for variant in &mut family.variants {
        variant.family_id = new_id.into();
        variant.id = variant
            .id
            .strip_prefix(&old_id)
            .map(|suffix| format!("{new_id}{suffix}"))
            .unwrap_or_else(|| format!("{new_id}-{}", variant.id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_recovers_from_backup_left_between_replacement_renames() {
        let data = tempfile::tempdir().unwrap();
        let library = CustomThemeLibrary::default();
        library.save(data.path()).unwrap();
        let path = CustomThemeLibrary::path(data.path());
        fs::rename(&path, backup_path(&path)).unwrap();

        assert_eq!(CustomThemeLibrary::load(data.path()).unwrap(), library);
    }
}
