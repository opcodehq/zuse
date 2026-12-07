//! UI settings persisted to a small JSON file in the data dir — pane widths and
//! collapse flags (zuse persisted the same set in localStorage).
//!
//! Loaded once at boot and then owned by [`SettingsStore`], the only production
//! writer. Frequent geometry changes are debounced; durable choices flush
//! immediately through that same writer. Corrupt or missing files fall back to
//! defaults, and loaded values are clamped so a hand-edited file can't wedge the
//! layout.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Global, Task};
use serde::{Deserialize, Serialize};
use zuse_protocol::{AuthState, WorkspaceScope};

mod access_widgets;
pub mod accounts;
mod analytics;
pub mod appearance;
pub mod archived;
pub mod cloud_billing;
pub mod cloud_chat_computers;
mod command_labels;
pub mod composer;
pub mod computer_use;
pub mod defaults;
pub mod devices;
pub mod files;
pub mod harnesses;
pub mod keybindings;
mod managed_access;
pub mod notifications;
pub mod pairing;
pub mod plugins;
pub mod shortcuts;
pub(crate) mod skills;
mod theme_community;
pub mod thread_naming;
pub mod wallpaper;
pub mod wallpaper_colors;
pub mod widgets;
mod worktrees;

/// Sidebar panel dimensions shared with the browser workspace.
pub const SIDEBAR_MIN: f32 = zuse_viewport::workspace_style::SIDEBAR_MIN;
pub const SIDEBAR_MAX: f32 = zuse_viewport::workspace_style::SIDEBAR_MAX;
pub const SIDEBAR_DEFAULT: f32 = zuse_viewport::workspace_style::SIDEBAR_DEFAULT;

/// Independent file explorer width preference and drag bounds (px).
pub const FILES_PANEL_DEFAULT: f32 = 286.0;
pub const FILES_PANEL_MIN: f32 = 220.0;
pub const FILES_PANEL_MAX: f32 = 440.0;

/// Surface pane floor and default (px). Runtime sizing also reserves space
/// for the conversation and any docked file explorer.
pub const RIGHT_PANE_MIN: f32 = 360.0;
pub const RIGHT_PANE_DEFAULT: f32 = 520.0;
/// The Pull requests route's side pane defaults wider than the chat's: the
/// detail's Code tab needs room beside the board.
pub const PULL_REQUEST_PANE_DEFAULT: f32 = 640.0;
/// Minimum width retained for the conversation when the right pane is open.
pub const CHAT_PANEL_MIN: f32 = 300.0;

/// Terminal panel height bounds: 160px … 55% of the viewport (§1.10). The
/// viewport-relative cap applies at runtime; the absolute cap here only heals
/// hand-edited files.
pub const TERMINAL_MIN_HEIGHT: f32 = 160.0;
pub const TERMINAL_MAX_VH: f32 = 0.55;
pub const TERMINAL_ABS_MAX_HEIGHT: f32 = 2000.0;
pub const TERMINAL_DEFAULT_HEIGHT: f32 = 280.0;

/// Debounce for settings writes after a drag/toggle.
pub const SAVE_DEBOUNCE_MS: u64 = 400;

pub const FILES_AUTOSAVE_DELAY_DEFAULT_MS: u64 = 900;
/// Page magnifications offered for built-in browser tabs, in percent.
pub const BROWSER_ZOOM_LEVELS: [u16; 15] = [
    25, 33, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300,
];
pub const BROWSER_ZOOM_DEFAULT: u16 = 100;

/// Snap a stored or hand-edited zoom to the nearest offered level.
pub fn browser_zoom_level(percent: u16) -> u16 {
    BROWSER_ZOOM_LEVELS
        .into_iter()
        .min_by_key(|level| level.abs_diff(percent))
        .unwrap_or(BROWSER_ZOOM_DEFAULT)
}

/// The next offered zoom level above (`step > 0`) or below the given one.
pub fn browser_zoom_step(percent: u16, step: i8) -> u16 {
    let current = browser_zoom_level(percent);
    let index = BROWSER_ZOOM_LEVELS
        .iter()
        .position(|level| *level == current)
        .unwrap_or(0);
    let next = if step > 0 {
        (index + 1).min(BROWSER_ZOOM_LEVELS.len() - 1)
    } else {
        index.saturating_sub(1)
    };
    BROWSER_ZOOM_LEVELS[next]
}
pub const FILES_AUTOSAVE_DELAY_MIN_MS: u64 = 100;
pub const FILES_AUTOSAVE_DELAY_MAX_MS: u64 = 10_000;

const FILE_NAME: &str = "ui-settings.json";
const NEW_THREAD_BACKGROUND_DIR: &str = "new-thread-backgrounds";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewThreadComposerBackground {
    /// Managed copy inside Zuse's device-local data directory.
    pub path: String,
    /// Original file name shown in Appearance settings.
    pub name: String,
    /// Viewport-relative framing, kept with the image it belongs to.
    #[serde(default)]
    pub adjustment: NewThreadBackgroundAdjustment,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NewThreadBackgroundAdjustment {
    /// Normalized horizontal alignment of the overflowing image: 0 left, 1 right.
    pub focal_x: f32,
    /// Normalized vertical alignment of the overflowing image: 0 top, 1 bottom.
    pub focal_y: f32,
    /// Multiplier applied after the image has been scaled to cover the viewport.
    pub zoom: f32,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_crop"
    )]
    pub crop: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "is_zero_rotation")]
    pub quarter_turns: u8,
}

fn deserialize_crop<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<[f32; 4]>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok().flatten())
}

fn is_zero_rotation(turns: &u8) -> bool {
    *turns == 0
}

impl NewThreadBackgroundAdjustment {
    pub const MIN_ZOOM: f32 = 1.0;
    pub const MAX_ZOOM: f32 = 4.0;

    pub fn normalized(mut self) -> Self {
        let defaults = Self::default();
        self.focal_x = clamp_or(self.focal_x, 0.0, 1.0, defaults.focal_x);
        self.focal_y = clamp_or(self.focal_y, 0.0, 1.0, defaults.focal_y);
        self.zoom = clamp_or(self.zoom, Self::MIN_ZOOM, Self::MAX_ZOOM, defaults.zoom);
        self.crop = self.crop.and_then(|[left, top, width, height]| {
            (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0).then(|| {
                let width = width.clamp(0.005, 1.0);
                let height = height.clamp(0.005, 1.0);
                [
                    clamp_or(left, 0.0, 1.0 - width, 0.0),
                    clamp_or(top, 0.0, 1.0 - height, 0.0),
                    width,
                    height,
                ]
            })
        });
        self.quarter_turns %= 4;
        self
    }
}

