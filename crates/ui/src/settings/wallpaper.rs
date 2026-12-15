//! Folder-backed wallpaper rotation. Scan and decode away from the UI thread.
use std::path::{Path, PathBuf};

use gpui::{App, Global, Task};
use std::collections::VecDeque;

const HISTORY_LIMIT: usize = 8;

pub(super) fn remember(history: &mut Vec<PathBuf>, source: &Path) {
    history.retain(|path| path != source);
    history.insert(0, source.to_path_buf());
    history.truncate(HISTORY_LIMIT);
}

fn choose(
    folder: &Path,
    history: &[PathBuf],
) -> Result<
    (
        PathBuf,
        crate::attachments::StagedAttachment,
        image::DynamicImage,
    ),
    String,
> {
    let entries = std::fs::read_dir(folder).map_err(|_| {
        "Unable to read the wallpaper folder. Choose an accessible folder in Appearance."
            .to_string()
    })?;
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| "Unable to read the wallpaper folder.".to_string())?;
        let path = entry.path();
        let supported = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff"
                )
            });
        if supported && path.is_file() {
            // Independent random ranks give a random order without a new RNG dependency.
            candidates.push((uuid::Uuid::new_v4(), path));
        }
    }
    // Leave at least two random choices when the folder permits it. If those
    // files cannot decode, fall back through history from oldest to newest.
    let cooldown = candidates.len().saturating_sub(2).clamp(1, HISTORY_LIMIT);
    candidates.sort_by_key(|(rank, path)| {
        let recency = history
            .iter()
            .take(cooldown)
            .position(|recent| recent == path)
            .map_or(0, |position| cooldown - position);
        (recency, *rank)
    });
    for (_, path) in candidates {
        if let Ok(staged) = crate::attachments::stage_file_verbatim(&path)
            && let Ok(image) = crate::new_thread_background_image::decode(staged.bytes())
        {
            return Ok((path, staged, image));
        }
    }
    Err("No readable wallpapers found in this folder. Add images such as PNG or JPEG, or choose another folder.".into())
}

const LOOKAHEAD: usize = 3;

#[derive(Clone, PartialEq, Eq)]
struct QueueKey {
    folder: Option<PathBuf>,
    history: Vec<PathBuf>,
    /// Managed path only: adjusting the active image's framing must not
    /// discard the decoded lookahead.
    background: Option<String>,
    effect: super::NewThreadBackgroundEffect,
    light: bool,
    data_dir: PathBuf,
}

impl QueueKey {
    fn current(cx: &App) -> Self {
        let settings = super::current(cx);
        let mut history = settings.wallpaper_history;
        if let Some(source) = settings.wallpaper_source {
            remember(&mut history, &source);
        }
        Self {
            folder: settings.wallpaper_folder,
            history,
            background: settings
                .new_thread_composer_background
                .map(|background| background.path),
            effect: settings.new_thread_background_effect,
            light: cx
                .try_global::<crate::theme::Theme>()
                .is_some_and(|theme| matches!(theme.appearance, crate::theme::Appearance::Light)),
            data_dir: cx
                .try_global::<super::SettingsStore>()
                .map(|store| store.data_dir.clone())
                .unwrap_or_default(),
        }
    }
}

struct Candidate {
    source: PathBuf,
    color: Option<zuse_theme::Color>,
    file: super::PreparedBackgroundFile,
    artwork: crate::new_thread_background_effects::PreloadedArtwork,
}

impl Candidate {
    fn load(key: &QueueKey, history: &[PathBuf]) -> Result<Self, String> {
        let folder = key
            .folder
            .as_deref()
            .ok_or_else(|| "Choose a wallpaper folder in Appearance first.".to_string())?;
        let (source, staged, image) = choose(folder, history)?;
        let artwork = crate::new_thread_background_effects::PreloadedArtwork::load(
            staged.bytes(),
            &image,
            key.effect,
            key.light,
        );
        drop(image);
        let color = artwork.color();
        let file = super::prepare_background_file(staged, &key.data_dir)?;
        Ok(Self {
            source,
            color,
            file,
            artwork,
        })
    }
}

#[derive(Default)]
struct PreloadQueue {
    key: Option<QueueKey>,
    ready: VecDeque<Candidate>,
    generation: u64,
    loading: bool,
    error: Option<String>,
}
impl Global for PreloadQueue {}

