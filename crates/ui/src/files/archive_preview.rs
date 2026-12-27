//! Browse a ZIP in place: folders, images, PDFs and text open without ever
//! extracting anything to disk.
use super::{
    chrome,
    image_preview::{self, ImagePreview},
};
use crate::{
    composer::{ComposerInput, ComposerInputEvent},
    file_icons::{self, FileIconIdentity},
    icons, popover,
    theme::Theme,
};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, KeyDownEvent, ListAlignment, ListState, Render,
    ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, Window, div,
    prelude::*, px,
};
use std::{
    collections::{HashMap, HashSet},
    io::{Cursor, Read, Seek},
    path::PathBuf,
    sync::Arc,
};
use zuse_viewport::privacy::SensitiveText;

const MAX_ENTRIES: usize = 10_000;
const MAX_MEDIA: u64 = 32 << 20;
const MAX_TEXT: u64 = 512 << 10;
const ROW_HEIGHT: f32 = 36.0;
/// Short listings are quicker to scan than to search.
const SEARCH_FROM: usize = 10;

/// Where the archive's bytes are: this disk, or a copy read from the
/// computer that owns the file.
#[derive(Clone)]
pub(super) enum Source {
    File(PathBuf),
    Memory(Arc<Vec<u8>>),
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => a == b,
            (Self::Memory(a), Self::Memory(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

struct Shared(Arc<Vec<u8>>);
impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

trait Reader: Read + Seek {}
impl<T: Read + Seek> Reader for T {}

/// Which revision of a file on disk was listed. An entry's index only means
/// something in that revision.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: Option<std::time::SystemTime>,
    /// Device and inode, which a replaced file changes even within the
    /// clock's resolution.
    #[cfg(unix)]
    file: (u64, u64),
}

impl Stamp {
    fn of(file: &std::fs::File) -> Option<Self> {
        let metadata = file.metadata().ok()?;
        Some(Self {
            size: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            file: {
                use std::os::unix::fs::MetadataExt as _;
                (metadata.dev(), metadata.ino())
            },
        })
    }
}

type Archive = zip::ZipArchive<Box<dyn Reader>>;

impl Source {
    fn open_file(path: &std::path::Path) -> Result<std::fs::File, String> {
        std::fs::File::open(path).map_err(|_| "This file is no longer available.".to_string())
    }

    /// The archive, and its revision when it can change underneath us.
    fn open(&self) -> Result<(Archive, Option<Stamp>), String> {
        let (reader, stamp): (Box<dyn Reader>, _) = match self {
            Self::File(path) => {
                let file = Self::open_file(path)?;
                let stamp = Stamp::of(&file);
                (Box::new(file), stamp)
            }
            Self::Memory(bytes) => (Box::new(Cursor::new(Shared(bytes.clone()))), None),
        };
        let archive = zip::ZipArchive::new(reader)
            .map_err(|_| "Could not read this ZIP archive.".to_string())?;
        Ok((archive, stamp))
    }

    fn is_at(&self, stamp: &Option<Stamp>) -> bool {
        match self {
            Self::File(path) => std::fs::File::open(path)
                .is_ok_and(|file| stamp.is_some() && Stamp::of(&file) == *stamp),
            Self::Memory(_) => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    index: usize,
    path: String,
    size: u64,
    directory: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Folder { path: String, items: usize },
    File(Entry),
}

impl Row {
    fn path(&self) -> &str {
        match self {
            Self::Folder { path, .. } => path,
            Self::File(entry) => &entry.path,
        }
    }
}

struct Listing {
    /// Every entry under a clean relative path.
    entries: Vec<Entry>,
    /// Some entries were left out.
    partial: bool,
    stamp: Option<Stamp>,
}

fn read_entries(source: &Source) -> Result<Listing, String> {
    let (mut zip, stamp) = source.open()?;
    let mut entries = Vec::new();
    let mut partial = zip.len() > MAX_ENTRIES;
    for index in 0..zip.len().min(MAX_ENTRIES) {
        let Ok(entry) = zip.by_index_raw(index) else {
            partial = true;
            continue;
        };
        let path = entry
            .name()
            .split(['/', '\\'])
            .filter(|part| !matches!(*part, "" | "."))
            .collect::<Vec<_>>()
            .join("/");
        // Finder's bookkeeping, not files anyone put in the archive.
        if path.is_empty()
            || path.split('/').next() == Some("__MACOSX")
            || path.rsplit('/').next() == Some(".DS_Store")
        {
            continue;
        }
        entries.push(Entry {
            index,
            path,
            size: entry.size(),
            directory: entry.is_dir(),
        });
    }
    Ok(Listing {
        entries,
        partial,
        stamp,
    })
}

/// What `folder` shows: its folders, then its files. A query matches paths
/// throughout the archive instead.
fn rows(entries: &[Entry], folder: &str, query: &str) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let mut folders: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut rows = Vec::new();
    for entry in entries {
        if !query.is_empty() {
            if !entry.directory && entry.path.to_lowercase().contains(&query) {
                rows.push(Row::File(entry.clone()));
            }
            continue;
        }
        let Some(name) = (if folder.is_empty() {
            Some(entry.path.as_str())
        } else {
            entry
                .path
                .strip_prefix(folder)
                .and_then(|rest| rest.strip_prefix('/'))
        }) else {
            continue;
        };
        if let Some((directory, rest)) = name.split_once('/') {
            let child = rest.split('/').next().unwrap_or(rest);
            folders.entry(directory).or_default().insert(child);
        } else if entry.directory {
            folders.entry(name).or_default();
        } else {
            rows.push(Row::File(entry.clone()));
        }
    }
    rows.extend(folders.into_iter().map(|(name, children)| Row::Folder {
        path: join(folder, name),
        items: children.len(),
    }));
    rows.sort_by_cached_key(|row| {
        (
            matches!(row, Row::File(_)),
            row.path().to_lowercase(),
            row.path().to_owned(),
        )
    });
    rows
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn file_size(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if size < 1024.0 {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.0;
    }
    format!("{size:.1} TB")
}

fn items(count: usize) -> String {
    format!("{count} {}", if count == 1 { "item" } else { "items" })
}

enum Content {
    Media(Vec<u8>),
    Text(String),
}

/// [`read_entry`] from the listed revision only: `None` once the archive has
/// changed, before or while reading.
fn read_listed_entry(
    source: &Source,
    stamp: &Option<Stamp>,
    entry: &Entry,
) -> Option<Result<Content, String>> {
    let content = source.is_at(stamp).then(|| read_entry(source, entry))?;
    source.is_at(stamp).then_some(content)
}

/// Inflate one entry, trusting the bytes read rather than its declared size.
fn read_entry(source: &Source, entry: &Entry) -> Result<Content, String> {
    let media = image_preview::supported(&entry.path);
    let limit = if media { MAX_MEDIA } else { MAX_TEXT };
    let too_large = || "This file is too large to preview inside the archive.".to_string();
    if entry.size > limit {
        return Err(if media {
            too_large()
        } else {
            "No preview for this file.".into()
        });
    }
    let (mut zip, _) = source.open()?;
    if zip
        .by_index_raw(entry.index)
        .is_ok_and(|file| file.encrypted())
    {
        return Err("This file is password protected.".into());
    }
    let mut bytes = Vec::new();
    zip.by_index(entry.index)
        .map_err(|_| "Could not read this file from the archive.".to_string())?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read this file from the archive.".to_string())?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    if media {
        return Ok(Content::Media(bytes));
    }
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => Ok(Content::Text(text)),
        _ => Err("No preview for this file.".into()),
    }
}

enum View {
    Loading,
    Media(Entity<ImagePreview>),
    Text(Arc<Vec<SharedString>>, ListState),
    Message(String),
}

pub(super) struct ArchivePreview {
    pub focus: FocusHandle,
    name: SharedString,
    source: Source,
    version: Option<String>,
    entries: Option<Vec<Entry>>,
    partial: bool,
    stamp: Option<Stamp>,
    error: Option<String>,
    folder: String,
    rows: Vec<Row>,
    /// The keyboard cursor; a pointer click opens a row without setting it.
    cursor: Option<usize>,
    opened: Option<(Entry, View)>,
    task: Option<Task<()>>,
    search: Entity<ComposerInput>,
    scroll: UniformListScrollHandle,
    scrollbar: popover::MenuScrollbarState,
    _search_events: Subscription,
}

impl popover::ScrollRailHost for ArchivePreview {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        &mut self.scrollbar
    }
    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        Some(self.scroll.0.borrow().base_handle.clone())
    }
}