impl Default for NewThreadBackgroundAdjustment {
    fn default() -> Self {
        Self {
            focal_x: 0.5,
            focal_y: 0.5,
            zoom: 1.0,
            crop: None,
            quarter_turns: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WallpaperLook {
    pub brightness: u8,
    pub blur: u8,
    pub opacity: u8,
    pub bottom_fade: u8,
    pub soft_edge: u8,
    pub input_opacity: u8,
}

impl Default for WallpaperLook {
    fn default() -> Self {
        Self {
            brightness: 100,
            blur: 0,
            opacity: 100,
            bottom_fade: 65,
            soft_edge: 16,
            input_opacity: 100,
        }
    }
}

impl WallpaperLook {
    fn normalized(self) -> Self {
        Self {
            brightness: self.brightness.clamp(50, 150),
            blur: self.blur.min(20),
            opacity: self.opacity.min(100),
            bottom_fade: self.bottom_fade.min(100),
            soft_edge: self.soft_edge.min(35),
            input_opacity: self.input_opacity.clamp(65, 100),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NewThreadBackgroundEffect {
    #[default]
    None,
    /// Retired ASCII and Halftone selections load as the closest remaining
    /// stylized treatment.
    #[serde(alias = "ascii", alias = "halftone")]
    Dither,
    Grain,
    Vignette,
    Scanlines,
}

impl NewThreadBackgroundEffect {
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Dither,
        Self::Grain,
        Self::Vignette,
        Self::Scanlines,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Dither => "Dither",
            Self::Grain => "Grain",
            Self::Vignette => "Vignette",
            Self::Scanlines => "Scanlines",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::None => "Shows the original artwork.",
            Self::Dither => "Rebuilds the artwork with a dithered color palette.",
            Self::Grain => "Adds a fine, static texture to the image.",
            Self::Vignette => "Softens the edges around the center of the image.",
            Self::Scanlines => "Adds a pronounced horizontal display-line texture.",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffColors {
    #[default]
    RedGreen,
    BlueOrange,
}

impl DiffColors {
    pub(crate) const ALL: [Self; 2] = [Self::RedGreen, Self::BlueOrange];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::RedGreen => "Red/green",
            Self::BlueOrange => "Blue/orange",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GitHistoryColumns {
    pub author: bool,
    pub date: bool,
    pub sha: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitHistoryColumn {
    Author,
    Date,
    Sha,
}

/// Stable order for the optional Git History columns. Hidden columns remain in
/// the sequence so showing one again restores the position chosen by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GitHistoryColumnOrder(pub Vec<GitHistoryColumn>);

impl GitHistoryColumnOrder {
    pub fn normalized(mut self) -> Self {
        let mut columns = Vec::with_capacity(3);
        for column in self.0.drain(..) {
            if !columns.contains(&column) {
                columns.push(column);
            }
        }
        for column in [
            GitHistoryColumn::Author,
            GitHistoryColumn::Date,
            GitHistoryColumn::Sha,
        ] {
            if !columns.contains(&column) {
                columns.push(column);
            }
        }
        Self(columns)
    }
}

impl Default for GitHistoryColumnOrder {
    fn default() -> Self {
        Self(vec![
            GitHistoryColumn::Author,
            GitHistoryColumn::Date,
            GitHistoryColumn::Sha,
        ])
    }
}

/// Persisted widths for the fixed Git History data columns. The commit column
/// remains elastic and occupies the space left after these columns and the
/// topology graph, so resizing its first divider adjusts the adjacent column.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GitHistoryColumnWidths {
    pub author: f32,
    pub date: f32,
    pub sha: f32,
}

impl GitHistoryColumnWidths {
    pub const AUTHOR_MIN: f32 = 44.0;
    pub const AUTHOR_MAX: f32 = 220.0;
    pub const DATE_MIN: f32 = 68.0;
    pub const DATE_MAX: f32 = 180.0;
    pub const SHA_MIN: f32 = 58.0;
    pub const SHA_MAX: f32 = 140.0;

    pub fn clamped(mut self) -> Self {
        let defaults = Self::default();
        self.author = clamp_or(
            self.author,
            Self::AUTHOR_MIN,
            Self::AUTHOR_MAX,
            defaults.author,
        );
        self.date = clamp_or(self.date, Self::DATE_MIN, Self::DATE_MAX, defaults.date);
        self.sha = clamp_or(self.sha, Self::SHA_MIN, Self::SHA_MAX, defaults.sha);
        self
    }
}

impl Default for GitHistoryColumnWidths {
    fn default() -> Self {
        Self {
            author: 88.0,
            date: 88.0,
            sha: 74.0,
        }
    }
}

pub const TRANSCRIPT_WIDTH_MIN: f32 = 560.0;
pub const TRANSCRIPT_WIDTH_MAX: f32 = 1200.0;
pub const TRANSCRIPT_WIDTH_DEFAULT: f32 = 736.0;
pub const TRANSCRIPT_WIDTH_STEP: f32 = 16.0;

pub fn normalize_transcript_width(width: f32) -> f32 {
    let width = clamp_or(
        width,
        TRANSCRIPT_WIDTH_MIN,
        TRANSCRIPT_WIDTH_MAX,
        TRANSCRIPT_WIDTH_DEFAULT,
    );
    TRANSCRIPT_WIDTH_MIN
        + ((width - TRANSCRIPT_WIDTH_MIN) / TRANSCRIPT_WIDTH_STEP).round() * TRANSCRIPT_WIDTH_STEP
}

pub fn transcript_width(cx: &App) -> f32 {
    cx.try_global::<SettingsStore>()
        .map(|store| store.current.transcript_width)
        .unwrap_or(TRANSCRIPT_WIDTH_DEFAULT)
}

pub fn set_transcript_width(width: f32, cx: &mut App) {
    if update(SavePolicy::Debounced, cx, |settings| {
        settings.transcript_width = normalize_transcript_width(width);
    }) {
        cx.refresh_windows();
    }
}

/// Whether a settings mutation should wait for the normal coalescing window or
/// reach disk before returning to the event loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavePolicy {
    Debounced,
    Immediate,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestDestination {
    #[default]
    Native,
    External,
}

impl PullRequestDestination {
    pub const ALL: [Self; 2] = [Self::Native, Self::External];
    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Pull request view",
            Self::External => "Default browser",
        }
    }
}

/// The sole in-process owner and writer of `ui-settings.json`.
///
/// Mutations land in `current` before any timer starts. Replacing a pending
/// task cancels its stale snapshot, and immediate mutations cancel the timer
/// before flushing synchronously.
pub struct SettingsStore {
    current: UiSettings,
    data_dir: PathBuf,
    revision: u64,
    saved_revision: u64,
    /// In-process invalidation token for transcript code-fence layout. Unlike
    /// the persisted revision, this advances only when the global Fit choice
    /// changes, including a change back to its previous value.
    code_fences_generation: u64,
    save_task: Option<Task<()>>,
}

impl Global for SettingsStore {}

impl SettingsStore {
    fn snapshot(&self) -> (UiSettings, u64) {
        (self.current.clone(), self.revision)
    }

    fn mark_saved(&mut self, revision: u64) -> bool {
        self.saved_revision = self.saved_revision.max(revision);
        self.saved_revision == self.revision
    }

    fn update_current(&mut self, mutate: impl FnOnce(&mut UiSettings)) -> bool {
        let before = self.current.clone();
        mutate(&mut self.current);
        self.current = self.current.clone().clamped();
        if self.current == before {
            return false;
        }
        if self.current.code_fences_fit_content != before.code_fences_fit_content {
            self.code_fences_generation = self.code_fences_generation.wrapping_add(1);
        }
        self.revision = self.revision.wrapping_add(1);
        true
    }
}

pub fn init(settings: UiSettings, data_dir: impl Into<PathBuf>, cx: &mut App) {
    let data_dir = data_dir.into();
    crate::localization::init(settings.language, cx);
    crate::dictation::init(data_dir.clone(), cx);
    cx.set_global(SettingsStore {
        current: settings,
        data_dir: data_dir.into(),
        revision: 0,
        saved_revision: 0,
        code_fences_generation: 0,
        save_task: None,
    });
}

/// Latest settings, including mutations still inside the debounce window.
pub fn current(cx: &App) -> UiSettings {
    cx.try_global::<SettingsStore>()
        .map(|store| store.current.clone())
        .unwrap_or_default()
}

pub(crate) fn cloud_desktop_enabled(cx: &App) -> bool {
    zuse_viewport::cloud_gate::enabled()
        && cx
            .try_global::<SettingsStore>()
            .is_some_and(|store| store.current.cloud_desktop_enabled)
}

pub(crate) fn split_diffs(cx: &App) -> bool {
    cx.try_global::<SettingsStore>()
        .is_some_and(|store| store.current.diff_split)
}

pub(crate) fn diff_colors(cx: &App) -> DiffColors {
    cx.try_global::<SettingsStore>()
        .map_or_else(DiffColors::default, |store| store.current.diff_colors)
}

pub fn default_model(cx: &App) -> Option<&zuse_protocol::presentation::DefaultModelSelection> {
    cx.try_global::<SettingsStore>()
        .and_then(|store| store.current.default_model.as_ref())
}
pub fn default_permission_mode(cx: &App) -> zuse_protocol::presentation::PermissionMode {
    cx.try_global::<SettingsStore>()
        .map(|store| store.current.default_permission_mode)
        .unwrap_or_default()
}

/// Read the picker preference without cloning the full settings for each model row.
pub fn direct_steer_enabled(cx: &App) -> bool {
    cx.try_global::<SettingsStore>()
        .is_some_and(|store| store.current.direct_steer_enabled)
}

/// Whether the runner game plays above the composer while an agent works.
/// On by default, including before a settings store is installed.
pub fn runner_game_enabled(cx: &App) -> bool {
    cx.try_global::<SettingsStore>()
        .map(|store| store.current.runner_game_enabled)
        .unwrap_or(true)
}

pub fn quit_gesture(cx: &App) -> QuitGesture {
    cx.try_global::<SettingsStore>()
        .map(|store| store.current.quit_gesture)
        .unwrap_or_default()
}

pub fn compact_model_picker(cx: &App) -> bool {
    cx.try_global::<SettingsStore>()
        .is_some_and(|store| store.current.compact_model_picker)
}

/// Copy a selected image into Zuse's device-local data directory and make it
/// the new-thread canvas background. A unique file name avoids stale image
/// caches when the background is replaced.
pub fn install_new_thread_composer_background(source: &Path, cx: &mut App) -> Result<(), String> {
    let staged = crate::attachments::stage_file_verbatim(source)?;
    // Do not persist the candidate or retire the old managed file until the
    // renderer's decoder has accepted the exact bytes we are about to save.
    let image = crate::new_thread_background_image::decode(staged.bytes()).map_err(|_| {
        "This background image is unsupported or damaged. Choose a valid image such as PNG, JPEG, or GIF.".to_string()
    })?;
    let proxy = image.thumbnail(64, 64).to_rgba8();
    let color = wallpaper_colors::extract(proxy.pixels().map(|pixel| pixel.0));
    install_staged_background(source, staged, color, cx)
}

fn install_staged_background(
    source: &Path,
    staged: crate::attachments::StagedAttachment,
    color: Option<zuse_theme::Color>,
    cx: &mut App,
) -> Result<(), String> {
    let data_dir = cx
        .try_global::<SettingsStore>()
        .map(|store| store.data_dir.clone())
        .ok_or_else(|| "Unable to save the image. Restart Zuse and try again.".to_string())?;
    let prepared = prepare_background_file(staged, &data_dir)?;
    commit_background(source, prepared, color, cx)
}

/// Owns a prewritten managed file until it is committed; dropped queue entries
/// and failed commits clean up their files without touching the active image.
pub(super) struct PreparedBackgroundFile(Option<NewThreadComposerBackground>);

impl PreparedBackgroundFile {
    fn path(&self) -> &Path {
        Path::new(&self.0.as_ref().unwrap().path)
    }
}

impl Drop for PreparedBackgroundFile {
    fn drop(&mut self) {
        if let Some(background) = &self.0 {
            let _ = std::fs::remove_file(&background.path);
        }
    }
}

fn prepare_background_file(
    staged: crate::attachments::StagedAttachment,
    data_dir: &Path,
) -> Result<PreparedBackgroundFile, String> {
    let backgrounds_dir = data_dir.join(NEW_THREAD_BACKGROUND_DIR);
    std::fs::create_dir_all(&backgrounds_dir).map_err(|_| {
        "Unable to save the image. Check folder permissions and try again.".to_string()
    })?;

    let extension = Path::new(&staged.name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("png");
    let destination = backgrounds_dir.join(format!(
        "new-thread-background-{}.{}",
        uuid::Uuid::new_v4(),
        extension
    ));
    let temporary = destination.with_extension(format!("{extension}.tmp"));
    if std::fs::write(&temporary, staged.bytes())
        .and_then(|_| std::fs::rename(&temporary, &destination))
        .is_err()
    {
        let _ = std::fs::remove_file(&temporary);
        return Err(
            "Unable to save the image. Check folder permissions and try again.".to_string(),
        );
    }

    let replacement = NewThreadComposerBackground {
        path: destination.to_string_lossy().into_owned(),
        name: staged.name,
        adjustment: NewThreadBackgroundAdjustment::default(),
    };
    Ok(PreparedBackgroundFile(Some(replacement)))
}

fn commit_background(
    source: &Path,
    mut prepared: PreparedBackgroundFile,
    color: Option<zuse_theme::Color>,
    cx: &mut App,
) -> Result<(), String> {
    let data_dir = cx
        .try_global::<SettingsStore>()
        .map(|store| store.data_dir.clone())
        .ok_or_else(|| "Unable to save the image. Restart Zuse and try again.".to_string())?;
    let backgrounds_dir = data_dir.join(NEW_THREAD_BACKGROUND_DIR);
    let replacement = prepared.0.as_ref().unwrap().clone();
    let mut next = current(cx);
    if let Some(previous) = &next.wallpaper_source {
        wallpaper::remember(&mut next.wallpaper_history, previous);
    }
    wallpaper::remember(&mut next.wallpaper_history, source);
    next.wallpaper_source = Some(source.to_path_buf());
    next.wallpaper_color = color;
    let previous = next
        .new_thread_composer_background
        .replace(replacement.clone());
    // Persist the pointer before retiring the old file. `update(Immediate)`
    // updates memory first and only logs an I/O failure; for a file-backed
    // setting that order can leave disk pointing at an image we just deleted.
    if next.save(&data_dir).is_err() {
        return Err(
            "Unable to save the image. Check folder permissions and try again.".to_string(),
        );
    }
    prepared.0.take();
    replace(next, SavePolicy::Immediate, cx);
    remove_managed_new_thread_background(previous.as_ref(), &backgrounds_dir);
    if current(cx).wallpaper_theme_colors {
        crate::appearance::apply(cx);
    }
    cx.refresh_windows();
    Ok(())
}

pub fn remove_new_thread_composer_background(cx: &mut App) -> Result<(), String> {
    let data_dir = cx
        .try_global::<SettingsStore>()
        .map(|store| store.data_dir.clone())
        .ok_or_else(|| "Unable to remove the image. Restart Zuse and try again.".to_string())?;
    let mut next = current(cx);
    let previous = next.new_thread_composer_background.take();
    next.wallpaper_source = None;
    next.wallpaper_color = None;
    if previous.is_none() {
        return Ok(());
    }
    if next.save(&data_dir).is_err() {
        return Err(
            "Unable to remove the image. Check folder permissions and try again.".to_string(),
        );
    }
    replace(next, SavePolicy::Immediate, cx);
    remove_managed_new_thread_background(
        previous.as_ref(),
        &data_dir.join(NEW_THREAD_BACKGROUND_DIR),
    );
    if current(cx).wallpaper_theme_colors {
        crate::appearance::apply(cx);
    }
    cx.refresh_windows();
    Ok(())
}

pub fn set_new_thread_background_effect(effect: NewThreadBackgroundEffect, cx: &mut App) {
    if update(SavePolicy::Immediate, cx, |settings| {
        settings.new_thread_background_effect = effect;
    }) {
        cx.refresh_windows();
    }
}

pub(crate) fn set_wallpaper_look(look: WallpaperLook, cx: &mut App) {
    if update(SavePolicy::Debounced, cx, |settings| {
        settings.wallpaper_look = look.normalized()
    }) {
        cx.refresh_windows();
    }
}

pub(crate) fn wallpaper_input_opacity(cx: &App) -> Option<u8> {
    let settings = &cx.try_global::<SettingsStore>()?.current;
    let look = settings.wallpaper_look;
    // See-through only pays off with artwork actually painted behind it: a
    // decoded image (effect changes keep showing it), not merely a file.
    let painted = look.opacity > 0
        && settings
            .new_thread_composer_background
            .as_ref()
            .is_some_and(|background| {
                crate::new_thread_background_effects::artwork_ready(Path::new(&background.path))
            });
    painted.then_some(look.input_opacity)
}

pub fn set_new_thread_background_adjustment(
    adjustment: NewThreadBackgroundAdjustment,
    cx: &mut App,
) {
    if update(SavePolicy::Immediate, cx, |settings| {
        if let Some(background) = settings.new_thread_composer_background.as_mut() {
            background.adjustment = adjustment.normalized();
        }
    }) {
        cx.refresh_windows();
    }
}

fn remove_managed_new_thread_background(
    background: Option<&NewThreadComposerBackground>,
    backgrounds_dir: &Path,
) {
    let Some(background) = background else {
        return;
    };
    let path = Path::new(&background.path);
    // Never delete an arbitrary legacy or hand-edited path. Only files copied
    // directly into the directory owned by this setting are disposable.
    if path.parent() == Some(backgrounds_dir) {
        let _ = std::fs::remove_file(path);
    }
}

/// Monotonic id of the global code-fence layout choice. Every transcript
/// compares this during render so inactive subagent tabs can observe all mode
/// transitions when they next become visible.
pub fn code_fences_generation(cx: &App) -> u64 {
    cx.try_global::<SettingsStore>()
        .map(|store| store.code_fences_generation)
        .unwrap_or_default()
}

/// Compact transcript mode: each turn's work folds into one collapsed
/// accordion, leaving only the reply text. Transcripts poll this during
/// render and rebuild their row split on a flip — cheap by design (a bool
/// field read, not a `current()` clone).
pub fn transcript_compact_mode(cx: &App) -> bool {
    cx.try_global::<SettingsStore>()
        .map(|store| store.current.transcript_compact_mode)
        .unwrap_or_default()
}

pub fn set_transcript_compact_mode(enabled: bool, cx: &mut App) {
    if update(SavePolicy::Immediate, cx, |settings| {
        settings.transcript_compact_mode = enabled;
    }) {
        cx.refresh_windows();
    }
}

/// How many cloud workspaces remember their last-known agent.
pub const CLOUD_WORKSPACE_AGENTS_CAPACITY: usize = 64;

/// One cloud workspace's last-known agent. The agent is kept as its wire id
/// so a build that no longer knows it still loads the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudWorkspaceAgent {
    pub workspace_id: String,
    pub agent: String,
}

/// The agent `workspace` last ran, as remembered on this device.
pub fn remembered_cloud_agent(workspace: &str, cx: &App) -> Option<zuse_protocol::HarnessId> {
    let store = cx.try_global::<SettingsStore>()?;
    remembered_agent_in(&store.current.cloud_workspace_agents, workspace)
}

fn remembered_agent_in(
    entries: &[CloudWorkspaceAgent],
    workspace: &str,
) -> Option<zuse_protocol::HarnessId> {
    let entry = entries
        .iter()
        .find(|entry| entry.workspace_id == workspace)?;
    zuse_protocol::HarnessId::try_from(entry.agent.clone()).ok()
}

/// Record `agent` as the one `workspace` runs. Most recent last; the oldest
/// entries fall off past the capacity.
pub fn remember_cloud_agent(workspace: &str, agent: zuse_protocol::HarnessId, cx: &mut App) {
    if workspace.is_empty() {
        return;
    }
    let agent = String::from(agent);
    let current = cx
        .try_global::<SettingsStore>()
        .map(|store| store.current.cloud_workspace_agents.last().cloned());
    let Some(last) = current else { return };
    if last.is_some_and(|last| last.workspace_id == workspace && last.agent == agent) {
        return;
    }
    update(SavePolicy::Debounced, cx, |settings| {
        remember_agent_in(&mut settings.cloud_workspace_agents, workspace, agent);
    });
}

fn remember_agent_in(entries: &mut Vec<CloudWorkspaceAgent>, workspace: &str, agent: String) {
    entries.retain(|entry| entry.workspace_id != workspace);
    entries.push(CloudWorkspaceAgent {
        workspace_id: workspace.to_owned(),
        agent,
    });
    let excess = entries
        .len()
        .saturating_sub(CLOUD_WORKSPACE_AGENTS_CAPACITY);
    entries.drain(..excess);
}

pub fn update(policy: SavePolicy, cx: &mut App, mutate: impl FnOnce(&mut UiSettings)) -> bool {
    if !cx.has_global::<SettingsStore>() {
        return false;
    }
    let before = current(cx);
    if !cx.global_mut::<SettingsStore>().update_current(mutate) {
        return false;
    }
    schedule(policy, cx);
    crate::desktop_analytics::preferences_changed(&before, &current(cx), cx);
    true
}

pub fn replace(settings: UiSettings, policy: SavePolicy, cx: &mut App) -> bool {
    update(policy, cx, |current| *current = settings)
}

fn schedule(policy: SavePolicy, cx: &mut App) {
    let old_task = cx.global_mut::<SettingsStore>().save_task.take();
    drop(old_task);

    match policy {
        SavePolicy::Immediate => flush(cx),
        SavePolicy::Debounced => {
            let task = cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(SAVE_DEBOUNCE_MS))
                    .await;
                cx.update(flush_latest);
            });
            cx.global_mut::<SettingsStore>().save_task = Some(task);
        }
    }
}

impl Default for GitHistoryColumns {
    fn default() -> Self {
        Self {
            author: true,
            date: true,
            sha: true,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitHistoryAuthorDisplay {
    #[default]
    Avatar,
    Name,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComposerSendBehavior {
    #[default]
    Enter,
    ModEnter,
}

/// What ⌘Q takes to quit. Anything but a single press guards against a stray
/// tap; the Quit menu item always quits at once.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuitGesture {
    #[default]
    Press,
    DoublePress,
    Hold,
}

/// Persist the latest revision. Safe to call at shutdown.
pub fn flush(cx: &mut App) {
    if !cx.has_global::<SettingsStore>() {
        return;
    }
    let pending = cx.global_mut::<SettingsStore>().save_task.take();
    drop(pending);
    flush_latest(cx);
}

fn flush_latest(cx: &mut App) {
    let Some(store) = cx.try_global::<SettingsStore>() else {
        return;
    };
    if store.saved_revision == store.revision {
        return;
    }
    let (settings, revision) = store.snapshot();
    let data_dir = store.data_dir.clone();
    match settings.save(&data_dir) {
        Ok(()) => {
            let current = cx.global_mut::<SettingsStore>().mark_saved(revision);
            debug_assert!(current, "foreground settings write cannot be overtaken");
        }
        Err(err) => tracing::warn!(error = %err, revision, "failed to persist ui settings"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SidebarOrganization {
    ByProject,
    ByDevice,
    #[default]
    InOneList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SidebarSort {
    #[default]
    LastUpdated,
    Created,
}

/// How chats under a project heading draw in the Projects view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SidebarDensity {
    /// One-line rows.
    Compact,
    /// Two-line cards: title and age, then the branch.
    #[default]
    Detailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGeometry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_uuid: Option<uuid::Uuid>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl WindowGeometry {
    pub fn is_valid(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .into_iter()
            .all(f32::is_finite)
            && self.width > 0.0
            && self.height > 0.0
    }

    pub fn from_bounds(bounds: gpui::Bounds<gpui::Pixels>) -> Self {
        Self {
            display_uuid: None,
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        }
    }

    pub fn restore(self, displays: &[Self], primary: usize) -> Option<(usize, Self)> {
        if !self.is_valid() {
            return None;
        }
        let matched = self.display_uuid.and_then(|uuid| {
            displays
                .iter()
                .position(|display| display.is_valid() && display.display_uuid == Some(uuid))
        });
        let index = matched
            .or_else(|| {
                displays
                    .get(primary)
                    .filter(|display| display.is_valid())
                    .map(|_| primary)
            })
            .or_else(|| displays.iter().position(|display| display.is_valid()))?;
        let display = displays[index];
        let mut geometry = self.fit(display);
        if self.display_uuid.is_some() && matched.is_none() {
            geometry.x = display.x + (display.width - geometry.width) / 2.0;
            geometry.y = display.y + (display.height - geometry.height) / 2.0;
        }
        geometry.display_uuid = display.display_uuid;
        Some((index, geometry))
    }

    pub fn fit(self, display: Self) -> Self {
        let width = self.width.max(900.0).min(display.width);
        let height = self.height.max(600.0).min(display.height);
        Self {
            display_uuid: self.display_uuid,
            x: self.x.clamp(display.x, display.x + display.width - width),
            y: self.y.clamp(display.y, display.y + display.height - height),
            width,
            height,
        }
    }

    pub fn bounds(self) -> gpui::Bounds<gpui::Pixels> {
        gpui::Bounds::new(
            gpui::point(gpui::px(self.x), gpui::px(self.y)),
            gpui::size(gpui::px(self.width), gpui::px(self.height)),
        )
    }
}

/// Trigger preferences belong to each harness, not the currently selected model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillCompletionSettings {
    pub dollar: bool,
    pub separate_from_slash: bool,
    /// Show the provider's own `/` commands in the composer. Settings saved
    /// before this preference existed keep the behavior they had: visible.
    #[serde(default = "yes")]
    pub provider_commands: bool,
}

/// Serde default for [`SkillCompletionSettings::provider_commands`].
fn yes() -> bool {
    true
}

impl SkillCompletionSettings {
    /// Every harness defaults to `$` skills kept out of the `/` menu; an
    /// explicit per-harness choice (or the legacy slash-menu flag) wins.
    pub fn for_harness(_harness: zuse_protocol::HarnessId) -> Self {
        Self {
            dollar: true,
            separate_from_slash: true,
            provider_commands: true,
        }
    }
}

pub const SKILL_COMPLETION_HARNESSES: [(zuse_protocol::HarnessId, &str); 11] = [
    (zuse_protocol::HarnessId::Antigravity, "Antigravity"),
    (zuse_protocol::HarnessId::ClaudeCode, "Claude Code"),
    (zuse_protocol::HarnessId::Codex, "Codex"),
    (zuse_protocol::HarnessId::Cursor, "Cursor"),
    (zuse_protocol::HarnessId::Devin, "Devin"),
    (zuse_protocol::HarnessId::Grok, "Grok"),
    (zuse_protocol::HarnessId::Hermes, "Hermes"),
    (zuse_protocol::HarnessId::Pi, "Pi"),
    (zuse_protocol::HarnessId::OhMyPi, "Oh My Pi"),
    (zuse_protocol::HarnessId::Muse, "Muse Code"),
    (zuse_protocol::HarnessId::Opencode, "OpenCode"),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiSettings {
    pub language: zuse_i18n::LanguagePreference,
    pub desktop_import_dismissed: bool,
    /// The one-time "Reconnect your plugins" list was dismissed.
    pub plugins_moved_dismissed: bool,
    pub desktop_import_pending: Option<serde_json::Value>,
    pub desktop_import_applied: Vec<String>,
    /// First-run onboarding finished, was skipped, or wasn't needed because
    /// this workspace already had chats.
    pub onboarding_completed: bool,
    pub display_name: String,
    pub dictation_enabled: bool,
    /// Dictation microphone as a `zuse_voice::InputDevice` id; `None`
    /// follows the system default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dictation_input: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_geometry: Option<WindowGeometry>,
    /// Submit using Enter or the platform modifier plus Enter.
    pub composer_send_behavior: ComposerSendBehavior,
    pub quit_gesture: QuitGesture,
    pub default_model: Option<zuse_protocol::presentation::DefaultModelSelection>,
    pub claude_proxy_adopted: bool,
    pub default_permission_mode: zuse_protocol::presentation::PermissionMode,
    /// Legacy global opt-in; per-harness preferences take precedence.
    pub skills_in_slash_menu: bool,
    pub skill_completion_by_harness:
        std::collections::HashMap<zuse_protocol::HarnessId, SkillCompletionSettings>,
    /// Open model selection with an effort slider and a separate model list.
    pub compact_model_picker: bool,
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    /// Legacy: the grouped-by-project toggle predates spaces (which group by
    /// folder inherently). Kept for file compatibility; no longer read.
    pub sidebar_grouped: bool,
    /// How active sessions are partitioned in the sidebar.
    pub sidebar_organization: SidebarOrganization,
    /// Timestamp used to order active sessions (newest first).
    pub sidebar_sort: SidebarSort,
    /// Optional harness branding and repository metadata shown below each
    /// session title.
    pub sidebar_show_project_label: bool,
    pub sidebar_compact: bool,
    /// Row density under project headings in the Projects view.
    pub sidebar_project_density: SidebarDensity,
    pub sidebar_show_project_icon: bool,
    pub sidebar_show_harness: bool,
    pub sidebar_show_branch: bool,
    pub sidebar_show_pull_request: bool,
    /// The project filter row at the top of the sidebar.
    pub sidebar_show_project_filter: bool,
    /// The Archived accordion below the active session list.
    pub sidebar_show_archived: bool,
    /// Standard (projects, devices or one list) or the unified Activity
    /// list. Device-local; switching leaves every Standard option alone.
    pub sidebar_layout: zuse_protocol::activity::SidebarLayout,
    /// Activity shelves the user collapsed, by
    /// [`zuse_protocol::activity::ActivityShelf::key`]. Every lower shelf
    /// starts collapsed.
    pub sidebar_collapsed_shelves: Vec<String>,
    /// Show running conversations on their own Activity shelf.
    pub sidebar_show_working: bool,
    /// The sidebar's "Star on GitHub" banner was dismissed (its close button
    /// or following the link). Device-local; never shown again once set.
    pub github_star_banner_dismissed: bool,
    /// The newest release whose "What's new" notes were dismissed. The
    /// sidebar card returns when the running version's notes are unseen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub whats_new_seen_version: Option<String>,
    /// The last selected space — restored on boot when the row still exists;
    /// also the new-tab default when the sidebar filter is "All".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_space_id: Option<String>,
    /// Last successfully launched Action per project in this viewport.
    #[serde(skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub last_project_action_by_space_id: std::collections::HashMap<String, String>,
    /// Open session tabs in visual order (drag-reorder edits in place).
    /// Device-local: a tab is a local viewport onto the synced session list —
    /// closing one never archives the session. Ids of archived/deleted chats
    /// are pruned against the doc ([`Shell::sync_open_tabs`]). `None` = file
    /// written by a pre-tabs build; seeded once from the last space's sessions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_tabs: Option<Vec<String>>,
    /// Sidebar session filter: a space id, or `None` for "All spaces".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_filter: Option<String>,
    /// Custom sidebar organization, isolated between account profiles on this device.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub sidebar_sections_by_profile: HashMap<String, Vec<SidebarSection>>,
    /// Device-local pins for local profiles; synced profiles use registry pins.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub sidebar_pinned_session_ids_by_profile: HashMap<String, Vec<String>>,
    /// Legacy: per-space tab order, from when tabs were the selected space's
    /// non-archived sessions. Kept for file compatibility; no longer read.
    #[serde(skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub tab_order: std::collections::HashMap<String, Vec<String>>,
    /// Legacy: manual sidebar space order, from when spaces were a sidebar
    /// list. Kept for file compatibility; no longer read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub space_order: Vec<String>,
    /// Master switch for session notification chimes. `ZUSE_DISABLE_SOUND`
    /// overrides every per-event preference below.
    pub sound_enabled: bool,
    /// Chime when an agent run completes successfully.
    pub sound_completion_enabled: bool,
    pub completion_sound_preset: zuse_protocol::completion_sound::CompletionSoundPreset,
    /// Chime when an agent is waiting for user input.
    pub sound_input_enabled: bool,
    /// Chime when a run fails or the durable connection state degrades.
    pub sound_attention_enabled: bool,
    /// Desktop banner notifications on the same transitions.
    /// `ZUSE_DISABLE_NOTIFICATIONS` overrides.
    pub notifications_enabled: bool,
    /// Suppress the banner while a Zuse window is focused (the chime covers
    /// the foreground case).
    pub notifications_background_only: bool,
    pub files_panel_width: f32,
    /// Desktop banners for newly discovered agent CLI releases. In-app chips
    /// remain enabled independently of this preference.
    pub agent_update_notifications: bool,
    #[serde(default)]
    pub cloud_desktop_enabled: bool,
    pub right_pane_width: f32,
    /// Width of the pull request pane beside the board.
    pub pull_request_pane_width: f32,
    /// Legacy: panel *open* flags are session-scoped in-memory state now
    /// (`shell::SessionPanels`, zuse `sessionPanels` parity). Kept for file
    /// compatibility; no longer read or written by the shell.
    pub right_pane_open: bool,
    pub terminal_height: f32,
    /// Legacy — see [`Self::right_pane_open`].
    pub terminal_open: bool,
    /// Customizable shortcut combos (feature-inventory §1.4).
    pub keymap: KeymapConfig,
    /// macOS viewer-side Appshot capture. Device-local because the shortcut
    /// and TCC permissions belong to this desktop.
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), serde(skip))]
    pub appshots_enabled: bool,
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), serde(skip))]
    pub appshot_sound_enabled: bool,
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), serde(skip))]
    pub appshot_destination: crate::appshots::AppshotDestination,
    /// Whether bare Escape stops the active agent after contextual consumers
    /// decline it. Device-local and opt-in.
    pub escape_stops_active_agent: bool,
    /// Enter steers a running agent instead of queueing the message behind
    /// its turn. The queue shortcut (Alt+Enter) always queues. Opt-in.
    pub direct_steer_enabled: bool,
    /// Drafts set aside with Ctrl+S, newest first (at most 20). Kept on this
    /// device across restarts.
    pub prompt_stash: Vec<crate::composer::StashedPrompt>,
    /// The Settings section last viewed. ⌘, / Ctrl+,, the footer gear and the
    /// palette reopen it; links naming a section replace it. Files without
    /// it, or with a name this build does not know, open on General.
    pub settings_section: crate::shell::SettingsSection,
    /// Light/dark preference. Defaults to following the OS.
    pub appearance: crate::appearance::AppearanceMode,
    /// Browser page color scheme; System follows the Zuse interface.
    pub browser_appearance: crate::appearance::AppearanceMode,
    /// Page magnification for built-in browser tabs, in percent.
    pub browser_zoom: u16,
    /// Optional columns shown in every Git History pane.
    pub git_history_columns: GitHistoryColumns,
    /// User-adjusted widths for the resizable Git History columns.
    pub git_history_column_widths: GitHistoryColumnWidths,
    /// User-selected order for the optional Git History columns.
    pub git_history_column_order: GitHistoryColumnOrder,
    /// How authors are represented in Git History rows.
    pub git_history_author_display: GitHistoryAuthorDisplay,
    /// Interface and conversational-prose family. Device-local by design.
    pub ui_font_family: crate::typography::UiFontFamily,
    /// Base size for interface and conversational prose.
    pub ui_font_size: crate::typography::UiFontSize,
    /// Terminal family and absolute pixel size. Only fixed-width families
    /// qualify, including compatible Nerd Fonts.
    pub terminal_font_family: crate::typography::UiFontFamily,
    pub terminal_font_size: f32,
    /// Family and absolute pixel size for code, diffs, and file editors.
    pub code_font_family: crate::typography::UiFontFamily,
    pub code_font_size: f32,
    /// Independently selected light and dark theme variants.
    pub theme_selection: zuse_theme::ThemeSelection,
    /// Changes pane: side-by-side diffs instead of the unified stack.
    pub diff_split: bool,
    pub diff_colors: DiffColors,
    /// Changes pane: wrap long source lines instead of scrolling horizontally.
    pub diff_wrap: bool,
    /// Agent-sent Markdown fences: wrap long lines to the chat width instead
    /// of exposing their horizontal scroll plane.
    pub code_fences_fit_content: bool,
    /// Maximum message and docked composer surface width in logical pixels.
    /// The centered new-chat composer keeps its own width.
    pub transcript_width: f32,
    /// Open a normal web-link activation in the session Browser. Explicit
    /// context-menu actions remain available regardless of this preference.
    pub open_web_links_in_zuse: bool,
    /// Compact transcript: a turn's working steps (thinking, tool calls, and
    /// the narration between them) fold into one collapsed accordion, so only
    /// the reply text stays visible.
    pub transcript_compact_mode: bool,
    /// Shows the runner game above the composer while an agent works.
    pub runner_game_enabled: bool,
    /// Destination shared by PR badges and the pull-request board.
    pub pull_request_destination: PullRequestDestination,
    /// Last explicitly selected PR scope, restored when no project is selected.
    pub last_pull_request_repository: Option<String>,
    pub last_pull_request_device: Option<String>,
    /// Device-local bookmarks, keyed by provider/repository/PR, never GitHub mutations.
    pub pull_request_stars: Vec<String>,
    /// Save edited workspace files automatically after the configured delay.
    pub files_autosave_enabled: bool,
    /// Idle time before an edited workspace file is saved automatically.
    pub files_autosave_delay_ms: u64,
    /// Wrap long lines in workspace file editors and previews.
    pub files_word_wrap: bool,
    /// Include hidden and ignored entries in workspace file trees.
    pub files_show_all: bool,
    /// Conversations closed out of each thread's tab strip, keyed by thread
    /// id. Device-local and non-destructive: a closed conversation stays in
    /// the thread and lists under the strip's history menu until reopened.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub closed_thread_conversations: HashMap<String, Vec<String>>,
    /// The last agent each recently opened cloud workspace was seen running,
    /// so its tab paints the right icon before the chat's details load.
    /// Oldest first, bounded by [`CLOUD_WORKSPACE_AGENTS_CAPACITY`]. Display
    /// only: the conversation's own config always wins once it arrives.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cloud_workspace_agents: Vec<CloudWorkspaceAgent>,
    /// The app a cloud chat's synced folder opens in from the computer
    /// menu, by Open in target id; `None` uses the file manager.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synced_folder_app: Option<String>,
    /// Interactive identity overlay; imported themes default to their own accent.
    pub accent: zuse_theme::AccentSelection,
    /// Glass policy, independent from the selected appearance, theme, and accent.
    pub surface: zuse_theme::SurfacePreference,
    /// Optional device-local artwork behind the blank new-thread composer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_thread_composer_background: Option<NewThreadComposerBackground>,
    /// Device-local folder used by the random wallpaper shortcut.
    pub wallpaper_folder: Option<PathBuf>,
    pub wallpaper_source: Option<PathBuf>,
    /// Most recently displayed sources first; bounded by the shuffle cooldown.
    pub wallpaper_history: Vec<PathBuf>,
    pub wallpaper_theme_colors: bool,
    pub wallpaper_color: Option<zuse_theme::Color>,
    /// Non-destructive treatment composited inside the artwork's fade mask.
    pub new_thread_background_effect: NewThreadBackgroundEffect,
    pub wallpaper_look: WallpaperLook,
    /// Snap animations to rest. Defaults to following the OS.
    pub reduce_motion: crate::motion::ReduceMotion,
    /// Also snap animations while the main window is not focused.
    pub pause_animations_in_background: bool,
    /// Stable native Codex voice id only; devices and microphone state are never persisted.
    #[serde(default)]
    pub codex_voice: Option<String>,
    /// Local preference: never transfers an active call or credentials.
    #[serde(default)]
    pub codex_voice_device: Option<String>,
    /// Pre-theme settings used `accentColor`. Read it once, migrate to
    /// [`Self::accent`], and never write it again.
    #[serde(default, rename = "accentColor", skip_serializing)]
    legacy_accent_color: Option<crate::theme::AccentColor>,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            language: Default::default(),
            display_name: String::new(),
            desktop_import_dismissed: false,
            plugins_moved_dismissed: false,
            desktop_import_pending: None,
            desktop_import_applied: Vec::new(),
            onboarding_completed: false,
            dictation_enabled: false,
            dictation_input: None,
            window_geometry: None,
            sidebar_width: SIDEBAR_DEFAULT,
            sidebar_collapsed: false,
            sidebar_grouped: false,
            sidebar_organization: SidebarOrganization::InOneList,
            sidebar_sort: SidebarSort::LastUpdated,
            sidebar_show_project_label: true,
            sidebar_compact: true,
            sidebar_project_density: SidebarDensity::Detailed,
            sidebar_show_project_icon: true,
            sidebar_show_harness: true,
            sidebar_show_branch: true,
            sidebar_show_pull_request: true,
            sidebar_show_project_filter: true,
            sidebar_show_archived: true,
            sidebar_layout: zuse_protocol::activity::SidebarLayout::Standard,
            sidebar_collapsed_shelves: vec!["working".into(), "snoozed".into(), "settled".into()],
            sidebar_show_working: true,
            github_star_banner_dismissed: false,
            whats_new_seen_version: None,
            last_space_id: None,
            last_project_action_by_space_id: std::collections::HashMap::new(),
            open_tabs: None,
            space_filter: None,
            sidebar_pinned_session_ids_by_profile: HashMap::new(),
            sidebar_sections_by_profile: HashMap::new(),
            tab_order: std::collections::HashMap::new(),
            space_order: Vec::new(),
            sound_enabled: true,
            sound_completion_enabled: true,
            completion_sound_preset: Default::default(),
            sound_input_enabled: true,
            sound_attention_enabled: true,
            notifications_enabled: true,
            notifications_background_only: true,
            files_panel_width: FILES_PANEL_DEFAULT,
            agent_update_notifications: false,
            cloud_desktop_enabled: false,
            right_pane_width: RIGHT_PANE_DEFAULT,
            pull_request_pane_width: PULL_REQUEST_PANE_DEFAULT,
            right_pane_open: false,
            terminal_height: TERMINAL_DEFAULT_HEIGHT,
            terminal_open: false,
            keymap: KeymapConfig::default(),
            escape_stops_active_agent: false,
            direct_steer_enabled: false,
            prompt_stash: Vec::new(),
            settings_section: crate::shell::SettingsSection::default(),
            composer_send_behavior: ComposerSendBehavior::default(),
            quit_gesture: QuitGesture::default(),
            default_model: None,
            claude_proxy_adopted: false,
            default_permission_mode: Default::default(),
            skills_in_slash_menu: false,
            skill_completion_by_harness: Default::default(),
            compact_model_picker: true,
            appshots_enabled: false,
            appshot_sound_enabled: true,
            appshot_destination: crate::appshots::AppshotDestination::Automatic,
            appearance: crate::appearance::AppearanceMode::default(),
            browser_appearance: crate::appearance::AppearanceMode::default(),
            browser_zoom: BROWSER_ZOOM_DEFAULT,
            git_history_columns: GitHistoryColumns::default(),
            git_history_column_widths: GitHistoryColumnWidths::default(),
            git_history_column_order: GitHistoryColumnOrder::default(),
            git_history_author_display: GitHistoryAuthorDisplay::default(),
            ui_font_family: crate::typography::UiFontFamily::default(),
            ui_font_size: crate::typography::UiFontSize::default(),
            terminal_font_family: crate::typography::UiFontFamily::GeistMono,
            terminal_font_size: crate::typography::TERMINAL_FONT_SIZE_DEFAULT,
            code_font_family: crate::typography::UiFontFamily::GeistMono,
            code_font_size: crate::typography::CODE_FONT_SIZE_DEFAULT,
            theme_selection: zuse_theme::ThemeSelection::default(),
            diff_split: false,
            diff_colors: DiffColors::default(),
            diff_wrap: false,
            code_fences_fit_content: false,
            transcript_width: TRANSCRIPT_WIDTH_DEFAULT,
            open_web_links_in_zuse: true,
            transcript_compact_mode: false,
            runner_game_enabled: true,
            pull_request_destination: PullRequestDestination::Native,
            last_pull_request_repository: None,
            last_pull_request_device: None,
            pull_request_stars: Vec::new(),
            files_autosave_enabled: false,
            files_autosave_delay_ms: FILES_AUTOSAVE_DELAY_DEFAULT_MS,
            files_word_wrap: false,
            files_show_all: false,
            closed_thread_conversations: HashMap::new(),
            cloud_workspace_agents: Vec::new(),
            synced_folder_app: None,
            accent: zuse_theme::AccentSelection::default(),
            surface: zuse_theme::SurfacePreference::default(),
            new_thread_composer_background: None,
            wallpaper_folder: None,
            wallpaper_source: None,
            wallpaper_history: Vec::new(),
            wallpaper_theme_colors: false,
            wallpaper_color: None,
            new_thread_background_effect: NewThreadBackgroundEffect::None,
            wallpaper_look: WallpaperLook::default(),
            reduce_motion: crate::motion::ReduceMotion::System,
            pause_animations_in_background: false,
            codex_voice: None,
            codex_voice_device: None,
            legacy_accent_color: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Keymap (customizable shortcuts, §1.4)
// ---------------------------------------------------------------------------

/// How many sidebar rows the jump shortcuts reach (nine slots).
pub const JUMP_SLOTS: usize = 9;

/// Default combo per jump slot, and the label the shortcuts table shows.
const JUMP_DEFAULTS: [&str; JUMP_SLOTS] = [""; JUMP_SLOTS];
const JUMP_LABELS: [&str; JUMP_SLOTS] = [
    "Jump to session 1",
    "Jump to session 2",
    "Jump to session 3",
    "Jump to session 4",
    "Jump to session 5",
    "Jump to session 6",
    "Jump to session 7",
    "Jump to session 8",
    "Jump to session 9",
];

/// The rebindable app shortcuts. `JumpSession(slot)` is zero-based; a slot at
/// or past [`JUMP_SLOTS`] has no combo and no label, so it reads as unbound
/// rather than panicking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutId {
    Desktop(keybindings::Command),
    ToggleDictation,
    CaptureAppshot,
    RandomWallpaper,
    SaveFile,
    BrowserReload,
    ToggleSidebar,
    ToggleChanges,
    ToggleFiles,
    ToggleTerminal,
    NewSession,
    NewProject,
    OpenModelPicker,
    NextSession,
    PrevSession,
    ArchiveSession,
    JumpSession(usize),
}

impl ShortcutId {
    pub const ALL: [ShortcutId; 69] = [
        ShortcutId::Desktop(keybindings::Command::NewChat),
        ShortcutId::Desktop(keybindings::Command::NewChatWithoutProject),
        ShortcutId::Desktop(keybindings::Command::OpenProject),
        ShortcutId::Desktop(keybindings::Command::Settings),
        ShortcutId::Desktop(keybindings::Command::CloseTab),
        ShortcutId::Desktop(keybindings::Command::ToggleLeftSidebar),
        ShortcutId::Desktop(keybindings::Command::ToggleRightSidebar),
        ShortcutId::Desktop(keybindings::Command::ToggleTerminal),
        ShortcutId::Desktop(keybindings::Command::FocusComposer),
        ShortcutId::Desktop(keybindings::Command::NextTab),
        ShortcutId::Desktop(keybindings::Command::PrevTab),
        ShortcutId::Desktop(keybindings::Command::SelectTab1),
        ShortcutId::Desktop(keybindings::Command::SelectTab2),
        ShortcutId::Desktop(keybindings::Command::SelectTab3),
        ShortcutId::Desktop(keybindings::Command::SelectTab4),
        ShortcutId::Desktop(keybindings::Command::SelectTab5),
        ShortcutId::Desktop(keybindings::Command::SelectTab6),
        ShortcutId::Desktop(keybindings::Command::SelectTab7),
        ShortcutId::Desktop(keybindings::Command::SelectTab8),
        ShortcutId::Desktop(keybindings::Command::SelectLastTab),
        ShortcutId::Desktop(keybindings::Command::NewTab),
        ShortcutId::Desktop(keybindings::Command::NextChat),
        ShortcutId::Desktop(keybindings::Command::PrevChat),
        ShortcutId::Desktop(keybindings::Command::NextPanel),
        ShortcutId::Desktop(keybindings::Command::PrevPanel),
        ShortcutId::Desktop(keybindings::Command::FocusNextPane),
        ShortcutId::Desktop(keybindings::Command::FocusPrevPane),
        ShortcutId::Desktop(keybindings::Command::OpenChatSwitcher),
        ShortcutId::Desktop(keybindings::Command::SearchFiles),
        ShortcutId::Desktop(keybindings::Command::ShowShortcuts),
        ShortcutId::Desktop(keybindings::Command::FindInChat),
        ShortcutId::Desktop(keybindings::Command::OpenModelPicker),
        ShortcutId::Desktop(keybindings::Command::CycleReasoningEffort),
        ShortcutId::Desktop(keybindings::Command::ToggleFastMode),
        ShortcutId::Desktop(keybindings::Command::ToggleToolDetails),
        ShortcutId::Desktop(keybindings::Command::ToggleTaskList),
        ShortcutId::Desktop(keybindings::Command::StopBackgroundTasks),
        ShortcutId::Desktop(keybindings::Command::ComposerSubmit),
        ShortcutId::Desktop(keybindings::Command::ComposerNewline),
        ShortcutId::Desktop(keybindings::Command::ComposerForceSubmit),
        ShortcutId::Desktop(keybindings::Command::ComposerTogglePlanMode),
        ShortcutId::Desktop(keybindings::Command::ComposerPreviousMessage),
        ShortcutId::Desktop(keybindings::Command::ComposerNextMessage),
        ShortcutId::Desktop(keybindings::Command::ComposerQueueSubmit),
        ShortcutId::Desktop(keybindings::Command::ComposerDeleteToStart),
        ShortcutId::Desktop(keybindings::Command::ComposerDeleteToEnd),
        ShortcutId::Desktop(keybindings::Command::ComposerDeleteWord),
        ShortcutId::Desktop(keybindings::Command::ComposerInterrupt),
        ShortcutId::Desktop(keybindings::Command::ComposerYank),
        ShortcutId::Desktop(keybindings::Command::ComposerYankPop),
        ShortcutId::Desktop(keybindings::Command::ComposerStash),
        ShortcutId::Desktop(keybindings::Command::ComposerSearchHistory),
        ShortcutId::Desktop(keybindings::Command::EditorSave),
        ShortcutId::Desktop(keybindings::Command::EditorAnnotate),
        ShortcutId::ToggleDictation,
        ShortcutId::CaptureAppshot,
        ShortcutId::RandomWallpaper,
        ShortcutId::BrowserReload,
        ShortcutId::ToggleFiles,
        ShortcutId::ArchiveSession,
        ShortcutId::JumpSession(0),
        ShortcutId::JumpSession(1),
        ShortcutId::JumpSession(2),
        ShortcutId::JumpSession(3),
        ShortcutId::JumpSession(4),
        ShortcutId::JumpSession(5),
        ShortcutId::JumpSession(6),
        ShortcutId::JumpSession(7),
        ShortcutId::JumpSession(8),
    ];