/// Preloaded copies still queued when the app exits never run their `Drop`
/// cleanup. Before this process prepares any of its own, retire managed files
/// other than the active background so earlier sessions' copies don't pile up.
fn remove_orphaned_preloads(key: &QueueKey) {
    if key.data_dir.as_os_str().is_empty() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(key.data_dir.join(super::NEW_THREAD_BACKGROUND_DIR)) else {
        return;
    };
    // Compare names, not full paths, so a differently spelled data directory
    // can never make the active image look orphaned.
    let active = key
        .background
        .as_deref()
        .and_then(|path| Path::new(path).file_name().map(|name| name.to_owned()));
    for entry in entries.flatten() {
        let name = entry.file_name();
        let managed = name
            .to_str()
            .is_some_and(|name| name.starts_with("new-thread-background-"));
        if managed && active.as_deref() != Some(name.as_os_str()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn synchronize(cx: &mut App) {
    let key = QueueKey::current(cx);
    if cx.try_global::<PreloadQueue>().is_none() {
        remove_orphaned_preloads(&key);
        cx.set_global(PreloadQueue::default());
    }
    let queue = cx.global_mut::<PreloadQueue>();
    if queue.key.as_ref() != Some(&key) {
        queue.ready.clear();
        queue.generation = queue.generation.wrapping_add(1);
        queue.loading = false;
        queue.error = None;
        queue.key = Some(key);
    }
}

/// Called on render as well as after a switch: warms on launch and invalidates
/// when the folder, manual background, effect, or light/dark appearance changes.
pub fn preload(cx: &mut App) {
    synchronize(cx);
    let queue = cx.global_mut::<PreloadQueue>();
    let key = queue.key.as_ref().unwrap().clone();
    if key.folder.is_none()
        || queue.loading
        || queue.error.is_some()
        || queue.ready.len() >= LOOKAHEAD
    {
        return;
    }
    let mut history = key.history.clone();
    for candidate in &queue.ready {
        remember(&mut history, &candidate.source);
    }
    queue.loading = true;
    let generation = queue.generation;
    let worker = cx
        .background_executor()
        .spawn(async move { Candidate::load(&key, &history) });
    cx.spawn(async move |cx| {
        let result = worker.await;
        cx.update(|cx| {
            synchronize(cx);
            let queue = cx.global_mut::<PreloadQueue>();
            if queue.generation != generation {
                return;
            }
            queue.loading = false;
            match result {
                Ok(candidate) => queue.ready.push_back(candidate),
                Err(error) => queue.error = Some(error),
            }
            preload(cx);
        });
    })
    .detach();
}

fn take_ready(cx: &mut App) -> Option<Result<(), String>> {
    let candidate = cx.global_mut::<PreloadQueue>().ready.pop_front()?;
    let path = candidate.file.path().map(Path::to_path_buf);
    let result = super::commit_background(&candidate.source, candidate.file, candidate.color, cx);
    if result.is_ok() {
        // Seed the exact managed path the renderer reads. No file read, decode,
        // resize, or effect generation is needed on the next frame.
        if let Some(path) = path {
            candidate.artwork.install(&path);
        }
        let key = QueueKey::current(cx);
        cx.global_mut::<PreloadQueue>().key = Some(key);
        preload(cx);
    } else {
        cx.global_mut::<PreloadQueue>().key = None;
    }
    Some(result)
}

pub fn randomize(cx: &mut App) -> Task<Result<(), String>> {
    let op_gen = super::next_background_op_generation();
    synchronize(cx);
    // A user request retries a failed speculative preload (e.g. a folder that
    // has since been restored), but background rendering never spins on errors.
    cx.global_mut::<PreloadQueue>().error = None;
    preload(cx);
    let folder = super::current(cx).wallpaper_folder;
    let generation = cx.global::<PreloadQueue>().generation;
    if let Some(result) = take_ready(cx) {
        return cx.spawn(async move |_| result);
    }
    cx.spawn(async move |cx| {
        if folder.is_none() {
            return Err("Choose a wallpaper folder in Appearance first.".into());
        }
        loop {
            let result = cx.update(|cx| {
                if super::background_op_generation() != op_gen {
                    return Some(Ok(()));
                }
                if super::current(cx).wallpaper_folder != folder {
                    return Some(Ok(()));
                }
                preload(cx);
                if cx.global::<PreloadQueue>().generation != generation {
                    return Some(Ok(()));
                }
                take_ready(cx).or_else(|| cx.global::<PreloadQueue>().error.clone().map(Err))
            });
            if let Some(result) = result {
                return result;
            }
            // Only a cold/fully exhausted queue waits; warm shortcuts commit
            // synchronously above. Keep image work on the background executor.
            cx.background_executor()
                .timer(std::time::Duration::from_millis(16))
                .await;
        }
    })
}