impl ArchivePreview {
    pub fn new(
        path: &str,
        source: Source,
        version: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            ComposerInput::new("Search archive", cx)
                .with_single_line()
                .with_accessibility_role(gpui::Role::SearchInput)
                .with_text_metrics(crate::typography::TEXT_XS, 16.0)
        });
        let search_events = cx.subscribe_in(
            &search,
            window,
            |view: &mut Self, _, event, window, cx| match event {
                ComposerInputEvent::Edited => view.refresh_rows(cx),
                ComposerInputEvent::Submitted => view.open_result(window, cx),
                _ => {}
            },
        );
        let mut view = Self {
            focus: cx.focus_handle(),
            name: basename(path).to_owned().into(),
            source,
            version,
            entries: None,
            partial: false,
            stamp: None,
            error: None,
            folder: String::new(),
            rows: Vec::new(),
            cursor: None,
            opened: None,
            task: None,
            search,
            scroll: UniformListScrollHandle::new(),
            scrollbar: Default::default(),
            _search_events: search_events,
        };
        view.list(cx);
        view
    }

    /// Read what the archive holds now, staying in the open folder if it is
    /// still there.
    fn list(&mut self, cx: &mut Context<Self>) {
        self.opened = None;
        self.error = None;
        let source = self.source.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { read_entries(&source) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.task = None;
                match result {
                    Ok(listing) => {
                        let inside = format!("{}/", view.folder);
                        if !listing.entries.iter().any(|entry| {
                            entry.path.starts_with(&inside)
                                || (entry.directory && entry.path == view.folder)
                        }) {
                            view.folder.clear();
                        }
                        view.entries = Some(listing.entries);
                        view.partial = listing.partial;
                        view.stamp = listing.stamp;
                        view.refresh_rows(cx);
                    }
                    Err(error) => view.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Whether this view still shows `source`. A version first learned after
    /// the listing opened belongs to it.
    pub fn serves(&mut self, source: &Source, version: Option<&str>) -> bool {
        if self.version.is_none() {
            self.version = version.map(str::to_owned);
        }
        self.source == *source && (version.is_none() || self.version.as_deref() == version)
    }

    pub fn suspend(&mut self, cx: &mut Context<Self>) {
        if let Some((_, View::Media(view))) = &self.opened {
            view.update(cx, |view, cx| view.suspend(cx));
        }
    }

    fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().to_owned();
        self.rows = rows(
            self.entries.as_deref().unwrap_or_default(),
            &self.folder,
            &query,
        );
        self.cursor = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn show_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        self.opened = None;
        self.task = None;
        self.folder = folder;
        self.search.update(cx, |search, cx| search.set_text("", cx));
        self.refresh_rows(cx);
    }

    /// Leave the open file, or the folder when none is open.
    fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.opened.take().is_some() {
            self.task = None;
            cx.notify();
        } else if !self.search.read(cx).text().is_empty() || !self.folder.is_empty() {
            let folder = if self.search.read(cx).text().is_empty() {
                parent(&self.folder).to_owned()
            } else {
                self.folder.clone()
            };
            self.show_folder(folder, cx);
        } else {
            return false;
        }
        true
    }

    /// Enter in the search field opens the selected match, or the first.
    fn open_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let searching = !self.search.read(cx).text().trim().is_empty();
        if let Some(index) = self.cursor.or(searching.then_some(0)) {
            self.open_row(index, window, cx);
        }
    }

    fn open_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).cloned() else {
            return;
        };
        self.focus.focus(window, cx);
        match row {
            Row::Folder { path, .. } => self.show_folder(path, cx),
            Row::File(entry) => self.open_entry(entry, window, cx),
        }
    }

    fn open_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let (source, stamp) = (self.source.clone(), self.stamp.clone());
        self.opened = Some((entry.clone(), View::Loading));
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let reading = entry.clone();
            let result = cx
                .background_executor()
                .spawn(async move { read_listed_entry(&source, &stamp, &reading) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.task = None;
                let Some(result) = result else {
                    // This index may be another file now.
                    view.list(cx);
                    return;
                };
                let shown = match result {
                    Ok(Content::Media(bytes)) => {
                        let media = cx.new(|cx| {
                            ImagePreview::embedded(entry.path.clone(), Arc::new(bytes), cx)
                        });
                        // Zoom and page keys belong to the file now on screen.
                        if view.focus.contains_focused(window, cx) {
                            media.read(cx).focus.clone().focus(window, cx);
                        }
                        View::Media(media)
                    }
                    Ok(Content::Text(text)) => {
                        let lines: Vec<SharedString> =
                            text.lines().map(|line| line.to_owned().into()).collect();
                        let list = ListState::new(lines.len(), ListAlignment::Top, px(400.));
                        View::Text(Arc::new(lines), list)
                    }
                    Err(message) => View::Message(message),
                };
                view.opened = Some((entry, shown));
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::Focusable;
        let searching = self.search.focus_handle(cx).is_focused(window);
        if event.keystroke.modifiers != gpui::Modifiers::default() {
            return;
        }
        let handled = match event.keystroke.key.as_str() {
            "escape" => {
                self.focus.focus(window, cx);
                self.back(cx)
            }
            "backspace" | "left" if !searching => self.back(cx),
            "up" | "down" if self.opened.is_none() && !self.rows.is_empty() => {
                let last = self.rows.len() - 1;
                let next = match self.cursor {
                    None => 0,
                    Some(at) if event.keystroke.key == "up" => at.saturating_sub(1),
                    Some(at) => (at + 1).min(last),
                };
                self.cursor = Some(next);
                self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                cx.notify();
                true
            }
            "enter" | "return" | "right" if self.opened.is_none() && !searching => {
                if let Some(index) = self.cursor {
                    self.open_row(index, window, cx);
                }
                self.cursor.is_some()
            }
            _ => false,
        };
        if handled {
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn render_row(&self, index: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index) else {
            return gpui::Empty.into_any_element();
        };
        let path = row.path().to_owned();
        let name = basename(&path).to_owned();
        let searching = !self.search.read(cx).text().is_empty();
        let folder = matches!(row, Row::Folder { .. });
        let detail = match row {
            Row::Folder { items: count, .. } => items(*count),
            Row::File(entry) => file_size(entry.size),
        };
        let cursor = self.cursor == Some(index);
        div()
            .h(px(ROW_HEIGHT))
            .w_full()
            .px(px(chrome::INSET))
            .child(
                div()
                    .id(("archive-row", index))
                    .debug_selector({
                        let path = path.clone();
                        move || format!("archive-entry:{path}")
                    })
                    .role(gpui::Role::ListItem)
                    .aria_label(name.clone())
                    .h(px(ROW_HEIGHT - 2.0))
                    .w_full()
                    .px(px(10.0))
                    .rounded(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .when(cursor, |el| el.bg(crate::theme::wash(0.1)))
                    .when(!cursor, |el| {
                        el.hover(|style| style.bg(crate::theme::wash(0.055)))
                    })
                    .child(
                        div()
                            .size(px(18.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if folder {
                                icons::icon(icons::FOLDER)
                                    .size(px(17.0))
                                    .text_color(theme.text_muted)
                                    .into_any_element()
                            } else {
                                file_icons::icon(FileIconIdentity::file(&name), theme.appearance)
                                    .size(px(18.0))
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(theme.text)
                                    .child(SensitiveText::new(name)),
                            )
                            .when(searching && !parent(&path).is_empty(), |el| {
                                el.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(crate::typography::text_xs())
                                        .text_color(theme.text_faint)
                                        .child(SensitiveText::new(parent(&path).to_owned())),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(detail),
                    )
                    .child(div().size(px(12.0)).flex_none().when(folder, |el| {
                        el.child(
                            icons::icon(icons::ALT_ARROW_RIGHT)
                                .size(px(12.0))
                                .text_color(theme.text_faint),
                        )
                    }))
                    .on_click(
                        cx.listener(move |view, _, window, cx| view.open_row(index, window, cx)),
                    ),
            )
            .into_any_element()
    }

    /// Where you are: the archive, then every folder down to the open file.
    fn render_location(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let opened = self.opened.as_ref().map(|(entry, _)| entry.path.as_str());
        let current = opened.unwrap_or(&self.folder);
        let nested = !current.is_empty();
        let crumb = |index: usize, label: String, target: String, last: bool| {
            div()
                .id(("archive-crumb", index))
                .min_w_0()
                .truncate()
                .when(last, |el| el.text_color(theme.text))
                .when(!last, |el| {
                    el.cursor_pointer()
                        .role(gpui::Role::Button)
                        .text_color(theme.text_muted)
                        .hover(|style| style.text_color(theme.text))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.focus.focus(window, cx);
                            view.show_folder(target.clone(), cx);
                        }))
                })
                .child(SensitiveText::new(label))
        };
        let mut crumbs = vec![crumb(0, self.name.to_string(), String::new(), !nested)];
        let parts: Vec<_> = current.split('/').filter(|part| !part.is_empty()).collect();
        let mut target = String::new();
        for (index, part) in parts.iter().enumerate() {
            target = join(&target, part);
            crumbs.push(crumb(
                index + 1,
                (*part).to_owned(),
                target.clone(),
                index + 1 == parts.len(),
            ));
        }
        let count = match &self.entries {
            Some(_) if opened.is_none() && self.partial => {
                Some(format!("{} shown", items(self.rows.len())))
            }
            Some(_) if opened.is_none() => Some(items(self.rows.len())),
            _ => None,
        };
        let content = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(if nested { 0.0 } else { 8.0 }))
            .pr(px(10.0))
            .child(if nested {
                super::toolbar_button("archive-back", "Back")
                    .size(px(chrome::BUTTON))
                    .rounded_full()
                    .child(
                        icons::icon(icons::ALT_ARROW_LEFT)
                            .size(px(14.0))
                            .text_color(theme.text),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.focus.focus(window, cx);
                        view.back(cx);
                    }))
                    .into_any_element()
            } else {
                file_icons::icon(FileIconIdentity::file(&self.name), theme.appearance)
                    .size(px(16.0))
                    .into_any_element()
            })
            .children(crumbs.into_iter().enumerate().flat_map(|(index, crumb)| {
                let separator = (index > 0).then(|| {
                    icons::icon(icons::ALT_ARROW_RIGHT)
                        .size(px(10.0))
                        .flex_none()
                        .text_color(theme.text_faint)
                        .into_any_element()
                });
                separator.into_iter().chain([crumb.into_any_element()])
            }))
            .children(count.map(|count| {
                div()
                    .flex_none()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(count)
            }));
        chrome::capsule(theme, 1.0, content)
    }

    fn render_search(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use gpui::Focusable;
        let focus = self.search.focus_handle(cx);
        chrome::capsule(
            theme,
            1.0,
            div()
                .id("archive-search")
                .w(px(220.0))
                .h(px(chrome::BUTTON))
                .px(px(9.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .cursor_text()
                .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                    window.focus(&focus, cx);
                    cx.stop_propagation();
                })
                .child(
                    icons::icon(icons::MAGNIFER)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(self.search.clone()),
                ),
        )
    }

    fn render_listing(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(error) = self.error.clone() {
            return message(error, theme);
        }
        if self.entries.is_none() {
            return super::computer_wake::loading_state("archive-loading", "Opening ZIP…", theme);
        }
        if self.rows.is_empty() {
            let searching = !self.search.read(cx).text().is_empty();
            return message(
                if searching {
                    "No matches"
                } else {
                    "This folder is empty"
                }
                .into(),
                theme,
            );
        }
        let scroll = self.scroll.0.borrow().base_handle.clone();
        crate::edge_fade::edge_faded(
            chrome::BAND,
            true,
            true,
            gpui::uniform_list(
                "archive-entries",
                self.rows.len(),
                cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                    let theme = Theme::of(cx).clone();
                    range
                        .map(|index| view.render_row(index, &theme, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .size_full()
            .pt(px(chrome::BAND))
            .pb(px(if self.searchable() {
                chrome::BAND
            } else {
                chrome::INSET
            }))
            .track_scroll(&self.scroll),
        )
        .fade_overflow_y(&scroll)
        .into_any_element()
    }

    fn searchable(&self) -> bool {
        self.entries
            .as_ref()
            .is_some_and(|entries| entries.len() >= SEARCH_FROM)
    }
}

fn message(text: String, theme: &Theme) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(28.0))
        .text_center()
        .text_color(theme.text_muted)
        .child(SensitiveText::new(text))
        .into_any_element()
}

fn render_text(
    lines: &Arc<Vec<SharedString>>,
    list: &ListState,
    theme: &Theme,
    font_size: f32,
) -> AnyElement {
    let lines = lines.clone();
    let mono = theme.font_mono.clone();
    let (text, faint) = (theme.text, theme.text_faint);
    let digits = lines.len().max(1).ilog10() as f32 + 1.0;
    let last = lines.len().saturating_sub(1);
    gpui::list(list.clone(), move |index, _, _| {
        div()
            .w_full()
            .px(px(20.0))
            .when(index == 0, |el| el.pt(px(chrome::BAND)))
            .when(index == last, |el| el.pb(px(20.0)))
            .flex()
            .gap(px(16.0))
            .font_family(mono.clone())
            .text_size(px(font_size))
            .line_height(px(font_size * 1.6))
            .child(
                div()
                    .w(px(digits * font_size * 0.62))
                    .flex_none()
                    .text_right()
                    .text_color(faint)
                    .child((index + 1).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(text)
                    .child(SensitiveText::new(lines[index].clone())),
            )
            .into_any_element()
    })
    .size_full()
    .into_any_element()
}

impl Render for ArchivePreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let body = match &self.opened {
            None => self.render_listing(&theme, cx),
            Some((_, View::Loading)) => {
                super::computer_wake::loading_state("archive-entry-loading", "Opening…", &theme)
            }
            Some((_, View::Media(view))) => {
                view.update(cx, |view, cx| view.activate(cx));
                view.clone().into_any_element()
            }
            Some((_, View::Text(lines, list))) => render_text(lines, list, &theme, 12.5),
            Some((_, View::Message(text))) => message(text.clone(), &theme),
        };
        let scrollbar = self
            .opened
            .is_none()
            .then(|| popover::rail(self, "archive-scrollbar", &theme, cx))
            .flatten();
        div()
            .id("archive-preview")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .font_family(theme.font_sans.clone())
            .text_size(crate::typography::text_sm())
            .child(body)
            .children(scrollbar)
            .child(
                div()
                    .absolute()
                    .top(px(chrome::INSET))
                    .left(px(chrome::INSET))
                    // Leaves room for the file actions on the right.
                    .right(px(220.0))
                    .flex()
                    .child(self.render_location(&theme, cx)),
            )
            .when(self.opened.is_none() && self.searchable(), |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom(px(chrome::INSET))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(self.render_search(&theme, cx)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn archive(files: &[(&str, &[u8])]) -> Source {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, bytes) in files {
            let options = zip::write::SimpleFileOptions::default();
            if path.ends_with('/') {
                zip.add_directory(*path, options).unwrap();
            } else {
                zip.start_file(*path, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
        }
        Source::Memory(Arc::new(zip.finish().unwrap().into_inner()))
    }

    fn labels(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Folder { path, items } => format!("{path}/ {items}"),
                Row::File(entry) => entry.path.clone(),
            })
            .collect()
    }

    #[test]
    fn folders_list_before_files_and_search_spans_the_archive() {
        let source = archive(&[
            ("notes.md", b"hi"),
            ("photos/b/one.png", b""),
            ("photos/a.png", b""),
            ("empty/", b""),
            ("__MACOSX/._notes.md", b""),
            ("photos/.DS_Store", b""),
        ]);
        let Listing {
            entries, partial, ..
        } = read_entries(&source).unwrap();
        assert!(!partial);
        assert_eq!(
            labels(&rows(&entries, "", "")),
            ["empty/ 0", "photos/ 2", "notes.md"]
        );
        assert_eq!(
            labels(&rows(&entries, "photos", "")),
            ["photos/b/ 1", "photos/a.png"]
        );
        assert_eq!(
            labels(&rows(&entries, "empty", "PNG")),
            ["photos/a.png", "photos/b/one.png"]
        );
    }

    #[test]
    fn entries_open_by_content_and_never_beyond_the_limit() {
        let big = vec![b'a'; MAX_TEXT as usize + 1];
        let source = archive(&[
            ("a.txt", b"one\ntwo"),
            ("b.bin", &[0, 1, 2]),
            ("c.txt", &big),
        ]);
        let mut entries = read_entries(&source).unwrap().entries;
        assert!(
            matches!(read_entry(&source, &entries[0]), Ok(Content::Text(text)) if text == "one\ntwo")
        );
        assert!(read_entry(&source, &entries[1]).is_err());
        // An understated size must not let the rest of the file through.
        entries[2].size = 4;
        assert!(read_entry(&source, &entries[2]).is_err());
        assert!(read_entries(&Source::Memory(Arc::new(b"not a zip".to_vec()))).is_err());
    }

    #[test]
    fn an_entry_never_opens_from_another_revision_of_the_archive() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notes.zip");
        let write = |to: &std::path::Path, name: &str, text: &[u8]| {
            let Source::Memory(bytes) = archive(&[(name, text)]) else {
                unreachable!()
            };
            std::fs::write(to, bytes.as_slice()).unwrap();
        };
        write(&path, "old.txt", b"old");
        let source = Source::File(path.clone());
        let listing = read_entries(&source).unwrap();
        let open = |listing: &Listing| {
            read_listed_entry(&source, &listing.stamp, &listing.entries[0])
                .map(|content| matches!(content, Ok(Content::Text(text)) if text == "old"))
        };
        assert_eq!(open(&listing), Some(true));

        // Replaced by an archive of the same size, the way editors save.
        let next = directory.path().join("next.zip");
        write(&next, "new.txt", b"new");
        std::fs::rename(&next, &path).unwrap();
        assert_eq!(open(&listing), None);
        assert_eq!(read_entries(&source).unwrap().entries[0].path, "new.txt");
    }

    #[gpui::test]
    fn enter_in_search_opens_the_selected_or_first_match(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let source = archive(&[
            ("a.txt", b"a"),
            ("docs/one.md", b"1"),
            ("docs/two.md", b"2"),
        ]);
        let window =
            cx.add_window(|window, cx| ArchivePreview::new("a.zip", source, None, window, cx));
        cx.run_until_parked();
        let mut submit = |query: &str, cursor: Option<usize>| {
            window
                .update(cx, |view, _, cx| {
                    view.show_folder(String::new(), cx);
                    view.search
                        .update(cx, |search, cx| search.set_text(query, cx));
                })
                .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |view, _, cx| {
                    view.cursor = cursor;
                    view.search
                        .update(cx, |_, cx| cx.emit(ComposerInputEvent::Submitted));
                })
                .unwrap();
            cx.run_until_parked();
            window
                .read_with(cx, |view, _| {
                    view.opened.as_ref().map(|(entry, _)| entry.path.clone())
                })
                .unwrap()
        };
        assert_eq!(submit("docs", None).as_deref(), Some("docs/one.md"));
        assert_eq!(submit("docs", Some(1)).as_deref(), Some("docs/two.md"));
        assert_eq!(submit("missing", None), None);
        assert_eq!(submit("", None), None);
    }
}