    pub fn canonical(self) -> Self {
        use keybindings::Command;
        Self::Desktop(match self {
            Self::SaveFile => Command::EditorSave,
            Self::ToggleSidebar => Command::ToggleLeftSidebar,
            Self::ToggleChanges => Command::ToggleRightSidebar,
            Self::ToggleTerminal => Command::ToggleTerminal,
            Self::NewSession => Command::NewChat,
            Self::NewProject => Command::OpenProject,
            Self::NextSession => Command::NextChat,
            Self::PrevSession => Command::PrevChat,
            Self::OpenModelPicker => Command::OpenModelPicker,
            other => return other,
        })
    }
    pub fn overlaps_context(self, other: Self) -> bool {
        self.key_context().is_none()
            || other.key_context().is_none()
            || self.key_context() == other.key_context()
    }
    pub fn key_context(self) -> Option<&'static str> {
        match self {
            Self::Desktop(command) => command.context(),
            Self::ToggleDictation => Some("MessageComposer"),
            Self::SaveFile => Some("Input"),
            _ => None,
        }
    }
    pub fn available(self) -> bool {
        self != Self::CaptureAppshot || crate::appshots::is_desktop()
    }

    /// Row label (zuse lib/shortcuts.ts `SHORTCUT_DEFINITIONS`, verbatim).
    pub fn label(self) -> &'static str {
        match self {
            ShortcutId::Desktop(command) => command.label(),
            ShortcutId::ToggleDictation => "Hold to dictate",
            ShortcutId::RandomWallpaper => "Random wallpaper",
            ShortcutId::CaptureAppshot => "Capture Appshot",
            ShortcutId::SaveFile => "Save file",
            ShortcutId::BrowserReload => "Reload browser page",
            ShortcutId::ToggleSidebar => "Toggle left sidebar",
            ShortcutId::ToggleChanges => "Toggle right sidebar",
            ShortcutId::ToggleFiles => "Toggle files panel",
            ShortcutId::ToggleTerminal => "Toggle terminal",
            ShortcutId::NewSession => "New session",
            ShortcutId::NewProject => "New project",
            ShortcutId::OpenModelPicker => "Open model picker",
            ShortcutId::NextSession => "Next session or right pane tab",
            ShortcutId::PrevSession => "Previous session or right pane tab",
            ShortcutId::ArchiveSession => "Archive session",
            ShortcutId::JumpSession(slot) => JUMP_LABELS.get(slot).copied().unwrap_or(""),
        }
    }

    pub fn default_combo(self) -> &'static str {
        self.default_combo_on(cfg!(target_os = "macos"))
    }

    /// `default_combo` for an explicit platform, so the spelling invariant is
    /// testable for both from any machine (see the tests below — the mismatch
    /// this guards against only exists off macOS).
    pub fn default_combo_on(self, mac: bool) -> &'static str {
        match self {
            ShortcutId::Desktop(keybindings::Command::NextChat) if !mac => "mod-tab",
            ShortcutId::Desktop(keybindings::Command::PrevChat) if !mac => "mod-shift-tab",
            ShortcutId::Desktop(keybindings::Command::FocusNextPane) if !mac => "mod-`",
            ShortcutId::Desktop(keybindings::Command::FocusPrevPane) if !mac => "mod-shift-`",
            // Ctrl+U/Ctrl+K are line kills on macOS only; elsewhere Ctrl is
            // the primary modifier and those keys already belong to app
            // shortcuts, so the commands start unbound there.
            ShortcutId::Desktop(
                keybindings::Command::ComposerDeleteToStart
                | keybindings::Command::ComposerDeleteToEnd,
            ) if !mac => "",
            ShortcutId::Desktop(keybindings::Command::ComposerDeleteWord) if !mac => {
                "mod-backspace"
            }
            // Off macOS Ctrl is the primary modifier, which the recorder
            // spells "mod". Stash shares Ctrl+S with Save file, but each is
            // scoped to its own editor. Ctrl+R reloads elsewhere, so search
            // takes Alt+R.
            ShortcutId::Desktop(keybindings::Command::ComposerYank) if !mac => "mod-y",
            ShortcutId::Desktop(keybindings::Command::ComposerStash) if !mac => "mod-s",
            ShortcutId::Desktop(keybindings::Command::ComposerSearchHistory) if !mac => "alt-r",
            ShortcutId::Desktop(command) => command.default_combo_on(mac),
            ShortcutId::ToggleDictation => "mod-d",
            ShortcutId::RandomWallpaper => "mod-u",
            ShortcutId::CaptureAppshot if mac => "ctrl-alt-space",
            ShortcutId::CaptureAppshot => "mod-alt-space",
            ShortcutId::SaveFile => "mod-s",
            ShortcutId::BrowserReload => "mod-shift-r",
            ShortcutId::ToggleSidebar => "mod-b",
            ShortcutId::ToggleChanges => "mod-alt-b",
            ShortcutId::ToggleFiles => "mod-e",
            ShortcutId::ToggleTerminal => "mod-j",
            ShortcutId::NewSession => "mod-n",
            ShortcutId::NewProject => "mod-o",
            // Mod+/ opens the shortcuts panel.
            ShortcutId::OpenModelPicker => "alt-p",
            // Ctrl+Tab on every platform — but spelled the way THAT platform's
            // recorder spells ctrl (see `combo_from_keystroke`). Off macOS
            // ctrl IS the primary and stores as "mod"; on macOS it is its own
            // modifier, and "mod" would mean Cmd+Tab, which the OS app
            // switcher eats.
            //
            // Off macOS "ctrl-tab" and "mod-tab" resolve to the same keystroke
            // through `platform_combo`, but conflict detection compares the
            // STORED spelling — so a default the recorder cannot reproduce
            // would let a rebind onto that same physical key pass as
            // conflict-free, bind twice, and silently kill one shortcut.
            ShortcutId::NextSession if mac => "ctrl-tab",
            ShortcutId::NextSession => "mod-tab",
            ShortcutId::PrevSession if mac => "ctrl-shift-tab",
            ShortcutId::PrevSession => "mod-shift-tab",
            // Mod+A is the composer's Select all, so archiving takes the
            // shifted combo.
            ShortcutId::ArchiveSession => "",
            ShortcutId::JumpSession(slot) => JUMP_DEFAULTS.get(slot).copied().unwrap_or(""),
        }
    }

    /// The sidebar row this id jumps to, if it is a jump shortcut.
    pub fn jump_slot(self) -> Option<usize> {
        match self {
            ShortcutId::JumpSession(slot) if slot < JUMP_SLOTS => Some(slot),
            _ => None,
        }
    }
}

/// Bumped whenever a shipped default moves; see [`KeymapConfig::align_desktop_defaults`].
const DESKTOP_DEFAULTS_VERSION: u8 = 3;

/// Persisted shortcut combos. Stored platform-neutral ("mod-s"); translated to
/// "cmd-s"/"ctrl-s" at bind time by [`platform_combo`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KeymapConfig {
    #[serde(default)]
    pub desktop_defaults_version: u8,
    pub desktop: HashMap<keybindings::Command, String>,
    pub desktop_rules: Vec<keybindings::Rule>,
    pub toggle_dictation: String,
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), serde(skip))]
    pub capture_appshot: String,
    pub random_wallpaper: String,
    pub save_file: String,
    pub browser_reload: String,
    pub toggle_sidebar: String,
    pub toggle_changes: String,
    pub toggle_files: String,
    pub toggle_terminal: String,
    pub new_session: String,
    pub new_project: String,
    pub open_model_picker: String,
    pub next_session: String,
    pub prev_session: String,
    pub archive_session: String,
    /// One combo per jump slot, in slot order. A list rather than nine fields:
    /// [`UiSettings::load`] discards the WHOLE file on a parse error, so a
    /// fixed-length array would let one malformed entry reset every unrelated
    /// setting. [`Self::healed`] restores the length instead.
    pub jump_session: Vec<String>,
}

/// Stable key for device-local preferences that belong to one workspace
/// profile. Authentication may arrive after `EngineInfo`, so callers must
/// treat `None` as "identity not ready" and avoid destructive cleanup.
pub fn sidebar_pin_profile_key(
    scope: Option<WorkspaceScope>,
    auth: Option<&AuthState>,
    development_org_id: Option<&str>,
) -> Option<String> {
    match scope? {
        WorkspaceScope::Local => Some("local".to_string()),
        WorkspaceScope::Synced => {
            let AuthState::SignedIn {
                user,
                org_id: Some(org_id),
            } = auth?
            else {
                return None;
            };
            Some(format!("synced:{org_id}:{}", user.id))
        }
        WorkspaceScope::Development => {
            let AuthState::SignedIn { user, .. } = auth? else {
                return None;
            };
            let (user_id, token_org_id) = user
                .id
                .split_once('@')
                .map_or((user.id.as_str(), None), |(user_id, org_id)| {
                    (user_id, (!org_id.is_empty()).then_some(org_id))
                });
            if user_id.is_empty() {
                return None;
            }
            let org_id = token_org_id
                .or(development_org_id.filter(|org_id| !org_id.is_empty()))
                .unwrap_or(zuse_engine::DEFAULT_ORG_ID);
            Some(format!("development:{org_id}:{user_id}"))
        }
    }
}

impl Default for KeymapConfig {
    fn default() -> Self {
        Self {
            desktop_defaults_version: DESKTOP_DEFAULTS_VERSION,
            desktop: HashMap::new(),
            desktop_rules: Vec::new(),
            toggle_dictation: ShortcutId::ToggleDictation.default_combo().into(),
            capture_appshot: ShortcutId::CaptureAppshot.default_combo().into(),
            random_wallpaper: ShortcutId::RandomWallpaper.default_combo().into(),
            save_file: ShortcutId::SaveFile.default_combo().into(),
            browser_reload: ShortcutId::BrowserReload.default_combo().into(),
            toggle_sidebar: ShortcutId::ToggleSidebar.default_combo().into(),
            toggle_changes: ShortcutId::ToggleChanges.default_combo().into(),
            toggle_files: ShortcutId::ToggleFiles.default_combo().into(),
            toggle_terminal: ShortcutId::ToggleTerminal.default_combo().into(),
            new_session: ShortcutId::NewSession.default_combo().into(),
            new_project: ShortcutId::NewProject.default_combo().into(),
            open_model_picker: ShortcutId::OpenModelPicker.default_combo().into(),
            next_session: ShortcutId::NextSession.default_combo().into(),
            prev_session: ShortcutId::PrevSession.default_combo().into(),
            archive_session: ShortcutId::ArchiveSession.default_combo().into(),
            jump_session: JUMP_DEFAULTS.iter().map(|c| (*c).to_string()).collect(),
        }
    }
}

impl KeymapConfig {
    pub fn import_desktop_rules(&mut self, rules: Vec<keybindings::Rule>) {
        for command in keybindings::Command::ALL {
            self.set(ShortcutId::Desktop(command), command.default_combo().into());
        }
        for rule in &rules {
            if let Some(id) = Self::legacy_command(rule.command) {
                self.set(id, rule.key.clone());
            }
        }
        self.desktop_rules = rules;
    }
    fn align_desktop_defaults(&mut self) {
        if self.desktop_defaults_version < 1 {
            self.align_desktop_defaults_v1();
        }
        // Version 2 hands Mod+/ to the shortcuts panel; an untouched model
        // picker binding follows its new default.
        if self.desktop_defaults_version < 2 && self.open_model_picker == "mod-/" {
            self.open_model_picker = ShortcutId::OpenModelPicker.default_combo().into();
        }
        if self.desktop_defaults_version < 3 {
            self.heal_new_composer_defaults();
        }
        self.desktop_defaults_version = DESKTOP_DEFAULTS_VERSION;
    }
    fn align_desktop_defaults_v1(&mut self) {
        for (field, old, new) in [
            (&mut self.toggle_changes, "mod-r", "mod-alt-b"),
            (&mut self.new_project, "mod-shift-n", "mod-o"),
            (&mut self.archive_session, "mod-shift-a", ""),
        ] {
            if field == old {
                *field = new.into();
            }
        }
        for (slot, combo) in self.jump_session.iter_mut().enumerate() {
            if *combo == format!("mod-{}", slot + 1) {
                combo.clear();
            }
        }
    }

    fn legacy_command(command: keybindings::Command) -> Option<ShortcutId> {
        use keybindings::Command;
        Some(match command {
            Command::NewChat => ShortcutId::NewSession,
            Command::OpenProject => ShortcutId::NewProject,
            Command::ToggleLeftSidebar => ShortcutId::ToggleSidebar,
            Command::ToggleRightSidebar => ShortcutId::ToggleChanges,
            Command::ToggleTerminal => ShortcutId::ToggleTerminal,
            Command::NextChat => ShortcutId::NextSession,
            Command::PrevChat => ShortcutId::PrevSession,
            Command::EditorSave => ShortcutId::SaveFile,
            Command::OpenModelPicker => ShortcutId::OpenModelPicker,
            _ => return None,
        })
    }
    pub fn desktop_bindings(&self) -> Vec<keybindings::Rule> {
        let mut rules: Vec<_> = keybindings::Command::ALL
            .into_iter()
            .filter(|command| {
                !self
                    .desktop_rules
                    .iter()
                    .any(|rule| rule.command == *command)
            })
            .map(|command| keybindings::Rule {
                key: self.get(ShortcutId::Desktop(command)).to_owned(),
                command,
                when: None,
            })
            .collect();
        rules.extend(self.desktop_rules.iter().cloned());
        rules
    }

    pub fn get(&self, id: ShortcutId) -> &str {
        match id {
            ShortcutId::Desktop(command) => self
                .desktop_rules
                .iter()
                .rev()
                .find(|rule| rule.command == command)
                .map(|rule| rule.key.as_str())
                .unwrap_or_else(|| {
                    self.desktop
                        .get(&command)
                        .map(String::as_str)
                        .unwrap_or_else(|| {
                            Self::legacy_command(command)
                                .map(|id| self.get(id))
                                .unwrap_or_else(|| ShortcutId::Desktop(command).default_combo())
                        })
                }),
            ShortcutId::ToggleDictation => &self.toggle_dictation,
            ShortcutId::CaptureAppshot => &self.capture_appshot,
            ShortcutId::RandomWallpaper => &self.random_wallpaper,
            ShortcutId::SaveFile => &self.save_file,
            ShortcutId::BrowserReload => &self.browser_reload,
            ShortcutId::ToggleSidebar => &self.toggle_sidebar,
            ShortcutId::ToggleChanges => &self.toggle_changes,
            ShortcutId::ToggleFiles => &self.toggle_files,
            ShortcutId::ToggleTerminal => &self.toggle_terminal,
            ShortcutId::NewSession => &self.new_session,
            ShortcutId::NewProject => &self.new_project,
            ShortcutId::OpenModelPicker => &self.open_model_picker,
            ShortcutId::NextSession => &self.next_session,
            ShortcutId::PrevSession => &self.prev_session,
            ShortcutId::ArchiveSession => &self.archive_session,
            ShortcutId::JumpSession(slot) => self
                .jump_session
                .get(slot)
                .map(String::as_str)
                .unwrap_or(""),
        }
    }

    pub fn set(&mut self, id: ShortcutId, combo: String) {
        match id {
            ShortcutId::Desktop(command) => {
                self.desktop_rules.retain(|rule| rule.command != command);
                if let Some(id) = Self::legacy_command(command) {
                    self.set(id, combo);
                } else {
                    self.desktop.insert(command, combo);
                }
            }
            ShortcutId::ToggleDictation => self.toggle_dictation = combo,
            ShortcutId::CaptureAppshot => self.capture_appshot = combo,
            ShortcutId::RandomWallpaper => self.random_wallpaper = combo,
            ShortcutId::SaveFile => self.save_file = combo,
            ShortcutId::BrowserReload => self.browser_reload = combo,
            ShortcutId::ToggleSidebar => self.toggle_sidebar = combo,
            ShortcutId::ToggleChanges => self.toggle_changes = combo,
            ShortcutId::ToggleFiles => self.toggle_files = combo,
            ShortcutId::ToggleTerminal => self.toggle_terminal = combo,
            ShortcutId::NewSession => self.new_session = combo,
            ShortcutId::NewProject => self.new_project = combo,
            ShortcutId::OpenModelPicker => self.open_model_picker = combo,
            ShortcutId::NextSession => self.next_session = combo,
            ShortcutId::PrevSession => self.prev_session = combo,
            ShortcutId::ArchiveSession => self.archive_session = combo,
            ShortcutId::JumpSession(slot) => {
                if slot < JUMP_SLOTS {
                    if self.jump_session.len() < JUMP_SLOTS {
                        self.heal_jump_slots();
                    }
                    self.jump_session[slot] = combo;
                }
            }
        }
    }

    pub fn reset(&mut self, id: ShortcutId) {
        self.set(id, id.default_combo().to_string());
    }

    /// Restore the jump list to exactly [`JUMP_SLOTS`] entries: a hand-edited
    /// or older file may carry a short, long or absent list. Surviving entries
    /// keep their slot; missing ones take the default.
    pub fn heal_jump_slots(&mut self) {
        self.jump_session.truncate(JUMP_SLOTS);
        while self.jump_session.len() < JUMP_SLOTS {
            self.jump_session
                .push(JUMP_DEFAULTS[self.jump_session.len()].to_string());
        }
    }

    /// Newly added composer defaults must not steal an existing app shortcut.
    fn heal_new_composer_defaults(&mut self) {
        use keybindings::Command;
        for command in [
            Command::ComposerYank,
            Command::ComposerYankPop,
            Command::ComposerStash,
            Command::ComposerSearchHistory,
        ] {
            if self.desktop.contains_key(&command) {
                continue;
            }
            let id = ShortcutId::Desktop(command);
            let combo = platform_combo(self.get(id));
            if !combo.is_empty()
                && ShortcutId::ALL.into_iter().any(|other| {
                    other != id
                        && other.overlaps_context(id)
                        && platform_combo(self.get(other)) == combo
                })
            {
                self.desktop.insert(command, String::new());
            }
        }
    }

    /// Cmd/Ctrl+Enter belongs to the composer on every send mode. Older
    /// settings could assign it to an app shortcut while plain Enter was the
    /// configured sender; restore only those newly-conflicting rows to their
    /// defaults and preserve every unrelated customization.
    fn heal_reserved_composer_shortcuts(&mut self) {
        for id in ShortcutId::ALL {
            if matches!(id, ShortcutId::Desktop(command) if command.context()==Some("MessageComposer"))
            {
                continue;
            }
            if self.get(id) == "mod-enter" {
                self.reset(id);
            }
        }
    }
}

/// Build a combo string from a recorded keystroke. The primary modifier
/// (cmd on macOS, ctrl elsewhere) becomes "mod"; bare modifier presses record
/// nothing.
pub fn combo_from_keystroke(
    ctrl: bool,
    alt: bool,
    shift: bool,
    cmd: bool,
    key: &str,
) -> Option<String> {
    combo_from_keystroke_on(cfg!(target_os = "macos"), ctrl, alt, shift, cmd, key)
}

/// [`combo_from_keystroke`] for an explicit platform — the ctrl spelling is
/// platform-dependent, so both paths need to be exercisable from one machine.
pub fn combo_from_keystroke_on(
    mac: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    cmd: bool,
    key: &str,
) -> Option<String> {
    let key = key.trim().to_lowercase();
    if key.is_empty()
        || matches!(
            key.as_str(),
            "ctrl" | "control" | "alt" | "shift" | "cmd" | "platform" | "fn"
        )
    {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    // On macOS ctrl stays its own modifier rather than folding into "mod":
    // re-recording Ctrl+Tab as Cmd+Tab would hand the combo to the OS app
    // switcher, which never delivers it to the window.
    let ctrl_is_primary = ctrl && !mac;
    if cmd || ctrl_is_primary {
        parts.push("mod");
    }
    if ctrl && !ctrl_is_primary {
        parts.push("ctrl");
    }
    if alt {
        parts.push("alt");
    }
    if shift {
        parts.push("shift");
    }
    parts.push(&key);
    Some(parts.join("-"))
}

/// Shortcut ids whose combos collide with another shortcut (conflict detection).
pub fn conflicted_shortcuts(keymap: &KeymapConfig) -> Vec<ShortcutId> {
    ShortcutId::ALL
        .into_iter()
        .filter(|&id| {
            let combo = keymap.get(id);
            id.available()
                && !combo.is_empty()
                && ShortcutId::ALL.into_iter().any(|other| {
                    other.available()
                        && other != id
                        && other.overlaps_context(id)
                        && platform_combo(keymap.get(other)) == platform_combo(combo)
                })
        })
        .collect()
}

/// The modifiers a stored combo carries, as `(mod, alt, shift)`. Everything
/// before the final segment is a modifier; the final segment is the key.
pub fn combo_modifiers(combo: &str) -> (bool, bool, bool) {
    let mut parts: Vec<&str> = combo.split('-').collect();
    parts.pop();
    (
        parts.contains(&"mod"),
        parts.contains(&"alt"),
        parts.contains(&"shift"),
    )
}

/// Whether the sidebar should show its jump hints for the currently held
/// modifiers. The held set
/// must match a jump combo EXACTLY, so adding Shift or Alt hides the hints and
/// a chord like Cmd+Shift+4 never flashes the overlay. `primary` is the held
/// "mod" key — cmd on macOS, ctrl elsewhere.
///
/// A jump combo with no modifiers at all never shows hints: it would otherwise
/// match the resting state and pin the overlay open. Pure.
pub fn jump_hints_visible(keymap: &KeymapConfig, primary: bool, alt: bool, shift: bool) -> bool {
    if !(primary || alt || shift) {
        return false;
    }
    ShortcutId::ALL
        .into_iter()
        .filter(|id| id.jump_slot().is_some())
        .any(|id| combo_modifiers(keymap.get(id)) == (primary, alt, shift))
}

/// Cmd on macOS and Ctrl elsewhere reveals the composer's modified-submit
/// hint only while that modifier is held by itself.
pub fn modifier_send_hint_visible(primary: bool, alt: bool, shift: bool) -> bool {
    primary && !alt && !shift
}

/// Translate a stored combo into a bindable keystroke for this platform.
pub fn platform_combo(combo: &str) -> String {
    platform_combo_on(cfg!(target_os = "macos"), combo)
}

/// [`platform_combo`] for an explicit platform (see [`combo_from_keystroke_on`]).
pub fn platform_combo_on(mac: bool, combo: &str) -> String {
    let primary = if mac { "cmd" } else { "ctrl" };
    combo
        .split('-')
        .map(|part| if part == "mod" { primary } else { part })
        .collect::<Vec<_>>()
        .join("-")
}

/// Human-readable combo for the shortcuts table ("mod-s" → "Cmd+S"/"Ctrl+S").
pub fn display_combo(combo: &str) -> String {
    display_combo_on(cfg!(target_os = "macos"), combo)
}

/// [`display_combo`] for an explicit platform (see [`combo_from_keystroke_on`]).
pub fn display_combo_on(mac: bool, combo: &str) -> String {
    combo
        .split('-')
        .map(|part| match part {
            "mod" => if mac { "Cmd" } else { "Ctrl" }.to_string(),
            "alt" => if mac { "Opt" } else { "Alt" }.to_string(),
            "shift" => "Shift".to_string(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Compact combo for badge surfaces (the sidebar jump hints): macOS spells
/// the modifiers as their key glyphs in canonical ⌃⌥⇧⌘ order and drops the
/// separators ("⌘1", "⇧⌘A") — the form the model picker's ⌘N chips already
/// use — while other platforms keep the textual [`display_combo`] ("Ctrl+1").
pub fn badge_combo(combo: &str) -> String {
    badge_combo_on(cfg!(target_os = "macos"), combo)
}

/// [`badge_combo`] for an explicit platform (see [`combo_from_keystroke_on`]).
pub fn badge_combo_on(mac: bool, combo: &str) -> String {
    if !mac {
        return display_combo_on(false, combo);
    }
    let mut parts: Vec<&str> = combo.split('-').collect();
    let key = parts.pop().unwrap_or("");
    let mut out = String::new();
    for glyph in ["ctrl", "alt", "shift", "mod"]
        .iter()
        .zip(['⌃', '⌥', '⇧', '⌘'])
        .filter_map(|(name, glyph)| parts.contains(name).then_some(glyph))
    {
        out.push(glyph);
    }
    let mut chars = key.chars();
    if let Some(first) = chars.next() {
        out.extend(first.to_uppercase());
        out.push_str(chars.as_str());
    }
    out
}

impl UiSettings {
    pub fn sidebar_pins(&self, profile_key: &str) -> &[String] {
        self.sidebar_pinned_session_ids_by_profile
            .get(profile_key)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn sidebar_pins_mut(&mut self, profile_key: String) -> &mut Vec<String> {
        self.sidebar_pinned_session_ids_by_profile
            .entry(profile_key)
            .or_default()
    }

    pub fn skill_completion(&self, harness: zuse_protocol::HarnessId) -> SkillCompletionSettings {
        self.skill_completion_by_harness
            .get(&harness)
            .copied()
            .unwrap_or_else(|| {
                let mut settings = SkillCompletionSettings::for_harness(harness);
                if self.skills_in_slash_menu {
                    settings.separate_from_slash = false;
                }
                settings
            })
    }

    /// Whether this session event may produce audio. Appshot capture has its
    /// own feature-local preference once the Appshots contribution lands.
    pub fn session_sound_enabled(&self, sound: crate::sound::Sound) -> bool {
        self.sound_enabled
            && match sound {
                crate::sound::Sound::Done => self.sound_completion_enabled,
                crate::sound::Sound::Request => self.sound_input_enabled,
                crate::sound::Sound::Attention => self.sound_attention_enabled,
            }
    }

    /// Three-way merge for a view that keeps a working copy of the settings:
    /// fields `edited` changed since `base` win, every other field keeps
    /// `current`. A stale copy therefore never reverts a choice another
    /// surface saved meanwhile. The destructure is exhaustive, so a new field
    /// does not compile until it is merged here too.
    pub fn merge_changes(base: &Self, edited: &Self, mut current: Self) -> Self {
        macro_rules! merge {
            ($($field:ident),* $(,)?) => {{
                let Self { $($field),* } = edited;
                $(if *$field != base.$field {
                    current.$field = $field.clone();
                })*
            }};
        }
        merge!(
            language,
            desktop_import_dismissed,
            plugins_moved_dismissed,
            desktop_import_pending,
            desktop_import_applied,
            onboarding_completed,
            display_name,
            dictation_enabled,
            dictation_input,
            window_geometry,
            composer_send_behavior,
            quit_gesture,
            default_model,
            claude_proxy_adopted,
            default_permission_mode,
            skills_in_slash_menu,
            skill_completion_by_harness,
            compact_model_picker,
            direct_steer_enabled,
            prompt_stash,
            sidebar_width,
            sidebar_collapsed,
            sidebar_grouped,
            sidebar_organization,
            sidebar_sort,
            sidebar_show_project_label,
            sidebar_compact,
            sidebar_project_density,
            sidebar_show_project_icon,
            sidebar_show_harness,
            sidebar_show_branch,
            sidebar_show_pull_request,
            sidebar_show_project_filter,
            sidebar_show_archived,
            sidebar_layout,
            sidebar_collapsed_shelves,
            sidebar_show_working,
            github_star_banner_dismissed,
            whats_new_seen_version,
            last_space_id,
            last_project_action_by_space_id,
            open_tabs,
            space_filter,
            sidebar_sections_by_profile,
            sidebar_pinned_session_ids_by_profile,
            tab_order,
            space_order,
            sound_enabled,
            sound_completion_enabled,
            completion_sound_preset,
            sound_input_enabled,
            sound_attention_enabled,
            notifications_enabled,
            notifications_background_only,
            files_panel_width,
            agent_update_notifications,
            cloud_desktop_enabled,
            right_pane_width,
            pull_request_pane_width,
            right_pane_open,
            terminal_height,
            terminal_open,
            keymap,
            appshots_enabled,
            appshot_sound_enabled,
            appshot_destination,
            escape_stops_active_agent,
            settings_section,
            appearance,
            browser_appearance,
            browser_zoom,
            git_history_columns,
            git_history_column_widths,
            git_history_column_order,
            git_history_author_display,
            ui_font_family,
            ui_font_size,
            terminal_font_family,
            terminal_font_size,
            code_font_family,
            code_font_size,
            theme_selection,
            diff_split,
            diff_colors,
            diff_wrap,
            code_fences_fit_content,
            transcript_width,
            open_web_links_in_zuse,
            transcript_compact_mode,
            runner_game_enabled,
            files_autosave_enabled,
            files_autosave_delay_ms,
            files_word_wrap,
            files_show_all,
            closed_thread_conversations,
            cloud_workspace_agents,
            synced_folder_app,
            accent,
            surface,
            new_thread_composer_background,
            wallpaper_folder,
            wallpaper_source,
            wallpaper_history,
            wallpaper_theme_colors,
            wallpaper_color,
            new_thread_background_effect,
            wallpaper_look,
            reduce_motion,
            pause_animations_in_background,
            codex_voice,
            codex_voice_device,
            legacy_accent_color,
            pull_request_destination,
            last_pull_request_repository,
            last_pull_request_device,
            pull_request_stars,
        );
        current
    }

    /// Clamp widths into their legal ranges (also heals NaN to defaults).
    pub fn clamped(mut self) -> Self {
        self.transcript_width = normalize_transcript_width(self.transcript_width);
        self.window_geometry = self.window_geometry.filter(|geometry| geometry.is_valid());
        self.sidebar_width = clamp_or(
            self.sidebar_width,
            SIDEBAR_MIN,
            SIDEBAR_MAX,
            SIDEBAR_DEFAULT,
        );
        // The right pane has no persisted upper bound: its live drag clamps
        // against the current window, which is unavailable while loading.
        self.files_panel_width = clamp_or(
            self.files_panel_width,
            FILES_PANEL_MIN,
            FILES_PANEL_MAX,
            FILES_PANEL_DEFAULT,
        );
        self.right_pane_width = min_or(self.right_pane_width, RIGHT_PANE_MIN, RIGHT_PANE_DEFAULT);
        self.pull_request_pane_width = min_or(
            self.pull_request_pane_width,
            RIGHT_PANE_MIN,
            PULL_REQUEST_PANE_DEFAULT,
        );
        self.terminal_height = clamp_or(
            self.terminal_height,
            TERMINAL_MIN_HEIGHT,
            TERMINAL_ABS_MAX_HEIGHT,
            TERMINAL_DEFAULT_HEIGHT,
        );
        self.files_autosave_delay_ms = self
            .files_autosave_delay_ms
            .clamp(FILES_AUTOSAVE_DELAY_MIN_MS, FILES_AUTOSAVE_DELAY_MAX_MS);
        self.terminal_font_size = clamp_or(
            self.terminal_font_size,
            crate::typography::FONT_SIZE_MIN,
            crate::typography::FONT_SIZE_MAX,
            crate::typography::TERMINAL_FONT_SIZE_DEFAULT,
        );
        self.code_font_size = clamp_or(
            self.code_font_size,
            crate::typography::FONT_SIZE_MIN,
            crate::typography::FONT_SIZE_MAX,
            crate::typography::CODE_FONT_SIZE_DEFAULT,
        );
        self.git_history_column_widths = self.git_history_column_widths.clamped();
        self.git_history_column_order = self.git_history_column_order.normalized();
        self.ui_font_size = self.ui_font_size.normalized();
        self.browser_zoom = browser_zoom_level(self.browser_zoom);
        if let Some(background) = self.new_thread_composer_background.as_mut() {
            background.adjustment = background.adjustment.normalized();
        }
        self.wallpaper_look = self.wallpaper_look.normalized();
        self.keymap.align_desktop_defaults();
        self.keymap.heal_jump_slots();
        self.keymap.heal_reserved_composer_shortcuts();
        self
    }

    /// Load from `{data_dir}/ui-settings.json`; defaults on any failure.
    pub fn load(data_dir: &Path) -> Self {
        match std::fs::read_to_string(Self::path(data_dir)) {
            Ok(text) => {
                match serde_json::from_str::<serde_json::Value>(&text).and_then(|mut value| {
                    if let Some(settings) = value.as_object_mut() {
                        let previous_sound = settings
                            .get("soundEnabled")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(true);
                        settings
                            .entry("appshotSoundEnabled")
                            .or_insert(serde_json::Value::Bool(previous_sound));
                        // The files-editor size was the first user-facing code
                        // size; it now drives every code surface.
                        if let Some(legacy) = settings.remove("filesEditorFontSize") {
                            settings.entry("codeFontSize").or_insert(legacy);
                        }
                    }
                    if let Some(keymap) = value
                        .get_mut("keymap")
                        .and_then(serde_json::Value::as_object_mut)
                        && !keymap.contains_key("saveFile")
                    {
                        // Reserve customized chords before assigning any new defaults.
                        // An older map may already use Cmd+S/B/R for another action.
                        let mut migrating =
                            vec![(ShortcutId::SaveFile, "saveFile", "", "mod-shift-s")];
                        for (id, field, old, fallback) in [
                            (
                                ShortcutId::ToggleSidebar,
                                "toggleSidebar",
                                "mod-s",
                                "mod-shift-b",
                            ),
                            (
                                ShortcutId::ToggleChanges,
                                "toggleChanges",
                                "mod-b",
                                "mod-shift-r",
                            ),
                        ] {
                            if keymap
                                .get(field)
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or(old)
                                == old
                            {
                                migrating.push((id, field, old, fallback));
                            }
                        }
                        for (_, field, _, _) in &migrating {
                            keymap.insert((*field).into(), serde_json::json!(""));
                        }
                        let mut resolved: KeymapConfig =
                            serde_json::from_value(serde_json::Value::Object(keymap.clone()))?;
                        for (id, field, old, fallback) in migrating {
                            let combo = [id.default_combo(), old, fallback]
                                .into_iter()
                                .find(|candidate| {
                                    !candidate.is_empty()
                                        && !ShortcutId::ALL.iter().any(|other| {
                                            let existing = resolved.get(*other);
                                            !existing.is_empty()
                                                && other.overlaps_context(id)
                                                && platform_combo(existing)
                                                    == platform_combo(candidate)
                                        })
                                })
                                .unwrap_or("");
                            resolved.set(id, combo.into());
                            keymap.insert(field.into(), serde_json::json!(combo));
                        }
                    }
                    // A shortcut added after the file was written takes its
                    // default only when that combo is free: a user who had
                    // already bound the same chord elsewhere keeps their
                    // binding and the new row arrives unbound.
                    if let Some(keymap) = value
                        .get_mut("keymap")
                        .and_then(serde_json::Value::as_object_mut)
                    {
                        for (id, field) in [(ShortcutId::ToggleFiles, "toggleFiles")] {
                            let default = platform_combo(id.default_combo());
                            let taken = !keymap.contains_key(field)
                                && keymap.values().any(|existing| {
                                    existing
                                        .as_str()
                                        .is_some_and(|combo| platform_combo(combo) == default)
                                });
                            if taken {
                                keymap.insert(field.into(), serde_json::json!(""));
                            }
                        }
                    }
                    serde_json::from_value::<UiSettings>(value)
                }) {
                    Ok(settings) => settings.migrated().clamped(),
                    Err(err) => {
                        tracing::warn!(error = %err, "ui-settings corrupt; using defaults");
                        Self::default()
                    }
                }
            }
            Err(_) => Self::default(),
        }
    }

    /// Write atomically (temp file + rename) so a crash mid-write never corrupts.
    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, &path)
    }

    fn migrated(mut self) -> Self {
        if self.accent == zuse_theme::AccentSelection::ThemeDefault
            && let Some(accent) = self.legacy_accent_color.take()
        {
            self.accent = zuse_theme::AccentSelection::Preset(accent.into());
        }
        self.legacy_accent_color = None;
        self
    }

    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(FILE_NAME)
    }
}

fn clamp_or(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

fn min_or(value: f32, min: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.max(min)
    } else {
        default
    }
}

pub use zuse_protocol::SidebarSection;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_preference_set_in_general_carries_over() {
        // The switch moved from General to Cloud; the stored key did not.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"cloudDesktopEnabled":true,"displayName":"Kept"}"#,
        )
        .unwrap();
        let loaded = UiSettings::load(dir.path());
        assert!(loaded.cloud_desktop_enabled);
        assert_eq!(loaded.display_name, "Kept");
        assert!(!UiSettings::default().cloud_desktop_enabled);
    }

    #[test]
    fn malformed_crop_preserves_other_settings() {
        for crop in [serde_json::json!([0.1, 0.2, 0.3]), serde_json::json!("bad")] {
            let settings: UiSettings = serde_json::from_value(serde_json::json!({
                "displayName": "Kept",
                "newThreadComposerBackground": {
                    "path": "image.png", "name": "image.png",
                    "adjustment": {"focalX": 0.2, "crop": crop}
                }
            }))
            .unwrap();
            assert_eq!(settings.display_name, "Kept");
            let adjustment = settings.new_thread_composer_background.unwrap().adjustment;
            assert_eq!(adjustment.focal_x, 0.2);
            assert_eq!(adjustment.crop, None);
        }
        let valid: NewThreadBackgroundAdjustment =
            serde_json::from_str(r#"{"crop":[0.1,0.2,0.3,0.4]}"#).unwrap();
        assert_eq!(valid.crop, Some([0.1, 0.2, 0.3, 0.4]));
    }

    #[test]
    fn cloud_workspace_agents_remember_the_latest_agent_and_stay_bounded() {
        use zuse_protocol::HarnessId;
        let mut entries = Vec::new();
        remember_agent_in(&mut entries, "w1", HarnessId::Codex.into());
        assert_eq!(remembered_agent_in(&entries, "w1"), Some(HarnessId::Codex));
        // A later sighting replaces the old agent instead of adding a row.
        remember_agent_in(&mut entries, "w1", HarnessId::ClaudeCode.into());
        assert_eq!(entries.len(), 1);
        assert_eq!(
            remembered_agent_in(&entries, "w1"),
            Some(HarnessId::ClaudeCode)
        );
        for n in 0..CLOUD_WORKSPACE_AGENTS_CAPACITY {
            remember_agent_in(&mut entries, &format!("other-{n}"), HarnessId::Grok.into());
        }
        assert_eq!(entries.len(), CLOUD_WORKSPACE_AGENTS_CAPACITY);
        assert_eq!(remembered_agent_in(&entries, "w1"), None, "oldest evicted");
        assert_eq!(remembered_agent_in(&entries, "missing"), None);
        // An agent this build cannot name never breaks the settings file.
        let unknown = vec![CloudWorkspaceAgent {
            workspace_id: "w2".into(),
            agent: "future-agent".into(),
        }];
        assert_eq!(remembered_agent_in(&unknown, "w2"), None);
        let mut settings = UiSettings::default();
        settings.cloud_workspace_agents = unknown;
        let text = serde_json::to_string(&settings).unwrap();
        let back: UiSettings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.cloud_workspace_agents, settings.cloud_workspace_agents);
    }

    #[test]
    fn skill_completion_defaults_overrides_and_persistence_are_per_harness() {
        use zuse_protocol::HarnessId;
        let dir = tempfile::tempdir().unwrap();
        let mut settings = UiSettings::default();
        for (harness, _) in SKILL_COMPLETION_HARNESSES {
            let preferences = settings.skill_completion(harness);
            assert!(preferences.dollar);
            assert!(preferences.separate_from_slash);
            assert!(preferences.provider_commands);
        }
        settings.skill_completion_by_harness.insert(
            HarnessId::ClaudeCode,
            SkillCompletionSettings {
                dollar: false,
                separate_from_slash: true,
                provider_commands: true,
            },
        );
        settings.skill_completion_by_harness.insert(
            HarnessId::Opencode,
            SkillCompletionSettings {
                dollar: true,
                separate_from_slash: false,
                provider_commands: false,
            },
        );
        settings.save(dir.path()).unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(
            settings.skill_completion_by_harness,
            loaded.skill_completion_by_harness
        );
        assert!(!loaded.skill_completion(HarnessId::ClaudeCode).dollar);
        assert!(loaded.skill_completion(HarnessId::Cursor).dollar);
        assert!(
            !loaded
                .skill_completion(HarnessId::Opencode)
                .provider_commands
        );
        assert!(
            loaded
                .skill_completion(HarnessId::ClaudeCode)
                .provider_commands
        );
        // Saved before the preference existed: provider commands stay visible.
        let older: SkillCompletionSettings =
            serde_json::from_str(r#"{"dollar":false,"separateFromSlash":true}"#).unwrap();
        assert!(older.provider_commands);
        let legacy: UiSettings = serde_json::from_str(r#"{"skillsInSlashMenu":true}"#).unwrap();
        assert!(
            !legacy
                .skill_completion(HarnessId::Codex)
                .separate_from_slash
        );
        assert!(legacy.skill_completion(HarnessId::Codex).dollar);
    }

    #[test]
    fn window_geometry_round_trips_and_legacy_settings_default() {
        let dir = tempfile::tempdir().unwrap();
        let geometry = WindowGeometry {
            display_uuid: None,
            x: -1500.0,
            y: 40.0,
            width: 1200.0,
            height: 800.0,
        };
        let settings = UiSettings {
            dictation_enabled: false,
            window_geometry: Some(geometry),
            ..Default::default()
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(UiSettings::load(dir.path()).window_geometry, Some(geometry));
        assert_eq!(WindowGeometry::from_bounds(geometry.bounds()), geometry);
        let legacy: UiSettings = serde_json::from_str(r#"{"sidebarWidth":300}"#).unwrap();
        assert_eq!(legacy.window_geometry, None);
        assert_eq!(legacy.sidebar_width, 300.0);
    }

    #[test]
    fn window_geometry_restores_display_identity_with_overlapping_local_coordinates() {
        let primary = WindowGeometry {
            display_uuid: Some(uuid::Uuid::from_u128(1)),
            x: 0.0,
            y: 25.0,
            width: 1920.0,
            height: 1080.0,
        };
        let secondary = WindowGeometry {
            display_uuid: Some(uuid::Uuid::from_u128(2)),
            ..primary
        };
        let saved = WindowGeometry {
            x: 100.0,
            y: 80.0,
            width: 1200.0,
            height: 800.0,
            ..secondary
        };
        let encoded = serde_json::to_string(&saved).unwrap();
        let saved: WindowGeometry = serde_json::from_str(&encoded).unwrap();
        assert_eq!(saved.restore(&[primary, secondary], 0), Some((1, saved)));
        assert_eq!(saved.restore(&[secondary, primary], 1), Some((0, saved)));
    }

    #[test]
    fn settings_section_round_trips_and_old_or_unknown_values_read_as_general() {
        use crate::shell::SettingsSection;
        let dir = tempfile::tempdir().unwrap();
        let settings = UiSettings {
            settings_section: SettingsSection::Appearance,
            ..Default::default()
        };
        settings.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(UiSettings::path(dir.path())).unwrap();
        assert!(
            text.contains(r#""settingsSection": "appearance""#),
            "{text}"
        );
        assert_eq!(
            UiSettings::load(dir.path()).settings_section,
            SettingsSection::Appearance
        );
        for section in SettingsSection::ALL {
            let encoded = serde_json::to_string(&UiSettings {
                settings_section: section,
                ..Default::default()
            })
            .unwrap();
            let decoded: UiSettings = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded.settings_section, section);
        }

        // A file written before the field existed.
        let legacy: UiSettings = serde_json::from_str(r#"{"sidebarWidth":300}"#).unwrap();
        assert_eq!(legacy.settings_section, SettingsSection::General);
        assert_eq!(legacy.sidebar_width, 300.0);
        // Unknown names and malformed values read as General without
        // defaulting the rest of the file.
        for raw in [r#""invoices""#, "42", "null", r#"{"section":"devices"}"#] {
            std::fs::write(
                UiSettings::path(dir.path()),
                format!(r#"{{"sidebarWidth": 300, "settingsSection": {raw}}}"#),
            )
            .unwrap();
            let loaded = UiSettings::load(dir.path());
            assert_eq!(loaded.settings_section, SettingsSection::General, "{raw}");
            assert_eq!(loaded.sidebar_width, 300.0, "{raw}");
        }
        // The legacy Accounts alias still reads, and reopens as Providers.
        let alias: UiSettings = serde_json::from_str(r#"{"settingsSection":"agents"}"#).unwrap();
        assert_eq!(alias.settings_section, SettingsSection::Agents);
        assert_eq!(
            alias
                .settings_section
                .reopenable(crate::state::CloudAccess::Subscribed),
            SettingsSection::Harnesses
        );
    }

    #[test]
    fn window_geometry_recenters_when_saved_display_is_disconnected() {
        let primary = WindowGeometry {
            display_uuid: Some(uuid::Uuid::from_u128(1)),
            x: 0.0,
            y: 25.0,
            width: 1440.0,
            height: 900.0,
        };
        let saved = WindowGeometry {
            display_uuid: Some(uuid::Uuid::from_u128(2)),
            x: 500.0,
            y: 300.0,
            width: 1200.0,
            height: 800.0,
        };
        assert_eq!(
            saved.restore(&[primary], 0),
            Some((
                0,
                WindowGeometry {
                    display_uuid: primary.display_uuid,
                    x: 120.0,
                    y: 75.0,
                    ..saved
                }
            ))
        );
        assert_eq!(saved.restore(&[], 0), None);
        let oversized = WindowGeometry {
            width: 2400.0,
            height: 1600.0,
            ..saved
        };
        assert_eq!(oversized.restore(&[primary], 0), Some((0, primary)));
    }

    #[test]
    fn window_geometry_without_display_identity_uses_primary() {
        let saved: WindowGeometry =
            serde_json::from_str(r#"{"x":100,"y":80,"width":1200,"height":800}"#).unwrap();
        assert_eq!(saved.display_uuid, None);
        let display = WindowGeometry {
            display_uuid: Some(uuid::Uuid::from_u128(1)),
            x: 0.0,
            y: 25.0,
            width: 1920.0,
            height: 1080.0,
        };
        assert_eq!(
            saved.restore(&[display, display], 1),
            Some((
                1,
                WindowGeometry {
                    display_uuid: display.display_uuid,
                    ..saved
                }
            ))
        );
    }

    #[test]
    fn window_geometry_rejects_invalid_values_without_resetting_settings() {
        let valid = WindowGeometry {
            display_uuid: None,
            x: 40.0,
            y: 50.0,
            width: 1200.0,
            height: 800.0,
        };
        for geometry in [
            WindowGeometry {
                x: f32::NAN,
                ..valid
            },
            WindowGeometry {
                y: f32::INFINITY,
                ..valid
            },
            WindowGeometry {
                width: 0.0,
                ..valid
            },
            WindowGeometry {
                height: -1.0,
                ..valid
            },
        ] {
            let settings = UiSettings {
                window_geometry: Some(geometry),
                sidebar_width: 300.0,
                ..Default::default()
            }
            .clamped();
            assert_eq!(settings.window_geometry, None);
            assert_eq!(settings.sidebar_width, 300.0);
        }
    }

    #[test]
    fn window_geometry_preserves_position_on_negative_coordinate_display() {
        let display = WindowGeometry {
            display_uuid: None,
            x: -1920.0,
            y: -200.0,
            width: 1920.0,
            height: 1080.0,
        };
        let geometry = WindowGeometry {
            display_uuid: None,
            x: -1800.0,
            y: -100.0,
            width: 1200.0,
            height: 800.0,
        };
        assert_eq!(geometry.fit(display), geometry);
    }

    #[test]
    fn window_geometry_fits_smaller_display_and_keeps_titlebar_visible() {
        let display = WindowGeometry {
            display_uuid: None,
            x: 0.0,
            y: 25.0,
            width: 1280.0,
            height: 720.0,
        };
        let geometry = WindowGeometry {
            display_uuid: None,
            x: 2000.0,
            y: -1000.0,
            width: 2000.0,
            height: 1500.0,
        };
        assert_eq!(geometry.fit(display), display);
        let small = WindowGeometry {
            width: 800.0,
            height: 500.0,
            ..display
        };
        assert_eq!(geometry.fit(small), small);
        let tiny = WindowGeometry {
            width: 100.0,
            height: 100.0,
            ..display
        };
        assert_eq!(tiny.fit(display).width, 900.0);
        assert_eq!(tiny.fit(display).height, 600.0);
    }

    #[test]
    fn unknown_keys_from_a_newer_build_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"sidebarWidth":300.0,"someFutureKey":"whatever","anotherOne":{"nested":1}}"#,
        )
        .unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(loaded.sidebar_width, 300.0);
        assert_eq!(
            loaded.terminal_font_family,
            crate::typography::UiFontFamily::GeistMono
        );
        assert_eq!(
            loaded.terminal_font_size,
            crate::typography::TERMINAL_FONT_SIZE_DEFAULT
        );
        assert_eq!(
            loaded.code_font_family,
            crate::typography::UiFontFamily::GeistMono
        );
        assert_eq!(
            loaded.code_font_size,
            crate::typography::CODE_FONT_SIZE_DEFAULT
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn appshot_sound_migrates_mute_and_persists_independently() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(UiSettings::path(dir.path()), r#"{"soundEnabled":false}"#).unwrap();
        let mut loaded = UiSettings::load(dir.path());
        assert!(!loaded.appshot_sound_enabled);
        loaded.appshot_sound_enabled = true;
        std::fs::write(
            UiSettings::path(dir.path()),
            serde_json::to_vec(&loaded).unwrap(),
        )
        .unwrap();
        let restored = UiSettings::load(dir.path());
        assert!(restored.appshot_sound_enabled);
        assert!(!restored.sound_enabled);
    }

    #[test]
    fn background_cleanup_only_removes_files_owned_by_the_setting() {
        let dir = tempfile::tempdir().unwrap();
        let backgrounds = dir.path().join(NEW_THREAD_BACKGROUND_DIR);
        std::fs::create_dir(&backgrounds).unwrap();
        let managed = backgrounds.join("new-thread-background-owned.png");
        let unrelated = dir.path().join("keep.png");
        std::fs::write(&managed, b"managed").unwrap();
        std::fs::write(&unrelated, b"unrelated").unwrap();

        remove_managed_new_thread_background(
            Some(&NewThreadComposerBackground {
                path: unrelated.to_string_lossy().into_owned(),
                name: "keep.png".into(),
                adjustment: NewThreadBackgroundAdjustment::default(),
            }),
            &backgrounds,
        );
        assert!(unrelated.exists());
        remove_managed_new_thread_background(
            Some(&NewThreadComposerBackground {
                path: managed.to_string_lossy().into_owned(),
                name: "owned.png".into(),
                adjustment: NewThreadBackgroundAdjustment::default(),
            }),
            &backgrounds,
        );
        assert!(!managed.exists());
    }

    #[test]
    fn legacy_background_defaults_to_centered_cover_adjustment() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"newThreadComposerBackground":{"path":"managed.png","name":"background.png"}}"#,
        )
        .unwrap();

        let loaded = UiSettings::load(dir.path());
        assert_eq!(
            loaded.new_thread_composer_background.unwrap().adjustment,
            NewThreadBackgroundAdjustment::default()
        );
    }

    #[test]
    fn background_adjustment_normalizes_invalid_and_out_of_range_values() {
        let normalized = NewThreadBackgroundAdjustment {
            focal_x: f32::NAN,
            focal_y: 2.0,
            zoom: f32::INFINITY,
            ..Default::default()
        }
        .normalized();
        assert_eq!(
            normalized,
            NewThreadBackgroundAdjustment {
                focal_x: 0.5,
                focal_y: 1.0,
                zoom: 1.0,
                ..Default::default()
            }
        );

        let clamped = UiSettings {
            new_thread_composer_background: Some(NewThreadComposerBackground {
                path: "managed.png".into(),
                name: "background.png".into(),
                adjustment: NewThreadBackgroundAdjustment {
                    focal_x: -1.0,
                    focal_y: 0.25,
                    zoom: 99.0,
                    ..Default::default()
                },
            }),
            ..Default::default()
        }
        .clamped();
        assert_eq!(
            clamped.new_thread_composer_background.unwrap().adjustment,
            NewThreadBackgroundAdjustment {
                focal_x: 0.0,
                focal_y: 0.25,
                zoom: NewThreadBackgroundAdjustment::MAX_ZOOM,
                ..Default::default()
            }
        );
    }

    #[gpui::test]
    fn background_adjustment_setter_normalizes_and_persists_immediately(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            let settings = UiSettings {
                new_thread_composer_background: Some(NewThreadComposerBackground {
                    path: "managed.png".into(),
                    name: "background.png".into(),
                    adjustment: NewThreadBackgroundAdjustment::default(),
                }),
                ..Default::default()
            };
            init(settings, dir.path(), cx);
            set_new_thread_background_adjustment(
                NewThreadBackgroundAdjustment {
                    focal_x: -0.5,
                    focal_y: 0.7,
                    zoom: 2.25,
                    ..Default::default()
                },
                cx,
            );

            let expected = NewThreadBackgroundAdjustment {
                focal_x: 0.0,
                focal_y: 0.7,
                zoom: 2.25,
                ..Default::default()
            };
            assert_eq!(
                current(cx)
                    .new_thread_composer_background
                    .unwrap()
                    .adjustment,
                expected
            );
            assert_eq!(
                UiSettings::load(dir.path())
                    .new_thread_composer_background
                    .unwrap()
                    .adjustment,
                expected
            );
        });
    }

    #[gpui::test]
    fn invalid_background_replacement_preserves_previous_image_and_settings(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([20, 100, 200, 255]))
            .save(&original)
            .unwrap();
        cx.update(|cx| {
            init(UiSettings::default(), dir.path(), cx);
            install_new_thread_composer_background(&original, cx).unwrap();
            let before = current(cx);
            let previous = PathBuf::from(&before.new_thread_composer_background.as_ref().unwrap().path);
            let saved = std::fs::read(UiSettings::path(dir.path())).unwrap();
            let previous_bytes = std::fs::read(&previous).unwrap();
            for (name, bytes) in [
                ("replacement.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#.as_slice()),
                ("corrupt.png", b"not a PNG".as_slice()),
                ("truncated.png", &previous_bytes[..previous_bytes.len() / 2]),
            ] {
                let candidate = dir.path().join(name);
                std::fs::write(&candidate, bytes).unwrap();
                let result = install_new_thread_composer_background(&candidate, cx);
                assert!(result.is_err(), "accepted invalid replacement: {name}");
                assert_eq!(current(cx), before);
                assert_eq!(std::fs::read(UiSettings::path(dir.path())).unwrap(), saved);
                assert_eq!(std::fs::read(&previous).unwrap(), previous_bytes);
                assert_eq!(std::fs::read_dir(dir.path().join(NEW_THREAD_BACKGROUND_DIR)).unwrap().count(), 1);
                assert!(candidate.exists(), "source files must never be deleted");
            }
        });
    }

    #[gpui::test]
    fn valid_background_replacement_persists_renderable_image_before_retiring_previous(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.png");
        let second = dir.path().join("second.jpg");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([20, 100, 200, 255]))
            .save(&first)
            .unwrap();
        image::RgbImage::from_pixel(12, 10, image::Rgb([200, 100, 20]))
            .save(&second)
            .unwrap();
        cx.update(|cx| {
            let initial = UiSettings {
                new_thread_background_effect: NewThreadBackgroundEffect::Scanlines,
                ..Default::default()
            };
            init(initial, dir.path(), cx);
            install_new_thread_composer_background(&first, cx).unwrap();
            set_new_thread_background_adjustment(
                NewThreadBackgroundAdjustment {
                    focal_x: 0.2,
                    focal_y: 0.8,
                    zoom: 2.0,
                    ..Default::default()
                },
                cx,
            );
            let old_path = current(cx).new_thread_composer_background.unwrap().path;
            install_new_thread_composer_background(&second, cx).unwrap();
            let settings = current(cx);
            let replacement = settings.new_thread_composer_background.as_ref().unwrap();
            assert_ne!(replacement.path, old_path);
            let saved_image = std::fs::read(&replacement.path).unwrap();
            assert_eq!(saved_image, std::fs::read(&second).unwrap());
            let decoded = crate::new_thread_background_image::decode(&saved_image).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (12, 10));
            assert_eq!(UiSettings::load(dir.path()), settings);
            assert_eq!(
                settings.new_thread_background_effect,
                NewThreadBackgroundEffect::Scanlines
            );
            assert_eq!(
                replacement.adjustment,
                NewThreadBackgroundAdjustment::default()
            );
            assert!(!Path::new(&old_path).exists());
            assert!(first.exists() && second.exists());
            assert_eq!(
                std::fs::read_dir(dir.path().join(NEW_THREAD_BACKGROUND_DIR))
                    .unwrap()
                    .count(),
                1
            );
        });
    }

    #[gpui::test]
    fn invalid_initial_background_import_does_not_create_managed_files_or_settings(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let candidate = dir.path().join("corrupt.png");
        std::fs::write(&candidate, b"not a PNG").unwrap();
        cx.update(|cx| {
            init(UiSettings::default(), dir.path(), cx);
            assert!(install_new_thread_composer_background(&candidate, cx).is_err());
            assert!(current(cx).new_thread_composer_background.is_none());
            assert!(!dir.path().join(NEW_THREAD_BACKGROUND_DIR).exists());
            assert!(!UiSettings::path(dir.path()).exists());
            assert!(candidate.exists());
        });
    }

    #[test]
    fn retired_background_effects_load_as_dither() {
        for retired in ["ascii", "halftone"] {
            let effect: NewThreadBackgroundEffect =
                serde_json::from_str(&format!("\"{retired}\"")).unwrap();
            assert_eq!(effect, NewThreadBackgroundEffect::Dither);
        }
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let settings = UiSettings {
            language: zuse_i18n::LanguagePreference::Explicit(zuse_i18n::Locale::Fr),
            display_name: "Avery Parker".into(),
            desktop_import_dismissed: false,
            plugins_moved_dismissed: true,
            desktop_import_pending: None,
            desktop_import_applied: Vec::new(),
            onboarding_completed: false,
            default_model: Some(zuse_protocol::presentation::DefaultModelSelection {
                provider: zuse_protocol::HarnessId::Codex,
                model: "catalog-model".into(),
                label: "Configured model".into(),
                model_options: Default::default(),
            }),
            claude_proxy_adopted: true,
            default_permission_mode: zuse_protocol::presentation::PermissionMode::FullAccess,
            completion_sound_preset: zuse_protocol::completion_sound::CompletionSoundPreset::Pop,
            dictation_enabled: false,
            dictation_input: Some("coreaudio:usb-mic".into()),
            window_geometry: None,
            codex_voice: Some("ember".into()),
            codex_voice_device: Some("fedora".into()),
            sidebar_width: 300.0,
            sidebar_collapsed: true,
            sidebar_grouped: true,
            sidebar_organization: SidebarOrganization::ByDevice,
            sidebar_sort: SidebarSort::Created,
            sidebar_compact: true,
            sidebar_project_density: SidebarDensity::Compact,
            sidebar_show_project_icon: false,
            sidebar_show_project_label: false,
            sidebar_show_harness: false,
            sidebar_show_branch: false,
            sidebar_show_pull_request: false,
            sidebar_show_project_filter: false,
            sidebar_show_archived: false,
            sidebar_layout: zuse_protocol::activity::SidebarLayout::Activity,
            sidebar_collapsed_shelves: vec!["working".into()],
            sidebar_show_working: false,
            github_star_banner_dismissed: true,
            whats_new_seen_version: Some("0.26.1".into()),
            last_space_id: Some("space-1".into()),
            last_project_action_by_space_id: std::collections::HashMap::from([(
                "space-1".into(),
                "dev".into(),
            )]),
            open_tabs: Some(vec!["b".to_string(), "a".to_string()]),
            space_filter: Some("space-1".into()),
            sidebar_sections_by_profile: HashMap::new(),
            sidebar_pinned_session_ids_by_profile: HashMap::from([
                (
                    "local".to_string(),
                    vec!["local-2".to_string(), "local-1".to_string()],
                ),
                (
                    "synced:org-1:user-1".to_string(),
                    vec!["synced-1".to_string()],
                ),
            ]),
            tab_order: std::collections::HashMap::from([(
                "space-1".to_string(),
                vec!["b".to_string(), "a".to_string()],
            )]),
            space_order: vec!["space-2".to_string(), "space-1".to_string()],
            sound_enabled: false,
            sound_completion_enabled: false,
            sound_input_enabled: true,
            sound_attention_enabled: false,
            notifications_enabled: false,
            notifications_background_only: false,
            files_panel_width: 310.0,
            agent_update_notifications: false,
            cloud_desktop_enabled: false,
            right_pane_width: 700.0,
            pull_request_pane_width: 820.0,
            right_pane_open: true,
            terminal_height: 320.0,
            terminal_open: true,
            keymap: KeymapConfig {
                toggle_sidebar: "mod-shift-s".into(),
                ..KeymapConfig::default()
            },
            escape_stops_active_agent: true,
            direct_steer_enabled: true,
            prompt_stash: vec![crate::composer::StashedPrompt {
                id: "stash-1".into(),
                text: "Parked idea".into(),
                created_at: 1,
            }],
            settings_section: crate::shell::SettingsSection::Shortcuts,
            composer_send_behavior: ComposerSendBehavior::ModEnter,
            quit_gesture: QuitGesture::Hold,
            skills_in_slash_menu: true,
            skill_completion_by_harness: Default::default(),
            compact_model_picker: true,
            appshots_enabled: false,
            appshot_sound_enabled: true,
            // The destination is only persisted where Appshots exist (macOS and
            // Linux); elsewhere the field is `serde(skip)` and reloads as the
            // default, so the round trip must expect exactly that.
            appshot_destination: if cfg!(any(target_os = "macos", target_os = "linux")) {
                crate::appshots::AppshotDestination::NewSession
            } else {
                crate::appshots::AppshotDestination::Automatic
            },
            appearance: crate::appearance::AppearanceMode::Light,
            browser_appearance: crate::appearance::AppearanceMode::Dark,
            browser_zoom: 150,
            git_history_columns: GitHistoryColumns {
                author: false,
                date: true,
                sha: false,
            },
            git_history_column_widths: GitHistoryColumnWidths {
                author: 132.0,
                date: 104.0,
                sha: 82.0,
            },
            git_history_column_order: GitHistoryColumnOrder(vec![
                GitHistoryColumn::Sha,
                GitHistoryColumn::Author,
                GitHistoryColumn::Date,
            ]),
            git_history_author_display: GitHistoryAuthorDisplay::Name,
            ui_font_family: crate::typography::UiFontFamily::Installed("Arial".into()),
            ui_font_size: crate::typography::UiFontSize::ALL[5],
            theme_selection: zuse_theme::ThemeSelection {
                light: "catppuccin-latte".into(),
                dark: "catppuccin-mocha".into(),
            },
            diff_split: true,
            diff_colors: DiffColors::BlueOrange,
            diff_wrap: true,
            code_fences_fit_content: true,
            transcript_width: 960.0,
            open_web_links_in_zuse: false,
            transcript_compact_mode: true,
            runner_game_enabled: false,
            pull_request_destination: PullRequestDestination::External,
            last_pull_request_repository: Some("acme/zuse".into()),
            last_pull_request_device: Some("remote-device".into()),
            pull_request_stars: vec!["https://github.com/acme/zuse/pull/123".into()],
            files_autosave_enabled: true,
            files_autosave_delay_ms: 1_500,
            files_word_wrap: true,
            terminal_font_family: crate::typography::UiFontFamily::Installed("Menlo".into()),
            terminal_font_size: 15.0,
            code_font_family: crate::typography::UiFontFamily::Geist,
            code_font_size: 11.0,
            files_show_all: true,
            closed_thread_conversations: HashMap::from([(
                "thread".into(),
                vec!["closed-conversation".into()],
            )]),
            cloud_workspace_agents: vec![CloudWorkspaceAgent {
                workspace_id: "workspace".into(),
                agent: "codex".into(),
            }],
            synced_folder_app: Some("terminal".into()),
            accent: zuse_theme::AccentSelection::Preset(zuse_theme::AccentPreset::Cyan),
            surface: zuse_theme::SurfacePreference::Frosted,
            new_thread_composer_background: Some(NewThreadComposerBackground {
                path: "/tmp/zuse/new-thread-background.png".into(),
                name: "background.png".into(),
                adjustment: NewThreadBackgroundAdjustment {
                    focal_x: 0.25,
                    focal_y: 0.75,
                    zoom: 1.8,
                    ..Default::default()
                },
            }),
            wallpaper_folder: Some("/tmp/wallpapers".into()),
            wallpaper_source: Some("/tmp/wallpapers/background.png".into()),
            wallpaper_history: vec!["/tmp/wallpapers/background.png".into()],
            wallpaper_theme_colors: false,
            wallpaper_color: None,
            new_thread_background_effect: NewThreadBackgroundEffect::Scanlines,
            wallpaper_look: WallpaperLook {
                blur: 4,
                opacity: 75,
                ..WallpaperLook::default()
            },
            reduce_motion: crate::motion::ReduceMotion::On,
            pause_animations_in_background: true,
            legacy_accent_color: None,
        };
        settings.save(dir.path()).unwrap();
        let json = std::fs::read_to_string(UiSettings::path(dir.path())).unwrap();
        assert!(json.contains(r#""diffWrap": true"#));
        assert_eq!(UiSettings::load(dir.path()), settings);
        assert!(json.contains(r#""codeFencesFitContent": true"#));
        assert!(json.contains(r#""openWebLinksInZuse": false"#));
        assert!(json.contains(r#""runnerGameEnabled": false"#));
        assert!(json.contains(r#""newThreadBackgroundEffect": "scanlines""#));
        assert!(json.contains(r#""focalX": 0.25"#));
        assert!(json.contains(r#""focalY": 0.75"#));
        assert!(json.contains(r#""zoom": 1.8"#));
        assert!(json.contains(r#""reduceMotion": "on""#));
        assert!(json.contains(r#""pauseAnimationsInBackground": true"#));
        assert!(json.contains(r#""terminalFontFamily": "installed:Menlo""#));
        assert!(json.contains(r#""terminalFontSize": 15.0"#));
        assert!(json.contains(r#""codeFontFamily": "geistSans""#));
        assert!(json.contains(r#""codeFontSize": 11.0"#));
    }

    #[test]
    fn runner_game_stays_on_for_settings_files_from_before_the_toggle() {
        // A file written before `runnerGameEnabled` existed keeps the game.
        let legacy: UiSettings = serde_json::from_str(r#"{"sidebarWidth":300}"#).unwrap();
        assert!(legacy.runner_game_enabled);
    }

    #[test]
    fn stale_revision_cannot_be_considered_the_latest_save() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = SettingsStore {
            current: UiSettings::default(),
            data_dir: dir.path().to_path_buf(),
            revision: 0,
            saved_revision: 0,
            code_fences_generation: 0,
            save_task: None,
        };

        store.current.sidebar_width = 300.0;
        store.revision += 1;
        let (stale, stale_revision) = store.snapshot();

        store.current.ui_font_family = crate::typography::UiFontFamily::Installed("Arial".into());
        store.revision += 1;
        stale.save(dir.path()).unwrap();
        assert!(!store.mark_saved(stale_revision));

        let (latest, latest_revision) = store.snapshot();
        latest.save(dir.path()).unwrap();
        assert!(store.mark_saved(latest_revision));
        let reloaded = UiSettings::load(dir.path());
        assert_eq!(reloaded.sidebar_width, 300.0);
        assert_eq!(
            reloaded.ui_font_family,
            crate::typography::UiFontFamily::Installed("Arial".into())
        );
    }

    #[test]
    fn transcript_width_loads_legacy_defaults_and_normalizes_persisted_values() {
        let legacy: UiSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.transcript_width, 736.0);
        for (value, expected) in [
            (100.0, 560.0),
            (2000.0, 1200.0),
            (745.0, 752.0),
            (f32::NAN, 736.0),
        ] {
            let settings = UiSettings {
                transcript_width: value,
                ..Default::default()
            }
            .clamped();
            assert_eq!(settings.transcript_width, expected);
        }
        let dir = tempfile::tempdir().unwrap();
        let settings = UiSettings {
            transcript_width: 1024.0,
            ..Default::default()
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(UiSettings::load(dir.path()).transcript_width, 1024.0);
    }

    #[test]
    fn code_fence_generation_tracks_every_mode_transition_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = SettingsStore {
            current: UiSettings::default(),
            data_dir: dir.path().to_path_buf(),
            revision: 0,
            saved_revision: 0,
            code_fences_generation: 0,
            save_task: None,
        };

        assert!(store.update_current(|settings| settings.sidebar_width = 300.0));
        assert_eq!(store.code_fences_generation, 0);

        assert!(store.update_current(|settings| settings.code_fences_fit_content = true));
        assert_eq!(store.code_fences_generation, 1);
        assert!(store.update_current(|settings| settings.code_fences_fit_content = false));
        assert_eq!(store.code_fences_generation, 2);

        assert!(!store.update_current(|settings| settings.code_fences_fit_content = false));
        assert_eq!(store.code_fences_generation, 2);
    }

    /// A settings file written before light mode existed has no `appearance`
    /// key; it must load as "follow the OS" rather than failing the whole parse
    /// and resetting every other preference to defaults.
    #[test]
    fn settings_without_appearance_default_to_system() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"sidebarWidth": 300, "soundEnabled": false}"#,
        )
        .unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(loaded.appearance, crate::appearance::AppearanceMode::System);
        assert_eq!(
            loaded.browser_appearance,
            crate::appearance::AppearanceMode::System
        );
        assert_eq!(loaded.browser_zoom, BROWSER_ZOOM_DEFAULT);
        assert_eq!(loaded.accent, zuse_theme::AccentSelection::ThemeDefault);
        assert_eq!(loaded.surface, zuse_theme::SurfacePreference::ThemeDefault);
        assert_eq!(loaded.sidebar_width, 300.0);
        assert!(loaded.sidebar_pinned_session_ids_by_profile.is_empty());
        assert!(!loaded.sound_enabled, "other keys still parse");
        assert!(loaded.sound_completion_enabled);
        assert!(loaded.sound_input_enabled);
        assert!(loaded.sound_attention_enabled);
        assert_eq!(
            loaded.files_autosave_delay_ms,
            FILES_AUTOSAVE_DELAY_DEFAULT_MS
        );
        assert!(!loaded.files_autosave_enabled);
        assert!(!loaded.files_word_wrap);
        assert_eq!(
            loaded.code_font_size,
            crate::typography::CODE_FONT_SIZE_DEFAULT
        );
        assert_eq!(
            loaded.terminal_font_size,
            crate::typography::TERMINAL_FONT_SIZE_DEFAULT
        );
        assert!(!loaded.files_show_all);
        assert!(
            loaded.notifications_enabled,
            "pre-banner files default banners on"
        );
        assert!(
            loaded.notifications_background_only,
            "pre-banner files default background-only on"
        );
        assert!(
            !loaded.escape_stops_active_agent,
            "preference files default Escape stopping off"
        );
        assert_eq!(
            loaded.git_history_columns,
            GitHistoryColumns::default(),
            "pre-column files show the complete History table"
        );
        assert_eq!(
            loaded.git_history_column_widths,
            GitHistoryColumnWidths::default(),
            "pre-resize files use the original History column widths"
        );
        assert_eq!(
            loaded.git_history_column_order,
            GitHistoryColumnOrder::default(),
            "pre-reorder files use the original History column order"
        );
        assert_eq!(
            loaded.git_history_author_display,
            GitHistoryAuthorDisplay::Avatar,
            "pre-author-display files default to avatars"
        );
    }

    #[test]
    fn session_sound_preferences_round_trip_and_gate_each_event() {
        let settings = UiSettings {
            sound_enabled: true,
            sound_completion_enabled: false,
            sound_input_enabled: true,
            sound_attention_enabled: false,
            ..Default::default()
        };
        assert!(!settings.session_sound_enabled(crate::sound::Sound::Done));
        assert!(settings.session_sound_enabled(crate::sound::Sound::Request));
        assert!(!settings.session_sound_enabled(crate::sound::Sound::Attention));

        let value = serde_json::to_value(&settings).unwrap();
        let restored: UiSettings = serde_json::from_value(value).unwrap();
        assert_eq!(restored, settings);

        let muted = UiSettings {
            sound_enabled: false,
            ..settings
        };
        assert!(!muted.session_sound_enabled(crate::sound::Sound::Request));
    }

    #[test]
    fn legacy_accent_color_migrates_to_an_explicit_preset() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(UiSettings::path(dir.path()), r#"{"accentColor":"cyan"}"#).unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(
            loaded.accent,
            zuse_theme::AccentSelection::Preset(zuse_theme::AccentPreset::Cyan)
        );
        loaded.save(dir.path()).unwrap();
        let saved = std::fs::read_to_string(UiSettings::path(dir.path())).unwrap();
        assert!(!saved.contains("accentColor"));
    }

    #[test]
    fn browser_zoom_snaps_and_steps_through_offered_levels() {
        assert_eq!(browser_zoom_level(0), 25);
        assert_eq!(browser_zoom_level(104), 100);
        assert_eq!(browser_zoom_level(1000), 300);
        assert_eq!(browser_zoom_step(100, 1), 110);
        assert_eq!(browser_zoom_step(100, -1), 90);
        assert_eq!(browser_zoom_step(300, 1), 300);
        assert_eq!(browser_zoom_step(25, -1), 25);
    }

    #[test]
    fn unsupported_ui_font_size_snaps_to_the_nearest_choice() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"uiFontSize": 19, "soundEnabled": false}"#,
        )
        .unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(loaded.ui_font_size.pixels(), 18.0);
        assert!(!loaded.sound_enabled);
    }

    #[test]
    fn unknown_ui_font_falls_back_without_resetting_settings() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"sidebarWidth": 300, "uiFontFamily": "futureSans"}"#,
        )
        .unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(
            loaded.ui_font_family,
            crate::typography::UiFontFamily::default()
        );
        assert_eq!(loaded.sidebar_width, 300.0);
    }

    #[test]
    fn missing_and_corrupt_files_yield_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(UiSettings::load(dir.path()), UiSettings::default());
        std::fs::write(UiSettings::path(dir.path()), "{not json").unwrap();
        assert_eq!(UiSettings::load(dir.path()), UiSettings::default());
    }

    fn signed_in(user_id: &str, org_id: Option<&str>) -> AuthState {
        AuthState::SignedIn {
            user: zuse_protocol::UserProfile {
                id: user_id.to_string(),
                email: format!("{user_id}@example.com"),
                name: None,
            },
            org_id: org_id.map(str::to_string),
        }
    }

    #[test]
    fn sidebar_pin_profile_keys_include_the_full_workspace_identity() {
        assert_eq!(
            sidebar_pin_profile_key(Some(WorkspaceScope::Local), None, None).as_deref(),
            Some("local")
        );
        assert_eq!(
            sidebar_pin_profile_key(
                Some(WorkspaceScope::Synced),
                Some(&signed_in("user-1", Some("org-1"))),
                None,
            )
            .as_deref(),
            Some("synced:org-1:user-1")
        );
        assert_eq!(
            sidebar_pin_profile_key(
                Some(WorkspaceScope::Development),
                Some(&signed_in("dev-user@dev-org-2", None)),
                Some("ignored-org"),
            )
            .as_deref(),
            Some("development:dev-org-2:dev-user")
        );
        assert_eq!(
            sidebar_pin_profile_key(
                Some(WorkspaceScope::Development),
                Some(&signed_in("dev-user", None)),
                Some("configured-org"),
            )
            .as_deref(),
            Some("development:configured-org:dev-user")
        );
    }

    #[test]
    fn sidebar_pin_profile_key_waits_for_a_complete_remote_identity() {
        assert_eq!(
            sidebar_pin_profile_key(Some(WorkspaceScope::Synced), None, None),
            None
        );
        assert_eq!(
            sidebar_pin_profile_key(
                Some(WorkspaceScope::Synced),
                Some(&signed_in("user-1", None)),
                None,
            ),
            None
        );
        assert_eq!(
            sidebar_pin_profile_key(Some(WorkspaceScope::Development), None, None),
            None
        );
    }

    #[test]
    fn files_panel_width_defaults_roundtrips_and_clamps() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(UiSettings::path(dir.path()), r#"{"sidebarWidth":256}"#).unwrap();
        assert_eq!(
            UiSettings::load(dir.path()).files_panel_width,
            FILES_PANEL_DEFAULT
        );
        for (value, expected) in [
            (310.0, 310.0),
            (1.0, FILES_PANEL_MIN),
            (900.0, FILES_PANEL_MAX),
            (f32::NAN, FILES_PANEL_DEFAULT),
        ] {
            let settings = UiSettings {
                files_panel_width: value,
                ..Default::default()
            }
            .clamped();
            assert_eq!(settings.files_panel_width, expected);
            let encoded = serde_json::to_string(&settings).unwrap();
            let decoded: UiSettings = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded.files_panel_width, expected);
        }
    }

    #[test]
    fn loaded_values_are_clamped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"sidebarWidth": 10000, "rightPaneWidth": 1}"#,
        )
        .unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(loaded.sidebar_width, SIDEBAR_MAX);
        assert_eq!(loaded.right_pane_width, RIGHT_PANE_MIN);
        assert!(!loaded.code_fences_fit_content);
        assert_eq!(
            UiSettings {
                sidebar_width: 1.0,
                ..Default::default()
            }
            .clamped()
            .sidebar_width,
            SIDEBAR_MIN
        );
        assert_eq!(
            UiSettings {
                files_autosave_delay_ms: 1,
                ..Default::default()
            }
            .clamped()
            .files_autosave_delay_ms,
            FILES_AUTOSAVE_DELAY_MIN_MS
        );
        assert_eq!(
            UiSettings {
                code_font_size: 100.0,
                ..Default::default()
            }
            .clamped()
            .code_font_size,
            crate::typography::FONT_SIZE_MAX
        );
        assert_eq!(
            UiSettings {
                terminal_font_size: 1.0,
                ..Default::default()
            }
            .clamped()
            .terminal_font_size,
            crate::typography::FONT_SIZE_MIN
        );
        assert_eq!(
            UiSettings {
                code_font_size: f32::NAN,
                ..Default::default()
            }
            .clamped()
            .code_font_size,
            crate::typography::CODE_FONT_SIZE_DEFAULT
        );
    }

    #[test]
    fn legacy_files_editor_font_size_becomes_the_code_font_size() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"filesEditorFontSize": 15.0}"#,
        )
        .unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(loaded.code_font_size, 15.0);
        assert_eq!(
            loaded.terminal_font_size,
            crate::typography::TERMINAL_FONT_SIZE_DEFAULT
        );
    }

    #[test]
    fn git_history_column_widths_are_clamped_and_nan_heals() {
        let widths = GitHistoryColumnWidths {
            author: 10_000.0,
            date: f32::NAN,
            sha: 1.0,
        }
        .clamped();
        assert_eq!(widths.author, GitHistoryColumnWidths::AUTHOR_MAX);
        assert_eq!(widths.date, GitHistoryColumnWidths::default().date);
        assert_eq!(widths.sha, GitHistoryColumnWidths::SHA_MIN);
    }

    #[test]
    fn git_history_column_order_deduplicates_and_restores_missing_columns() {
        let order = GitHistoryColumnOrder(vec![
            GitHistoryColumn::Sha,
            GitHistoryColumn::Sha,
            GitHistoryColumn::Author,
        ])
        .normalized();
        assert_eq!(
            order,
            GitHistoryColumnOrder(vec![
                GitHistoryColumn::Sha,
                GitHistoryColumn::Author,
                GitHistoryColumn::Date,
            ])
        );
    }

    #[test]
    fn large_right_pane_width_is_preserved() {
        let loaded = UiSettings {
            right_pane_width: 2400.0,
            ..Default::default()
        }
        .clamped();
        assert_eq!(loaded.right_pane_width, 2400.0);
    }

    #[test]
    fn legacy_panel_defaults_migrate_and_custom_shortcuts_survive() {
        let dir = tempfile::tempdir().unwrap();
        for (sidebar, right, expected_sidebar, expected_right) in [
            ("mod-s", "mod-b", "mod-b", "mod-alt-b"),
            ("mod-shift-x", "mod-alt-b", "mod-shift-x", "mod-alt-b"),
        ] {
            std::fs::write(
                UiSettings::path(dir.path()),
                serde_json::json!({
                    "keymap": {"toggleSidebar": sidebar, "toggleChanges": right}
                })
                .to_string(),
            )
            .unwrap();
            let settings = UiSettings::load(dir.path());
            assert_eq!(settings.keymap.toggle_sidebar, expected_sidebar);
            assert_eq!(settings.keymap.toggle_changes, expected_right);
            assert_eq!(settings.keymap.save_file, "mod-s");
        }
        // Once the new map has been saved, old chords can be assigned deliberately.
        let mut settings = UiSettings::default();
        settings.keymap.save_file = "mod-shift-s".into();
        settings.keymap.toggle_sidebar = "mod-s".into();
        settings.save(dir.path()).unwrap();
        assert_eq!(UiSettings::load(dir.path()).keymap, settings.keymap);
    }

    #[test]
    fn legacy_migration_reserves_custom_chords_and_survives_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        for (custom, expected_save) in [
            ("mod-s", "mod-shift-s"),
            ("mod-b", "mod-s"),
            ("mod-r", "mod-s"),
        ] {
            std::fs::write(UiSettings::path(dir.path()), serde_json::json!({
                "keymap": {"toggleSidebar": "mod-shift-b", "toggleChanges": "mod-b", "newSession": custom}
            }).to_string()).unwrap();
            let loaded = UiSettings::load(dir.path());
            assert_eq!(loaded.keymap.new_session, custom);
            assert_eq!(loaded.keymap.toggle_sidebar, "mod-shift-b");
            assert_eq!(loaded.keymap.save_file, expected_save);
            assert!(conflicted_shortcuts(&loaded.keymap).is_empty());
            loaded.save(dir.path()).unwrap();
            assert_eq!(UiSettings::load(dir.path()).keymap, loaded.keymap);
        }
        // If every candidate is already custom-bound, leave the new action
        // unbound rather than steal a working shortcut from another action.
        std::fs::write(UiSettings::path(dir.path()), serde_json::json!({
            "keymap": {"toggleSidebar": "mod-shift-s", "newSession": "mod-s", "toggleChanges": "mod-r"}
        }).to_string()).unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(loaded.keymap.save_file, "");
        assert_eq!(loaded.keymap.new_session, "mod-s");
        assert!(conflicted_shortcuts(&loaded.keymap).is_empty());
    }

    #[test]
    fn model_picker_leaves_mod_slash_to_the_shortcuts_panel() {
        use keybindings::Command;
        let migrate = |json: serde_json::Value| {
            let mut keymap: KeymapConfig = serde_json::from_value(json).unwrap();
            keymap.align_desktop_defaults();
            keymap
        };
        // An untouched model picker from an older version follows the move.
        let keymap =
            migrate(serde_json::json!({"desktopDefaultsVersion":1,"openModelPicker":"mod-/"}));
        assert_eq!(
            keymap.get(ShortcutId::Desktop(Command::OpenModelPicker)),
            "alt-p"
        );
        assert_eq!(
            keymap.get(ShortcutId::Desktop(Command::ShowShortcuts)),
            "mod-/"
        );
        assert!(conflicted_shortcuts(&keymap).is_empty());
        // A custom combo is kept, and later versions are left alone.
        let keymap =
            migrate(serde_json::json!({"desktopDefaultsVersion":1,"openModelPicker":"mod-alt-m"}));
        assert_eq!(
            keymap.get(ShortcutId::Desktop(Command::OpenModelPicker)),
            "mod-alt-m"
        );
        let keymap =
            migrate(serde_json::json!({"desktopDefaultsVersion":2,"openModelPicker":"mod-/"}));
        assert_eq!(keymap.open_model_picker, "mod-/");
        // Rebinding the desktop command writes the legacy field.
        let mut keymap = KeymapConfig::default();
        keymap.set(
            ShortcutId::Desktop(Command::OpenModelPicker),
            "alt-m".into(),
        );
        assert_eq!(keymap.open_model_picker, "alt-m");
        assert_eq!(
            ShortcutId::OpenModelPicker.canonical(),
            ShortcutId::Desktop(Command::OpenModelPicker)
        );
    }

    #[test]
    fn chat_shortcut_defaults_are_conflict_free_on_both_platforms() {
        use keybindings::Command;
        for mac in [true, false] {
            let combos: Vec<_> = ShortcutId::ALL
                .into_iter()
                .filter(|id| id.available() && id.key_context().is_none())
                .map(|id| platform_combo_on(mac, id.default_combo_on(mac)))
                .filter(|combo| !combo.is_empty())
                .collect();
            let unique: std::collections::HashSet<_> = combos.iter().collect();
            assert_eq!(unique.len(), combos.len(), "mac={mac}: {combos:?}");
        }
        assert_eq!(
            ShortcutId::Desktop(Command::ToggleToolDetails).default_combo_on(true),
            "ctrl-o"
        );
        assert_eq!(
            ShortcutId::Desktop(Command::ToggleTaskList).default_combo_on(false),
            "mod-shift-t"
        );
        assert!(conflicted_shortcuts(&KeymapConfig::default()).is_empty());
    }

    #[test]
    fn composer_default_upgrade_keeps_existing_app_bindings() {
        use keybindings::Command;
        let mut keymap: KeymapConfig = serde_json::from_value(serde_json::json!({
            "desktopDefaultsVersion": 2, "newSession": "mod-s", "saveFile": "mod-shift-s"
        }))
        .unwrap();
        keymap.align_desktop_defaults();
        assert_eq!(keymap.new_session, "mod-s");
        assert_eq!(keymap.save_file, "mod-shift-s");
        // Off macOS the stash default (Ctrl+S) collides with the kept New session
        // binding and is cleared; on macOS it is a different key and survives.
        let stash = if cfg!(target_os = "macos") {
            "ctrl-s"
        } else {
            ""
        };
        assert_eq!(
            keymap.get(ShortcutId::Desktop(Command::ComposerStash)),
            stash
        );
        assert!(conflicted_shortcuts(&keymap).is_empty());
        let mut restored: KeymapConfig =
            serde_json::from_value(serde_json::to_value(&keymap).unwrap()).unwrap();
        restored.align_desktop_defaults();
        assert_eq!(restored, keymap);
    }

    #[test]
    fn every_shortcut_default_is_unique_and_bindable() {
        // A new shortcut must not ship in conflict with an existing one, and
        // its default must parse on this platform.
        assert!(conflicted_shortcuts(&KeymapConfig::default()).is_empty());
        for id in ShortcutId::ALL {
            assert!(
                gpui::Keystroke::parse(&platform_combo(id.default_combo())).is_ok(),
                "{:?} default combo does not parse",
                id
            );
        }
    }

    #[test]
    fn combo_recording() {
        // How this platform spells a recorded ctrl (see `combo_from_keystroke_on`).
        let ctrl_combo = |suffix: &str| {
            if cfg!(target_os = "macos") {
                format!("ctrl-{suffix}")
            } else {
                format!("mod-{suffix}")
            }
        };
        assert_eq!(
            combo_from_keystroke(true, false, false, false, "s"),
            Some(ctrl_combo("s"))
        );
        assert_eq!(
            combo_from_keystroke(false, false, false, true, "s"),
            Some("mod-s".into())
        );
        assert_eq!(
            combo_from_keystroke(true, false, true, false, "tab"),
            Some(ctrl_combo("shift-tab"))
        );
        assert_eq!(
            combo_from_keystroke(true, true, true, false, "K"),
            Some(ctrl_combo("alt-shift-k"))
        );
        // Plain keys record without modifiers (Esc is filtered by the caller).
        assert_eq!(
            combo_from_keystroke(false, false, false, false, "f5"),
            Some("f5".into())
        );
        // Bare modifier presses record nothing.
        assert_eq!(
            combo_from_keystroke(true, false, false, false, "ctrl"),
            None
        );
        assert_eq!(
            combo_from_keystroke(false, false, true, false, "shift"),
            None
        );
        assert_eq!(combo_from_keystroke(false, false, false, false, ""), None);
    }

    #[test]
    fn every_default_is_spelled_the_way_the_recorder_spells_it() {
        // The invariant `default_combo_on` documents. Checked for BOTH
        // platforms because the hazard only exists off macOS, so a single-OS
        // CI run would never see it.
        for mac in [true, false] {
            for id in ShortcutId::ALL {
                let combo = id.default_combo_on(mac);
                if combo.is_empty() {
                    continue;
                }
                // Via the platform spelling, where modifier names are
                // unambiguous, so the decode can't inherit the bug it checks.
                let bound = platform_combo_on(mac, combo);
                let mut parts: Vec<&str> = bound.split('-').collect();
                let key = parts.pop().expect("a combo always ends in a key");
                let recorded = combo_from_keystroke_on(
                    mac,
                    parts.contains(&"ctrl"),
                    parts.contains(&"alt"),
                    parts.contains(&"shift"),
                    parts.contains(&"cmd"),
                    key,
                );
                assert_eq!(
                    recorded.as_deref(),
                    Some(combo),
                    "{} default {combo:?} is unreachable from the recorder (mac={mac})",
                    id.label()
                );
            }
        }
    }

    #[test]
    fn conflict_detection() {
        let mut keymap = KeymapConfig::default();
        assert!(conflicted_shortcuts(&keymap).is_empty());
        keymap.set(ShortcutId::ToggleChanges, "mod-b".into());
        let conflicts = conflicted_shortcuts(&keymap);
        assert!(conflicts.contains(&ShortcutId::ToggleSidebar.canonical()));
        assert!(conflicts.contains(&ShortcutId::ToggleChanges.canonical()));
        assert!(!conflicts.contains(&ShortcutId::ToggleTerminal.canonical()));
        keymap.reset(ShortcutId::ToggleChanges);
        assert!(conflicted_shortcuts(&keymap).is_empty());
    }

    #[test]
    fn combo_translation() {
        let primary = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        assert_eq!(platform_combo("mod-s"), format!("{primary}-s"));
        assert_eq!(platform_combo("alt-f4"), "alt-f4");
        let display_primary = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        assert_eq!(
            display_combo("mod-shift-s"),
            format!("{display_primary}+Shift+S")
        );
        assert_eq!(display_combo("f5"), "F5");
        assert_eq!(display_combo_on(true, "mod-alt-up"), "Cmd+Opt+Up");
        assert_eq!(display_combo_on(false, "mod-alt-up"), "Ctrl+Alt+Up");
        // Literal ctrl passes through untouched — the macOS spelling of
        // session cycling.
        assert_eq!(platform_combo("ctrl-shift-tab"), "ctrl-shift-tab");
        assert_eq!(display_combo("ctrl-shift-tab"), "Ctrl+Shift+Tab");
    }

    #[test]
    fn jump_slots_get_set_and_reset() {
        let mut keymap = KeymapConfig::default();
        assert_eq!(keymap.get(ShortcutId::JumpSession(0)), "");
        assert_eq!(keymap.get(ShortcutId::JumpSession(8)), "");
        // Past the last slot there is no shortcut, not a panic.
        assert_eq!(keymap.get(ShortcutId::JumpSession(9)), "");
        assert_eq!(ShortcutId::JumpSession(9).jump_slot(), None);
        assert_eq!(ShortcutId::JumpSession(0).jump_slot(), Some(0));
        assert_eq!(ShortcutId::ArchiveSession.jump_slot(), None);

        keymap.set(ShortcutId::JumpSession(2), "mod-alt-3".into());
        assert_eq!(keymap.get(ShortcutId::JumpSession(2)), "mod-alt-3");
        keymap.reset(ShortcutId::JumpSession(2));
        assert_eq!(keymap.get(ShortcutId::JumpSession(2)), "");
        // A write past the last slot is dropped, and grows nothing.
        keymap.set(ShortcutId::JumpSession(9), "mod-0".into());
        assert_eq!(keymap.jump_session.len(), JUMP_SLOTS);
    }

    #[test]
    fn short_or_long_jump_lists_heal_to_the_slot_count() {
        // Short: surviving entries keep their slot, the rest take defaults.
        let mut keymap = KeymapConfig {
            jump_session: vec!["mod-alt-1".into()],
            ..KeymapConfig::default()
        };
        keymap.heal_jump_slots();
        assert_eq!(keymap.jump_session.len(), JUMP_SLOTS);
        assert_eq!(keymap.get(ShortcutId::JumpSession(0)), "mod-alt-1");
        assert_eq!(keymap.get(ShortcutId::JumpSession(1)), "");

        // Long: the tail is dropped.
        let mut keymap = KeymapConfig {
            jump_session: (0..20).map(|i| format!("mod-{i}")).collect(),
            ..KeymapConfig::default()
        };
        keymap.heal_jump_slots();
        assert_eq!(keymap.jump_session.len(), JUMP_SLOTS);

        // Absent: the whole list comes back.
        let mut keymap = KeymapConfig {
            jump_session: Vec::new(),
            ..KeymapConfig::default()
        };
        keymap.heal_jump_slots();
        assert_eq!(keymap.jump_session, KeymapConfig::default().jump_session);
    }

    #[test]
    fn a_malformed_jump_list_heals_without_losing_other_settings() {
        // Healing happens on load, so an odd jumpSession must not cost the
        // user their sidebar width or their other combos.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"sidebarWidth": 300, "keymap": {"toggleSidebar": "mod-shift-x", "jumpSession": ["mod-alt-1", "mod-alt-2"]}}"#,
        )
        .unwrap();
        let loaded = UiSettings::load(dir.path());
        assert_eq!(loaded.sidebar_width, 300.0);
        assert_eq!(loaded.keymap.get(ShortcutId::ToggleSidebar), "mod-shift-x");
        assert_eq!(loaded.keymap.get(ShortcutId::JumpSession(0)), "mod-alt-1");
        assert_eq!(loaded.keymap.get(ShortcutId::JumpSession(8)), "");
        assert_eq!(loaded.keymap.jump_session.len(), JUMP_SLOTS);
    }

    #[test]
    fn legacy_modifier_enter_shortcut_heals_without_losing_other_customizations() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"keymap": {"newSession": "mod-enter", "toggleSidebar": "mod-shift-x"}}"#,
        )
        .unwrap();

        let loaded = UiSettings::load(dir.path());
        assert_eq!(
            loaded.keymap.get(ShortcutId::NewSession),
            ShortcutId::NewSession.default_combo()
        );
        assert_eq!(loaded.keymap.get(ShortcutId::ToggleSidebar), "mod-shift-x");
    }

    #[test]
    fn jump_hints_need_an_exact_modifier_match() {
        let mut keymap = KeymapConfig::default();
        assert!(!jump_hints_visible(&keymap, true, false, false));
        for slot in 0..JUMP_SLOTS {
            keymap.set(ShortcutId::JumpSession(slot), format!("mod-{}", slot + 1));
        }
        // Mod alone matches mod-1..9.
        assert!(jump_hints_visible(&keymap, true, false, false));
        // Extra modifiers are a different chord (Cmd+Shift+4 screenshots).
        assert!(!jump_hints_visible(&keymap, true, false, true));
        assert!(!jump_hints_visible(&keymap, true, true, false));
        // Nothing held, nothing shown.
        assert!(!jump_hints_visible(&keymap, false, false, false));
        // Alt alone is not a jump modifier by default.
        assert!(!jump_hints_visible(&keymap, false, true, false));

        // Rebinding moves the trigger with it.
        let mut rebound = KeymapConfig::default();
        for slot in 0..JUMP_SLOTS {
            rebound.set(ShortcutId::JumpSession(slot), format!("mod-alt-{slot}"));
        }
        assert!(!jump_hints_visible(&rebound, true, false, false));
        assert!(jump_hints_visible(&rebound, true, true, false));

        // A jump combo with no modifiers must not pin the overlay open.
        let mut bare = KeymapConfig::default();
        bare.set(ShortcutId::JumpSession(0), "f5".into());
        assert!(!jump_hints_visible(&bare, false, false, false));
    }

    #[test]
    fn badge_combos_use_mac_glyphs_and_linux_text() {
        // macOS: glyphs in canonical ⌃⌥⇧⌘ order, no separators — the model
        // picker's ⌘N chip form.
        assert_eq!(badge_combo_on(true, "mod-2"), "⌘2");
        assert_eq!(badge_combo_on(true, "mod-shift-a"), "⇧⌘A");
        assert_eq!(badge_combo_on(true, "mod-alt-3"), "⌥⌘3");
        // A literal ctrl segment (macOS recorder spelling) is ⌃.
        assert_eq!(badge_combo_on(true, "ctrl-tab"), "⌃Tab");
        // Elsewhere the textual form stands.
        assert_eq!(badge_combo_on(false, "mod-2"), "Ctrl+2");
        assert_eq!(badge_combo_on(false, "mod-shift-a"), "Ctrl+Shift+A");
    }

    #[test]
    fn combo_modifiers_reads_the_stored_form() {
        assert_eq!(combo_modifiers("mod-1"), (true, false, false));
        assert_eq!(combo_modifiers("mod-alt-shift-k"), (true, true, true));
        assert_eq!(combo_modifiers("f5"), (false, false, false));
        assert_eq!(combo_modifiers("shift-tab"), (false, false, true));
    }

    #[test]
    fn a_new_shortcut_default_yields_to_an_existing_custom_binding() {
        // Upgrade path: a file that predates the files-panel shortcut and had
        // already put its default chord on another action keeps that binding
        // and the new row arrives unbound rather than double-bound.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"keymap": {"saveFile": "mod-s", "toggleTerminal": "mod-e"}}"#,
        )
        .unwrap();
        let keymap = UiSettings::load(dir.path()).keymap;
        assert_eq!(keymap.get(ShortcutId::ToggleTerminal), "mod-e");
        assert_eq!(keymap.get(ShortcutId::ToggleFiles), "");
        assert!(conflicted_shortcuts(&keymap).is_empty());

        // With the chord free, the new row takes its default.
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"keymap": {"saveFile": "mod-s", "toggleTerminal": "mod-j"}}"#,
        )
        .unwrap();
        let keymap = UiSettings::load(dir.path()).keymap;
        assert_eq!(keymap.get(ShortcutId::ToggleFiles), "mod-e");
    }

    #[test]
    fn a_keymap_missing_newer_shortcuts_keeps_its_customizations() {
        // Upgrade path: a file from a build that predates session cycling and
        // archiving carries the user's rebinds and defaults only the new rows.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            UiSettings::path(dir.path()),
            r#"{"keymap": {"toggleSidebar": "mod-shift-x"}}"#,
        )
        .unwrap();
        let keymap = UiSettings::load(dir.path()).keymap;
        assert_eq!(keymap.get(ShortcutId::ToggleSidebar), "mod-shift-x");
        assert_eq!(keymap.get(ShortcutId::ToggleTerminal), "mod-j");
        assert_eq!(
            keymap.get(ShortcutId::NextSession),
            ShortcutId::NextSession.default_combo()
        );
        assert_eq!(keymap.get(ShortcutId::ArchiveSession), "");
    }
}

/// Commit language only after the complete current preference snapshot is durable.
/// A failed write leaves both the selected language and pending settings intact.
pub fn set_language(preference: zuse_i18n::LanguagePreference, cx: &mut App) -> io::Result<()> {
    let store = cx
        .try_global::<SettingsStore>()
        .ok_or_else(|| io::Error::other("settings are not initialized"))?;
    let mut candidate = store.current.clone();
    candidate.language = preference;
    candidate.save(&store.data_dir)?;
    let store = cx.global_mut::<SettingsStore>();
    drop(store.save_task.take());
    store.update_current(|settings| settings.language = preference);
    store.mark_saved(store.revision);
    Ok(())
}
