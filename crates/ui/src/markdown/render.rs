//! BlockTree → gpui elements.
//!
//! Numbers drive layout (font sizes, line heights, paddings — all constants
//! here); colors are paint. Code blocks render per-line so their height is
//! exactly `lines × line_height`, and syntax highlighting arrives later as
//! recolored `TextRun`s on the identical mono font — layout never changes
//! (mugen's "highlight is pure paint"). Streaming fade-in is a per-appended-
//! chunk opacity veil over the text runs (see [`super::veil`]) — opacity only,
//! zero translate, applied after layout-relevant properties are fixed.

use crate::tooltip::TooltipExt as _;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, BorderStyle, Bounds, Context, CursorStyle, Div, FontStyle, FontWeight, Hsla,
    Render, SharedString, StyledText, TextRun, UnderlineStyle, Window, canvas, div, font, point,
    prelude::*, px, quad, size,
};
use gpui_base::{Table, TableBody, TableCell, TableHead, TableHeader, TableRow};
use zuse_syntax::{HighlightKind, HighlightSpan, HighlightedDocument};

use crate::theme::Theme;

use super::parser::{Block, BlockTree, CalloutKind, InlineRun, TableAlign};
use super::veil::{RowVeil, apply_veil, slice_spans};

/// Gap between markdown blocks inside one message (zuse mdBlockGap).
pub const MD_BLOCK_GAP: f32 = 12.0;
/// Body text size / line height (zuse: 14px / 22px).
pub const MD_TEXT_SIZE: f32 = crate::typography::TEXT_MD;
pub const MD_LINE_HEIGHT: f32 = 22.0;
pub(crate) const TRANSCRIPT_BLOCK_GAP: f32 = 13.0;
pub(crate) const INTERN_TEXT_SIZE: f32 = 15.0;
/// Space between an Intern reply's paragraphs, and above a heading.
pub(crate) const INTERN_BLOCK_GAP: f32 = 10.0;
pub(crate) const INTERN_HEADING_GAP: f32 = 16.0;
/// Where an Intern reply's list text starts, whatever its marker.
const INTERN_LIST_INDENT: f32 = 20.0;
pub(crate) const TRANSCRIPT_TEXT_SIZE: f32 = 14.0;
pub(crate) const TRANSCRIPT_LINE_HEIGHT: f32 = 22.0;
/// Default code block metrics; the rendered size comes from the theme.
pub const CODE_TEXT_SIZE: f32 = 12.5;
pub const CODE_LINE_HEIGHT: f32 = 18.0;
/// Line height as a multiple of the code size, so a user-chosen size keeps the
/// default's row rhythm.
const CODE_LINE_HEIGHT_RATIO: f32 = CODE_LINE_HEIGHT / CODE_TEXT_SIZE;
pub const CODE_PADDING_X: f32 = 12.0;
pub const CODE_PADDING_Y: f32 = 10.0;
const CODE_HEADER_HEIGHT: f32 = 28.0;
const CODE_ACTION_SIZE: f32 = 22.0;
const CODE_SCROLLBAR_HIT_HEIGHT: f32 = 10.0;

// Shared table metrics. Markdown cells keep the transcript's body type scale.
/// Horizontal cell padding in px.
pub const TABLE_CELL_PADDING: f32 = 12.0;
/// Vertical cell padding in px.
const TABLE_CELL_PADDING_Y: f32 = 8.0;
const TABLE_CORNER_RADIUS: f32 = 10.0;
/// Header row font weight.
pub const TABLE_HEADER_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
/// Floor for a column's max-content share, so a short column ("1k") beside a
/// prose column keeps a readable width.
pub const TABLE_MIN_COLUMN_CONTENT: f32 = 48.0;
/// Minimum rendered column width in px, padding included (zuse
/// `table.minColumnWidth`). Naturally narrower columns keep their content
/// width; wider ones wrap down to this floor, then the table scrolls.
pub const TABLE_MIN_COLUMN_WIDTH: f32 = 96.0;
/// Hairline tone (zuse md theme `table.borderColor`: rgba(255,255,255,0.1)).
pub fn table_hairline() -> Hsla {
    crate::theme::hairline(0.10)
}

/// Options for one rendered tree (a transcript row or a whole live message).
#[derive(Clone)]
pub struct RenderOptions {
    /// Use the conversation's prose spacing and text hierarchy.
    pub(crate) transcript: bool,
    pub(crate) intern_reply: bool,
    pub tasks: Option<TaskUi>,
    pub media: Option<MediaUi>,
    /// Stable row key — prefixes element ids (scroll state, animations).
    pub row_key: SharedString,
    /// Streaming veil state for a live row: newly appended text fades in via
    /// paint-only run opacity, keyed per (element, chunk offset) so each chunk
    /// fades exactly once. `None` renders without fades (completed rows).
    pub veil: Option<Rc<RefCell<RowVeil>>>,
    /// Flatten/shape input cache (see [`RenderCache`]): settled blocks reuse
    /// their flat text + runs across frames instead of rebuilding them — the
    /// per-frame cost of a fading live row stays O(tail block), flat in the
    /// total reply length. `None` rebuilds every pass.
    pub cache: Option<Rc<RefCell<RenderCache>>>,
    /// Frame timestamp driving veil opacities (one clock per render pass).
    pub now: Instant,
    /// Code-block copy-button plumbing (round 9): `None` renders no button
    /// (previews outside the transcript).
    pub copy: Option<CopyUi>,
    /// Optional owner-provided routing for links that belong inside the app.
    /// Routing is explicit: rejected links never reach the external opener.
    pub link: Option<LinkUi>,
    /// Root used to distinguish a direct workspace-file link from an ordinary
    /// web link. Transcript surfaces provide it; generic Markdown previews do
    /// not acquire workspace-specific decoration.
    pub workspace_root: Option<SharedString>,
    /// Agent-transcript-only fence layout controls and tracked horizontal
    /// scroll state, keyed by the same element discriminator passed to
    /// [`render_block`]. `None` keeps non-chat Markdown surfaces unchanged.
    pub code: Option<HashMap<usize, CodeUi>>,
    /// Centre paragraphs and headings, for a block written with HTML
    /// `align="center"` ([`super::parser::TopBlock::centered`]).
    pub centered: bool,
}

#[derive(Clone)]
pub struct TaskUi {
    pub toggle: Option<Rc<dyn Fn(&super::parser::TaskMarker, &mut Window, &mut gpui::App)>>,
}

#[derive(Clone)]
pub struct MediaUi {
    pub diagram: Option<Rc<dyn Fn(&str, SharedString, &Theme) -> DiagramView>>,
    /// `None` keeps inline images in their ordinary text rendering.
    pub image: Option<Rc<dyn Fn(&super::parser::InlineImage, SharedString, &Theme) -> AnyElement>>,
    /// Images the surface draws as compact inline pieces (for example a
    /// label standing in for a badge) beyond icons with a small declared
    /// size, so a row of them wraps like text instead of stacking.
    pub inline: Option<Rc<dyn Fn(&super::parser::InlineImage) -> bool>>,
}

/// How a Mermaid fence presents itself on the owning surface.
pub enum DiagramView {
    /// The ordinary source fence, unchanged (no diagram is available yet).
    Source,
    /// The source fence, flagged with the reason it cannot be drawn.
    Failed(SharedString),
    Diagram(DiagramUi),
}

pub struct DiagramUi {
    pub body: AnyElement,
    pub show_source: bool,
    pub toggle_source: Rc<dyn Fn(&mut Window, &mut gpui::App)>,
}

/// Copy-button wiring for one row's code blocks: the handler writes the code
/// to the clipboard and flips a transient per-row "Copied" state owned by the
/// transcript entity; `copied_ix` is the block currently showing feedback.
#[derive(Clone)]
pub struct CopyUi {
    pub handler: Rc<dyn Fn(usize, SharedString, &mut Window, &mut gpui::App)>,
    pub copied_ix: Option<usize>,
}

pub use super::links::{LinkAction, LinkActivation, LinkOutcome, LinkTarget};

#[derive(Clone)]
pub struct LinkUi {
    pub source_session: Option<String>,
    /// The linking chat lives on this device — outside links get their
    /// system-level menu rows (default app, file manager).
    pub source_local: bool,
    /// The ordered checkouts a file link may resolve against on this surface,
    /// the linking chat's own first. `None` renders no trailing open glyph
    /// and offers no file paths — previews and web-only surfaces.
    pub(crate) file_roots: Option<Rc<Vec<crate::workspace_links::FileLinkRoot>>>,
    pub handler: Rc<dyn Fn(&LinkActivation, &mut Window, &mut gpui::App) -> LinkOutcome>,
}

impl LinkUi {
    /// The workspace file `target` resolves to under this surface's roots,
    /// when the link is one at all. Drives the trailing open glyph and the
    /// menu's file rows; the click path re-resolves with owners. Owned links
    /// get their absolute path from the resolved root joined with the link's
    /// workspace-relative path; an outside link's absolute path is the
    /// decoded target itself.
    pub(crate) fn file_link(&self, target: &str) -> Option<crate::workspace_links::FileLink> {
        let roots = self.file_roots.as_deref()?;
        match crate::workspace_links::first_root_owning(
            target,
            roots.iter().map(|root| root.root.as_str()),
        )? {
            crate::workspace_links::FileLinkResolution::Owned { root: ix, link } => {
                let root = &roots[ix];
                let absolute = root.absolute(&link);
                // A project root past the linking chat's own opens by
                // absolute path (see `Shell::open_workspace_file_link`), so
                // its hover card shows that path too.
                let path = if ix > 0 && root.chat.is_none() {
                    absolute.to_string_lossy().into_owned()
                } else {
                    link.path
                };
                Some(crate::workspace_links::FileLink {
                    absolute,
                    path,
                    local: root.local,
                })
            }
            crate::workspace_links::FileLinkResolution::Outside(link) => {
                Some(crate::workspace_links::FileLink {
                    absolute: PathBuf::from(&link.path),
                    path: link.path,
                    local: self.source_local,
                })
            }
        }
    }
}

pub fn activate_link(
    target: LinkTarget,
    action: LinkAction,
    ui: Option<&LinkUi>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if action == LinkAction::Copy {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(target.original.clone()));
        return;
    }
    let activation = LinkActivation {
        target,
        action,
        source_session: ui.and_then(|ui| ui.source_session.clone()),
    };
    let outcome = ui.map_or_else(
        || activation.web_outcome(false),
        |ui| (ui.handler)(&activation, window, cx),
    );
    if let LinkOutcome::External(url) = outcome {
        cx.open_url(&url);
    }
}

type HoverHandler = Rc<dyn Fn(bool, &mut Window, &mut gpui::App)>;
type PointerHandler = Rc<dyn Fn(gpui::Pixels, &mut Window, &mut gpui::App)>;
type ReleaseHandler = Rc<dyn Fn(&mut Window, &mut gpui::App)>;

/// Transcript-owned interaction for the one fenced block represented by a
/// virtualized Markdown row. The renderer owns only layout/chrome; callbacks
/// keep durable preference and mutable scroll state in [`crate::transcript`].
#[derive(Clone)]
pub struct CodeUi {
    pub key: SharedString,
    pub fit_content: bool,
    pub scroll: gpui::ScrollHandle,
    pub scrollbar: Option<CodeScrollbarUi>,
    pub toggle_fit: Rc<dyn Fn(&mut Window, &mut gpui::App)>,
    pub viewport_hover: HoverHandler,
    pub drag_move: PointerHandler,
}

#[derive(Clone)]
pub struct CodeScrollbarUi {
    pub metrics: crate::popover::HorizontalScrollbarMetrics,
    pub active: bool,
    pub hover: HoverHandler,
    pub press: PointerHandler,
    pub release: ReleaseHandler,
}

#[derive(Default)]
pub struct CodeFenceRuntime {
    pub scroll: gpui::ScrollHandle,
    pub scrollbar: crate::popover::HorizontalScrollbarState,
}

/// Build the interaction state shared by chat and file-preview code fences.
/// The durable Fit choice is global; scroll and drag state stay with one fence.
pub fn code_ui_for<V, F>(
    key: SharedString,
    fit_content: bool,
    runtime: &mut CodeFenceRuntime,
    entity: gpui::WeakEntity<V>,
    runtimes: F,
) -> CodeUi
where
    V: 'static,
    F: Fn(&mut V) -> &mut HashMap<SharedString, CodeFenceRuntime> + Clone + 'static,
{
    let scroll = runtime.scroll.clone();
    let scrollbar = (!fit_content)
        .then(|| runtime.scrollbar.metrics(&scroll))
        .flatten()
        .filter(|_| runtime.scrollbar.visible())
        .map(|metrics| CodeScrollbarUi {
            metrics,
            active: runtime.scrollbar.active(),
            hover: {
                let entity = entity.clone();
                let key = key.clone();
                let runtimes = runtimes.clone();
                Rc::new(move |hovered, _, cx| {
                    let _ = entity.update(cx, |owner, cx| {
                        if runtimes(owner)
                            .get_mut(&key)
                            .is_some_and(|runtime| runtime.scrollbar.set_bar_hovered(hovered))
                        {
                            cx.notify();
                        }
                    });
                })
            },
            press: {
                let entity = entity.clone();
                let key = key.clone();
                let runtimes = runtimes.clone();
                Rc::new(move |pointer_x, _, cx| {
                    let _ = entity.update(cx, |owner, cx| {
                        let Some(runtime) = runtimes(owner).get_mut(&key) else {
                            return;
                        };
                        let scroll = runtime.scroll.clone();
                        if runtime.scrollbar.begin_press(&scroll, pointer_x) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    });
                })
            },
            release: {
                let entity = entity.clone();
                let key = key.clone();
                let runtimes = runtimes.clone();
                Rc::new(move |_, cx| {
                    let _ = entity.update(cx, |owner, cx| {
                        if let Some(runtime) = runtimes(owner).get_mut(&key) {
                            runtime.scrollbar.end_press();
                            cx.notify();
                        }
                    });
                })
            },
        });

    CodeUi {
        key: key.clone(),
        fit_content,
        scroll,
        scrollbar,
        toggle_fit: Rc::new(move |_, cx| {
            let fit = !crate::settings::current(cx).code_fences_fit_content;
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |settings| {
                settings.code_fences_fit_content = fit
            });
            cx.refresh_windows();
        }),
        viewport_hover: {
            let entity = entity.clone();
            let key = key.clone();
            let runtimes = runtimes.clone();
            Rc::new(move |hovered, _, cx| {
                let _ = entity.update(cx, |owner, cx| {
                    if runtimes(owner)
                        .get_mut(&key)
                        .is_some_and(|runtime| runtime.scrollbar.set_viewport_hovered(hovered))
                    {
                        cx.notify();
                    }
                });
            })
        },
        drag_move: {
            Rc::new(move |pointer_x, _, cx| {
                let _ = entity.update(cx, |owner, cx| {
                    let Some(runtime) = runtimes(owner).get_mut(&key) else {
                        return;
                    };
                    let scroll = runtime.scroll.clone();
                    if runtime.scrollbar.drag_to(&scroll, pointer_x) {
                        cx.notify();
                    }
                });
            })
        },
    }
}

#[derive(Clone)]
struct CodeScrollbarDrag {
    key: SharedString,
}

struct CodeScrollbarDragGhost;

impl Render for CodeScrollbarDragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

struct CodeBlockTooltip(SharedString);

impl Render for CodeBlockTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::tooltip::chip(self.0.clone(), Theme::of(cx))
    }
}

impl RenderOptions {
    /// Options for a completed (non-streaming) row — no veil, no cache.
    pub fn settled(row_key: SharedString) -> Self {
        Self {
            transcript: false,
            intern_reply: false,
            row_key,
            media: None,
            tasks: None,
            veil: None,
            cache: None,
            now: Instant::now(),
            copy: None,
            link: None,
            workspace_root: None,
            code: None,
            centered: false,
        }
    }

    fn prose_text_size(&self) -> f32 {
        if self.intern_reply {
            INTERN_TEXT_SIZE
        } else if self.transcript {
            TRANSCRIPT_TEXT_SIZE
        } else {
            MD_TEXT_SIZE
        }
    }

    fn prose_line_height(&self) -> f32 {
        if self.intern_reply || self.transcript {
            TRANSCRIPT_LINE_HEIGHT
        } else {
            MD_LINE_HEIGHT
        }
    }
}

/// Cross-frame cache of flatten results, keyed by
/// `(row key, top-level block ix, element discriminator)`.
///
/// During a streaming fade the live row re-renders every frame; without the
/// cache each frame re-derives every block's flat `String` + `TextRun`s —
/// O(reply length) per frame, growing through long replies. The incremental
/// parser only ever touches a suffix of the top-level blocks
/// ([`super::parser::IncrementalParser::stable_prefix_blocks`]), so everything
/// below that boundary is byte-identical and its flatten result (and, via
/// gpui's line-layout cache keyed on identical text+runs, its shaping) can be
/// reused as-is. `SharedString`/`Rc` make the reuse O(1) per block.
/// Cached runs carry a resolved [`gpui::Hsla`] per span, so an entry is only
/// valid for the palette that produced it — content-only keys silently serve
/// dark-mode text onto a light background after an appearance switch.
/// [`RenderCache::sync_style`] drops everything when color or typography moves.
#[derive(Default)]
pub struct RenderCache {
    flats: HashMap<(SharedString, usize, usize), Rc<FlatText>>,
    code: HashMap<(SharedString, usize, usize), Rc<CachedCode>>,
    /// The [`crate::theme::style_generation`] these entries were shaped under.
    generation: u32,
}

/// Cached per-line code runs (validity: code length + highlight identity).
pub struct CachedCode {
    code_len: usize,
    /// Slice-pointer identity + len of the highlight Arc that produced this.
    hl_key: (usize, usize),
    lines: Vec<(SharedString, Vec<TextRun>)>,
}

impl RenderCache {
    /// Keep rows laid out in the previous viewport, including GPUI overdraw.
    /// Scrolling back regenerates these derived strings and code-line runs.
    pub(crate) fn retain_rows(&mut self, rows: &std::collections::HashSet<SharedString>) {
        self.flats.retain(|(row, _, _), _| rows.contains(row));
        self.code.retain(|(row, _, _), _| rows.contains(row));
    }

    /// Drop every cached entry for `row`.
    pub fn invalidate_row(&mut self, row: &str) {
        self.flats.retain(|(r, _, _), _| r.as_ref() != row);
        self.code.retain(|(r, _, _), _| r.as_ref() != row);
    }

    pub fn clear(&mut self) {
        self.flats.clear();
        self.code.clear();
    }

    /// Drop every entry if the resolved text style changed since shaping. Cheap
    /// enough (one relaxed atomic load) to call on every cache access.
    fn sync_style(&mut self) {
        let generation = crate::theme::style_generation();
        self.sync_generation(generation);
    }

    fn sync_generation(&mut self, generation: u32) {
        if self.generation != generation {
            self.clear();
            self.generation = generation;
        }
    }
}

/// Per-line highlight tokens for a code block, or `None` while pending.
pub type CodeHighlight<'a> = Option<&'a [Vec<HighlightSpan>]>;

/// Render a whole tree stacked with the md block gap. `highlight` resolves
/// tokens for a top-level block index (code blocks only).
pub fn render_tree(
    tree: &BlockTree,
    opts: &RenderOptions,
    theme: &Theme,
    window: &Window,
    highlight: &dyn Fn(usize) -> Option<std::sync::Arc<HighlightedDocument>>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(if opts.transcript {
            TRANSCRIPT_BLOCK_GAP
        } else {
            MD_BLOCK_GAP
        }))
        .children(tree.blocks.iter().enumerate().map(|(ix, top)| {
            let document = highlight(ix);
            let centered;
            let opts = if top.centered {
                centered = RenderOptions {
                    centered: true,
                    ..opts.clone()
                };
                &centered
            } else {
                opts
            };
            render_block(
                &top.block,
                ix,
                ix,
                opts,
                theme,
                window,
                document
                    .as_deref()
                    .map(|document| document.lines.as_slice()),
            )
        }))
        .into_any_element()
}

fn quote_child_ix(ix: usize, child_ix: usize) -> usize {
    ix * 100 + child_ix
}

/// Where a collapsible section's open state lives: under the surface's row
/// key, so it's independent per comment, and named by the section's summary
/// and ordinal rather than its position, so a section added above an open one
/// starts closed and the open one stays open.
fn details_key(row_key: &str, summary: &[InlineRun], ordinal: usize) -> SharedString {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for run in summary {
        run.text.hash(&mut hasher);
    }
    format!("{row_key}:details:{:x}:{ordinal}", hasher.finish()).into()
}

/// A collapsible section's children: never the section's own index, so a
/// code block nested in a section differs from the section's siblings, the
/// first child of the first block included.
fn details_child_ix(ix: usize, child_ix: usize) -> usize {
    ix.wrapping_mul(100).wrapping_add(child_ix + 1)
}

fn list_child_ix(ix: usize, item_ix: usize, child_ix: usize) -> usize {
    ix * 100 + item_ix * 10 + child_ix
}

/// Element discriminators for every code block below `block`. Transcript rows
/// use this to provision one independent scroll handle per nested fence before
/// the renderer recursively reaches it.
pub(crate) fn code_block_indices(block: &Block, ix: usize) -> Vec<usize> {
    fn collect(block: &Block, ix: usize, out: &mut Vec<usize>) {
        match block {
            Block::CodeBlock { .. } => out.push(ix),
            Block::BlockQuote { children } | Block::Callout { children, .. } => {
                for (child_ix, child) in children.iter().enumerate() {
                    collect(child, quote_child_ix(ix, child_ix), out);
                }
            }
            Block::Details { children, .. } => {
                for (child_ix, child) in children.iter().enumerate() {
                    collect(child, details_child_ix(ix, child_ix), out);
                }
            }
            Block::List { items, .. } => {
                for (item_ix, item) in items.iter().enumerate() {
                    for (child_ix, child) in item.iter().enumerate() {
                        collect(child, list_child_ix(ix, item_ix, child_ix), out);
                    }
                }
            }
            Block::Paragraph { .. }
            | Block::Heading { .. }
            | Block::Math { .. }
            | Block::Table { .. }
            | Block::Rule => {}
        }
    }

    let mut indices = Vec::new();
    collect(block, ix, &mut indices);
    indices
}

/// Render one block (top-level or nested). `top_ix` is the enclosing top-level
/// block index (cache invalidation scope); `ix` the per-element discriminator.
#[allow(clippy::too_many_arguments)]
pub fn render_block(
    block: &Block,
    top_ix: usize,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
    window: &Window,
    highlight: CodeHighlight,
) -> AnyElement {
    let prose_line_height = opts.prose_line_height();
    match block {
        Block::Paragraph { runs } => text_element(
            runs,
            opts.prose_text_size(),
            prose_line_height,
            false,
            top_ix,
            ix,
            opts,
            theme,
        ),
        Block::Heading { level, runs } => {
            let (size, line) = heading_metrics(*level);
            let (size, line) = if opts.intern_reply {
                // A heading never reads smaller than the text under it.
                (size.clamp(INTERN_TEXT_SIZE, 17.0), TRANSCRIPT_LINE_HEIGHT)
            } else if opts.transcript {
                (size - 1.0, line - 1.0)
            } else {
                (size, line)
            };
            text_element(runs, size, line, true, top_ix, ix, opts, theme)
        }
        Block::CodeBlock { language, code } => render_code_block(
            language.as_deref(),
            code,
            top_ix,
            ix,
            opts,
            theme,
            highlight,
        ),
        Block::Math { latex } => super::math::render_math_block(latex, theme),
        Block::BlockQuote { children } => div()
            // Accent-tinted quote: indigo rail + a whisper of the same hue
            // behind it (the inline-code treatment, dialed down).
            .border_l_2()
            .border_color(theme.accent.opacity(0.6))
            .bg(theme.accent.opacity(0.05))
            // Inside a chat bubble a quiet rail is enough.
            .when(opts.intern_reply, |d| {
                d.border_color(theme.text_faint)
                    .bg(gpui::transparent_black())
                    .py(px(0.0))
            })
            .rounded_tr(px(6.0))
            .rounded_br(px(6.0))
            .pl(px(12.0))
            .pr(px(10.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .text_color(theme.text_muted)
            .children(children.iter().enumerate().map(|(ci, child)| {
                render_block(
                    child,
                    top_ix,
                    quote_child_ix(ix, ci),
                    opts,
                    theme,
                    window,
                    None,
                )
            }))
            .into_any_element(),
        Block::Callout { kind, children } => {
            let (glyph, tint) = match kind {
                CalloutKind::Note => (crate::icons::INFO_CIRCLE, theme.accent),
                CalloutKind::Tip => (crate::icons::CHECK_CIRCLE, theme.success),
                CalloutKind::Important => (crate::icons::INFO_CIRCLE, theme.syntax.keyword),
                CalloutKind::Warning => (crate::icons::DANGER_TRIANGLE, theme.warning),
                CalloutKind::Caution => (crate::icons::DANGER_TRIANGLE, theme.danger),
            };
            div()
                .border_l_2()
                .border_color(tint.opacity(0.7))
                .pl(px(12.0))
                .pr(px(10.0))
                .py(px(4.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(crate::typography::text_sm())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(tint)
                        .child(
                            crate::icons::icon(glyph)
                                .size(px(13.0))
                                .flex_none()
                                .text_color(tint),
                        )
                        .child(kind.label()),
                )
                .children(children.iter().enumerate().map(|(ci, child)| {
                    render_block(
                        child,
                        top_ix,
                        quote_child_ix(ix, ci),
                        opts,
                        theme,
                        window,
                        None,
                    )
                }))
                .into_any_element()
        }
        Block::Details {
            summary,
            children,
            ordinal,
        } => {
            let key = details_key(&opts.row_key, summary, *ordinal);
            let open = details_open(&key);
            let chevron = crate::icons::icon(if open {
                crate::icons::ALT_ARROW_DOWN
            } else {
                crate::icons::ALT_ARROW_RIGHT
            })
            .size(px(11.0))
            .flex_none()
            .text_color(theme.text_muted);
            let toggle = {
                let key = key.clone();
                move |_: &gpui::ClickEvent, window: &mut Window, _: &mut gpui::App| {
                    toggle_details(&key);
                    window.refresh();
                }
            };
            // A summary with a link keeps the link: its text renders as
            // inline runs and only the chevron opens the section.
            let linked = summary.iter().any(|run| run.style.link.is_some());
            let row = if linked {
                div()
                    .w_full()
                    .min_h(px(28.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_color(theme.text_muted)
                    .child(div().flex_1().min_w_0().child(text_element(
                        summary,
                        opts.prose_text_size(),
                        prose_line_height,
                        false,
                        top_ix,
                        ix.wrapping_mul(4099).wrapping_add(4097),
                        opts,
                        theme,
                    )))
                    .child(
                        div()
                            .id(SharedString::from(format!("{key}:summary")))
                            .role(gpui::Role::Button)
                            .aria_label(if open {
                                "Collapse section"
                            } else {
                                "Expand section"
                            })
                            .aria_expanded(open)
                            .tab_index(0)
                            .flex_none()
                            .size(px(22.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.glass_hover()))
                            .child(chevron)
                            .on_click(toggle),
                    )
                    .into_any_element()
            } else {
                let summary_text: String = summary.iter().map(|run| run.text.as_str()).collect();
                div()
                    .id(SharedString::from(format!("{key}:summary")))
                    .role(gpui::Role::Button)
                    .aria_expanded(open)
                    .tab_index(0)
                    .w_full()
                    .min_h(px(28.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text_muted)
                    .hover(|style| style.text_color(theme.text))
                    .child(div().flex_1().min_w_0().truncate().child(summary_text))
                    .child(chevron)
                    .on_click(toggle)
                    .into_any_element()
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .child(row)
                .when(open, |el| {
                    el.child(
                        div()
                            .pl(px(12.0))
                            .pb(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .children(children.iter().enumerate().map(|(ci, child)| {
                                render_block(
                                    child,
                                    top_ix,
                                    details_child_ix(ix, ci),
                                    opts,
                                    theme,
                                    window,
                                    None,
                                )
                            })),
                    )
                })
                .into_any_element()
        }
        Block::List {
            ordered_start,
            items,
        } => div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(items.iter().enumerate().map(|(item_ix, item)| {
                let marker_color = if opts.intern_reply && ordered_start.is_none() {
                    theme.text_faint
                } else if opts.transcript {
                    theme.text_muted
                } else {
                    theme.accent
                };
                let line_height = crate::typography::ui_rems(prose_line_height);
                // Use a drawn disc for unordered lists so its size is independent
                // of the selected body font.
                let task = item
                    .first()
                    .and_then(|block| match block {
                        Block::Paragraph { runs } => runs.first()?.style.task.as_ref(),
                        _ => None,
                    })
                    .filter(|_| opts.tasks.is_some());
                let marker: gpui::AnyElement = if let Some(task) = task {
                    let toggle = opts.tasks.as_ref().and_then(|ui| ui.toggle.clone());
                    let marker = task.clone();
                    let label: String = match &item[0] {
                        Block::Paragraph { runs } => {
                            runs.iter().skip(1).map(|r| r.text.as_str()).collect()
                        }
                        _ => String::new(),
                    };
                    div()
                        .flex_none()
                        .min_w(px(18.0))
                        .h(line_height)
                        .flex()
                        .items_center()
                        .child(
                            gpui_base::Checkbox::new(SharedString::from(format!(
                                "{}-task-{}",
                                opts.row_key, task.range.start
                            )))
                            .checked(task.checked)
                            .disabled(toggle.is_none())
                            .when(toggle.is_some(), |checkbox| checkbox.cursor_pointer())
                            .focus_visible(|style| style.border_color(theme.text))
                            .styles(|styles| styles.disabled(|style| style.opacity(0.5)))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .accessibility_label(label)
                            .size(px(16.0))
                            .border_1()
                            .rounded(px(3.0))
                            .border_color(if task.checked {
                                theme.accent
                            } else {
                                theme.border
                            })
                            .bg(if task.checked {
                                theme.accent
                            } else {
                                gpui::transparent_black()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(task.checked, |checkbox| {
                                checkbox.child(
                                    crate::icons::icon(crate::icons::CHECK)
                                        .size(px(12.0))
                                        .text_color(theme.bg),
                                )
                            })
                            .on_change(move |_, _, window, cx| {
                                cx.stop_propagation();
                                if let Some(toggle) = &toggle {
                                    toggle(&marker, window, cx);
                                }
                            }),
                        )
                        .into_any_element()
                } else {
                    match ordered_start {
                        Some(start) => div()
                            .flex_none()
                            .min_w(px(if opts.intern_reply {
                                INTERN_LIST_INDENT - 4.0
                            } else {
                                18.0
                            }))
                            .text_size(crate::typography::ui_rems(opts.prose_text_size()))
                            .line_height(line_height)
                            .text_color(marker_color)
                            .child(SharedString::from(format!("{}.", start + item_ix as u64)))
                            .into_any_element(),
                        None => div()
                            .flex_none()
                            .min_w(px(if opts.intern_reply {
                                INTERN_LIST_INDENT - 4.0
                            } else {
                                18.0
                            }))
                            // Center the disc on the first text line's cap band.
                            .h(line_height)
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .ml(px(if opts.intern_reply { 7.0 } else { 1.0 }))
                                    .w(px(5.0))
                                    .h(px(5.0))
                                    .rounded_full()
                                    .bg(marker_color),
                            )
                            .into_any_element(),
                    }
                };
                div()
                    .flex()
                    .flex_row()
                    .gap(px(if opts.intern_reply { 4.0 } else { 8.0 }))
                    .child(marker)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .children(item.iter().enumerate().map(|(ci, child)| {
                                let task_body;
                                let child = if ci == 0 && task.is_some() {
                                    let Block::Paragraph { runs } = child else {
                                        unreachable!()
                                    };
                                    task_body = Block::Paragraph {
                                        runs: runs.iter().skip(1).cloned().collect(),
                                    };
                                    &task_body
                                } else {
                                    child
                                };
                                render_block(
                                    child,
                                    top_ix,
                                    list_child_ix(ix, item_ix, ci),
                                    opts,
                                    theme,
                                    window,
                                    None,
                                )
                            })),
                    )
            }))
            .into_any_element(),
        Block::Table {
            header,
            rows,
            align,
        } => render_table(header, rows, align, top_ix, ix, opts, theme, window),
        Block::Rule => div()
            .h(px(1.0))
            .w_full()
            .bg(theme.border)
            .into_any_element(),
    }
}

/// Tight monochrome heading scale on the interface type steps: h1 18px,
/// h2 16px, then body size (headings step down quickly toward body size).
fn heading_metrics(level: u8) -> (f32, f32) {
    match level {
        1 => (crate::typography::TEXT_XL, 26.0),
        2 => (crate::typography::TEXT_LG, 24.0),
        _ => (crate::typography::TEXT_MD, 22.0),
    }
}

pub(crate) fn render_heading_with_metrics(
    runs: &[super::parser::InlineRun],
    metrics: (f32, f32),
    opts: &RenderOptions,
    theme: &Theme,
) -> AnyElement {
    text_element(runs, metrics.0, metrics.1, true, 0, 0, opts, theme)
}

/// Shared per-column table geometry.
pub struct TableColumns {
    /// Per-column max-content width, padding included.
    pub naturals: Vec<f32>,
    /// Per-column minimum width, padding included = `min(natural, minColumnWidth)`.
    pub minimums: Vec<f32>,
    /// Σ minimums — the width below which the table stops shrinking and scrolls.
    pub min_table_width: f32,
}

/// Resolve column geometry from measured per-column max-content widths
/// (content only; horizontal padding is added here).
pub fn table_columns(content_widths: &[f32]) -> TableColumns {
    let naturals: Vec<f32> = content_widths
        .iter()
        .map(|w| w.max(TABLE_MIN_COLUMN_CONTENT) + 2.0 * TABLE_CELL_PADDING)
        .collect();
    let minimums: Vec<f32> = naturals
        .iter()
        .map(|n| n.min(TABLE_MIN_COLUMN_WIDTH))
        .collect();
    let min_table_width = minimums.iter().sum();
    TableColumns {
        naturals,
        minimums,
        min_table_width,
    }
}

/// Element/cache discriminator for a table cell (row-major under the block ix).
fn table_cell_ix(ix: usize, r: usize, c: usize) -> usize {
    ix * 100_000 + r * 100 + c
}

/// Apply identical geometry to semantic header and data cells. All rows use
/// the same measured column proportions and minimum widths.
fn style_table_cell<E: Styled>(cell: E, natural: f32, minimum: f32, opts: &RenderOptions) -> E {
    cell.flex_grow(natural)
        .flex_shrink(natural)
        .flex_basis(px(0.0))
        .min_w(px(minimum))
        .px(px(TABLE_CELL_PADDING))
        .py(px(if opts.transcript {
            6.0
        } else {
            TABLE_CELL_PADDING_Y
        }))
        .text_size(crate::typography::ui_rems(opts.prose_text_size()))
        .line_height(crate::typography::ui_rems(MD_LINE_HEIGHT))
}

/// A GFM table built from zkit's semantic table components. Measured columns
/// wrap to a readable floor, then scroll horizontally on narrow surfaces.
#[allow(clippy::too_many_arguments)]
fn render_table(
    header: &[Vec<InlineRun>],
    rows: &[Vec<Vec<InlineRun>>],
    align: &[TableAlign],
    top_ix: usize,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
    window: &Window,
) -> AnyElement {
    // Header row first; pad ragged rows to the shared column count.
    let all: Vec<&[Vec<InlineRun>]> = std::iter::once(header)
        .filter(|h| !h.is_empty())
        .map(|h| h as &[Vec<InlineRun>])
        .chain(rows.iter().map(|r| r.as_slice()))
        .collect();
    let cols = all.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return gpui::Empty.into_any_element();
    }
    let has_header = !header.is_empty();

    // Flatten every cell (cache-aware) and take per-column max-content widths.
    let text_system = window.text_system();
    let font_size = crate::typography::ui_rems(opts.prose_text_size()).to_pixels(window.rem_size());
    let mut flats: Vec<Vec<Option<Rc<FlatText>>>> = Vec::with_capacity(all.len());
    let mut content = vec![0.0f32; cols];
    for (r, row) in all.iter().enumerate() {
        let weight = if has_header && r == 0 {
            TABLE_HEADER_WEIGHT
        } else {
            FontWeight::NORMAL
        };
        let mut out: Vec<Option<Rc<FlatText>>> = Vec::with_capacity(cols);
        for (c, natural) in content.iter_mut().enumerate() {
            let Some(runs) = row.get(c) else {
                out.push(None);
                continue;
            };
            let flat = flatten_cached(runs, weight, top_ix, table_cell_ix(ix, r, c), opts, theme);
            if !flat.text.is_empty() {
                // Intrinsic table proportions use the same bounded link presentation;
                // each cell then resolves its exact width during measured layout.
                let measured = opts
                    .link
                    .as_ref()
                    .filter(|ui| ui.source_session.is_some())
                    .map(|_| {
                        super::link_presentation::present(&flat, px(560.), font_size, window, opts)
                    });
                let flat = measured.as_ref().unwrap_or(&flat);
                // Cell sources are single-line; guard anyway (same byte count,
                // so the runs still cover the text exactly).
                let line: SharedString = if flat.text.contains('\n') {
                    flat.text.replace('\n', " ").into()
                } else {
                    flat.text.clone()
                };
                let width = f32::from(
                    text_system
                        .shape_line(line, font_size, &flat.runs, None)
                        .width(),
                );
                // Leave a pixel for glyph rounding so a fitted word does not
                // wrap its final character at a column's natural width.
                *natural = natural.max(width.ceil() + 1.0);
            }
            out.push(Some(flat));
        }
        flats.push(out);
    }
    let geo = table_columns(&content);

    let table_id: SharedString = format!("{}-table{ix}", opts.row_key).into();
    let part_id = |part: &str| -> SharedString { format!("{table_id}-{part}").into() };
    let mut inner = Table::new(part_id("content"))
        .row_count(all.len())
        .column_count(cols)
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(geo.min_table_width + 2.0))
        .border_1()
        .border_color(theme.border)
        .rounded(px(TABLE_CORNER_RADIUS))
        .overflow_hidden();
    let mut body = TableBody::new(part_id("body")).flex().flex_col();
    for (r, row) in flats.iter().enumerate() {
        let is_header = has_header && r == 0;
        let mut row_el = TableRow::new(part_id(&format!("row-{r}")), r + 1)
            .flex()
            .flex_row()
            .items_start()
            .when(r > 0, |row| row.border_t_1().border_color(theme.border))
            .when(is_header, |row| {
                row.bg(if opts.transcript {
                    theme.ink(0.04)
                } else {
                    theme.glass_hover()
                })
                .rounded_t(px(TABLE_CORNER_RADIUS - 1.0))
            });
        for (c, cell_flat) in row.iter().enumerate() {
            let mut cell = div().w_full().min_w_0();
            cell = match align.get(c).copied().unwrap_or_default() {
                TableAlign::Left => cell,
                TableAlign::Center => cell.text_center(),
                TableAlign::Right => cell.text_right(),
            };
            if opts
                .media
                .as_ref()
                .is_some_and(|media| media.image.is_some())
                && all[r]
                    .get(c)
                    .is_some_and(|runs| runs.iter().any(|run| run.style.image.is_some()))
            {
                cell = cell.child(text_element(
                    &all[r][c],
                    opts.prose_text_size(),
                    MD_LINE_HEIGHT,
                    has_header && r == 0,
                    top_ix,
                    table_cell_ix(ix, r, c),
                    opts,
                    theme,
                ));
            } else if let Some(flat) = cell_flat {
                cell = cell.child(flat_text_element(
                    flat,
                    table_cell_ix(ix, r, c),
                    opts,
                    theme,
                ));
            }
            let cell_id = part_id(&format!("cell-{r}-{c}"));
            row_el = if is_header {
                row_el.child(style_table_cell(
                    TableHead::new(cell_id, c + 1).child(cell),
                    geo.naturals[c],
                    geo.minimums[c],
                    opts,
                ))
            } else {
                row_el.child(style_table_cell(
                    TableCell::new(cell_id, c + 1).child(cell),
                    geo.naturals[c],
                    geo.minimums[c],
                    opts,
                ))
            };
        }
        if is_header {
            inner = inner.child(TableHeader::new(part_id("header")).child(row_el));
        } else {
            body = body.child(row_el);
        }
    }

    // The horizontal scroller — when the floors exceed the viewport the inner
    // block keeps `min_table_width` and this viewport scrolls it.
    div()
        .id(table_id)
        .w_full()
        .overflow_x_scroll()
        .child(inner.child(body))
        .into_any_element()
}

/// Flattened inline runs: one string + gpui `TextRun`s + clickable link ranges
/// + inline-code ranges (their rounded washes are painted by a canvas UNDER
/// the text — `TextRun::background_color` can only paint square boxes).
/// `text` is a `SharedString` so cached reuse across frames is an Arc clone.
#[derive(Clone)]
pub struct FlatText {
    pub original: Option<super::link_presentation::OriginalText>,
    pub text: SharedString,
    pub runs: Vec<TextRun>,
    pub links: Vec<(Range<usize>, String)>,
    pub code_ranges: Vec<Range<usize>>,
    /// Reserved slots before resolved file links, with each link's path —
    /// displayed-text coordinates. Each slot paints the file-type icon.
    pub file_glyphs: Vec<(Range<usize>, String)>,
    /// Reserved slots before web links, with each link's URL — displayed-
    /// text coordinates. Each slot paints the site's favicon.
    pub favicons: Vec<(Range<usize>, String)>,
}

/// An `http(s)` destination: a web link, which gets a favicon and the link
/// colour (files and internal links keep the monochrome treatment).
pub(crate) fn is_web_link(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && crate::site_links::host(url).is_some()
}

/// Inline-code ink: neutral strong text over a faint plate.
pub fn inline_code_text(theme: &Theme) -> Hsla {
    theme.code_text
}
pub fn inline_code_wash(theme: &Theme) -> Hsla {
    theme.code_wash
}
/// Rounded-wash geometry: small radius on a slightly inset box (paint-only —
/// x extends 2px past the glyphs, y insets 2px from the 22px line box).
pub const INLINE_CODE_RADIUS: f32 = 4.5;
pub const INLINE_CODE_PAD_X: f32 = 2.0;
pub const INLINE_CODE_INSET_Y: f32 = 2.0;

/// Flatten inline runs into shaped-text inputs. Pure given a theme.
pub fn flatten_runs(runs: &[InlineRun], theme: &Theme, bold_default: bool) -> FlatText {
    flatten_runs_weighted(
        runs,
        theme,
        if bold_default {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        },
        false,
    )
}

/// [`flatten_runs`] with an explicit base weight (table headers are 700 per
/// zuse's `table.headerWeight`; strong runs never drop below semibold).
fn flatten_runs_weighted(
    runs: &[InlineRun],
    theme: &Theme,
    base_weight: FontWeight,
    transcript: bool,
) -> FlatText {
    let body_color = if transcript {
        theme.transcript_text()
    } else {
        theme.text
    };
    let emphasis_color = if body_color == theme.text {
        theme.text_strong
    } else {
        crate::theme::mix(body_color, theme.text_strong, 0.55)
    };
    let mut text = String::new();
    let mut out: Vec<TextRun> = Vec::with_capacity(runs.len());
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let mut code_ranges: Vec<Range<usize>> = Vec::new();
    // A run may stand for a longer source text than it shows (a file link
    // labeled by its file name). The source is only kept when some run does.
    // A bare link to a known site shows its short label (`owner/repo#12`),
    // as the composer and sent messages do; the URL stays the copy source.
    let site_label = |run: &InlineRun| {
        run.style
            .link
            .as_deref()
            .filter(|url| *url == run.text.as_str() && is_web_link(url))
            .and_then(crate::site_links::known_site_link)
            .map(|(_, label)| label)
    };
    let site_labels: Vec<Option<String>> = runs.iter().map(site_label).collect();
    let relabeled = runs
        .iter()
        .any(|run| run.style.file_label.is_some() || run.style.math)
        || site_labels.iter().any(Option::is_some);
    let mut source = String::new();
    let mut omissions: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for (run, site_label) in runs.iter().zip(&site_labels) {
        if run.text.is_empty() {
            continue;
        }
        if run.style.math {
            let spans = zuse_markdown::math::format_inline(&run.text);
            let shown_start = text.len();
            for span in spans {
                if span.text.is_empty() {
                    continue;
                }
                let mut f = if span.style == zuse_markdown::MathStyle::Mono {
                    font(theme.font_mono.clone())
                } else {
                    font(theme.font_sans.clone())
                };
                f.weight = match span.style {
                    zuse_markdown::MathStyle::Bold | zuse_markdown::MathStyle::BoldItalic => {
                        FontWeight::SEMIBOLD
                    }
                    _ if run.style.bold && base_weight.0 < FontWeight::SEMIBOLD.0 => {
                        FontWeight::SEMIBOLD
                    }
                    _ => base_weight,
                };
                f.style = match span.style {
                    zuse_markdown::MathStyle::Italic | zuse_markdown::MathStyle::BoldItalic => {
                        FontStyle::Italic
                    }
                    _ => FontStyle::Normal,
                };
                let is_link = run.style.link.is_some();
                let web = run.style.link.as_deref().is_some_and(is_web_link);
                let color = if web {
                    crate::site_links::link_color(theme)
                } else {
                    theme.text
                };
                text.push_str(&span.text);
                out.push(TextRun {
                    len: span.text.len(),
                    font: f,
                    color,
                    background_color: None,
                    underline: is_link.then_some(UnderlineStyle {
                        color: Some(if web {
                            crate::site_links::link_underline(theme)
                        } else {
                            theme.text_muted
                        }),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    strikethrough: run.style.strikethrough.then_some(gpui::StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(theme.text_muted),
                    }),
                });
            }
            if let Some(url) = &run.style.link
                && url != super::mend::PENDING_LINK_URL
                && text.len() > shown_start
            {
                match links.last_mut() {
                    Some((range, last_url)) if range.end == shown_start && last_url == url => {
                        range.end = text.len();
                    }
                    _ => links.push((shown_start..text.len(), url.clone())),
                }
            }
            if relabeled {
                let source_start = source.len();
                source.push('$');
                source.push_str(&run.text);
                source.push('$');
                if &text[shown_start..] != &source[source_start..] {
                    omissions.push((source_start..source.len(), shown_start..text.len()));
                }
            }
            continue;
        }
        let shown = run
            .style
            .file_label
            .as_deref()
            .or(site_label.as_deref())
            .unwrap_or(&run.text);
        let start = text.len();
        text.push_str(shown);
        if relabeled {
            let source_start = source.len();
            source.push_str(&run.text);
            if shown != run.text.as_str() {
                omissions.push((source_start..source.len(), start..text.len()));
            }
        }
        let mut f = if run.style.code {
            font(theme.font_mono.clone())
        } else {
            font(theme.font_sans.clone())
        };
        f.weight = if run.style.bold && base_weight.0 < FontWeight::SEMIBOLD.0 {
            FontWeight::SEMIBOLD
        } else {
            base_weight
        };
        f.style = if run.style.italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        };
        // Web links read info blue at medium weight with a soft underline
        // and lead with their favicon; other links (files, internal) stay
        // monochrome — foreground with an underline.
        let is_link = run.style.link.is_some();
        let web = run.style.link.as_deref().is_some_and(is_web_link);
        if web && !run.style.code && f.weight.0 < FontWeight::MEDIUM.0 {
            f.weight = FontWeight::MEDIUM;
        }
        // Keep inline code, links, and emphasis clear against the prose.
        let color = if run.style.code {
            inline_code_text(theme)
        } else if web {
            crate::site_links::link_color(theme)
        } else if is_link {
            theme.text
        } else if transcript && f.weight.0 >= FontWeight::SEMIBOLD.0 {
            emphasis_color
        } else {
            body_color
        };
        if run.style.code {
            // Merge adjacent code runs into one wash box (like links below).
            match code_ranges.last_mut() {
                Some(range) if range.end == start => range.end = text.len(),
                _ => code_ranges.push(start..text.len()),
            }
        }
        if let Some(url) = &run.style.link {
            // A still-streaming link (mend.rs sentinel) keeps link styling —
            // so the URL's completion changes nothing visually — but is not
            // clickable until the real destination exists.
            if url != super::mend::PENDING_LINK_URL {
                // Merge adjacent runs of the same link into one clickable range.
                match links.last_mut() {
                    Some((range, last_url)) if range.end == start && last_url == url => {
                        range.end = text.len();
                    }
                    _ => links.push((start..text.len(), url.clone())),
                }
            }
        }
        out.push(TextRun {
            len: shown.len(),
            font: f,
            color,
            // Inline code's wash is painted as ROUNDED quads by the canvas
            // underlay (`code_wash_underlay`) — a run background here could
            // only be a square box.
            background_color: None,
            underline: is_link.then_some(UnderlineStyle {
                color: Some(if web {
                    crate::site_links::link_underline(theme)
                } else {
                    theme.text_muted
                }),
                thickness: px(1.0),
                wavy: false,
            }),
            strikethrough: run.style.strikethrough.then_some(gpui::StrikethroughStyle {
                thickness: px(1.0),
                color: Some(theme.text_muted),
            }),
        });
    }
    FlatText {
        // The source survives for copy and selection only where a label
        // actually replaced text.
        original: (!omissions.is_empty()).then(|| super::link_presentation::OriginalText {
            text: source.into(),
            offsets: super::link_presentation::OffsetMap {
                omissions,
                prior: None,
            },
        }),
        text: text.into(),
        runs: out,
        links,
        code_ranges,
        file_glyphs: Vec::new(),
        favicons: Vec::new(),
    }
}

/// Flatten through the cross-frame cache when one is wired: settled blocks
/// reuse text + runs untouched (O(1) per block per frame); only blocks the
/// incremental parser invalidated rebuild.
fn flatten_cached(
    runs: &[InlineRun],
    base_weight: FontWeight,
    top_ix: usize,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
) -> Rc<FlatText> {
    let flatten = || {
        Rc::new(flatten_runs_weighted(
            runs,
            theme,
            base_weight,
            // A bubble already sets the text apart, so it stays at full strength.
            opts.transcript && !opts.intern_reply,
        ))
    };
    match &opts.cache {
        Some(cache) => {
            let mut cache = cache.borrow_mut();
            cache.sync_style();
            cache
                .flats
                .entry((opts.row_key.clone(), top_ix, ix))
                .or_insert_with(flatten)
                .clone()
        }
        None => flatten(),
    }
}

/// Veiled, clickable text for a flattened block (no sizing wrapper).
fn flat_text_element(
    flat: &Rc<FlatText>,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
) -> AnyElement {
    if opts
        .link
        .as_ref()
        .is_some_and(|ui| ui.source_session.is_some())
        && !flat.links.is_empty()
    {
        return super::link_presentation::ResponsiveText {
            flat: flat.clone(),
            ix,
            opts: opts.clone(),
            theme: theme.clone(),
        }
        .into_any_element();
    }
    flat_text_presented_element(flat, ix, opts, theme)
}

pub(super) fn flat_text_presented_element(
    flat: &FlatText,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
) -> AnyElement {
    // Streaming veil: opacity-only recolor of the runs covering newly appended
    // chunks. Same text, same fonts, same lengths — layout is untouched.
    // Settled elements return no spans and reuse the cached runs unsplit.
    let text_runs = match &opts.veil {
        Some(veil) => {
            let original = flat
                .original
                .as_ref()
                .map_or(&flat.text, |original| &original.text);
            let spans = veil.borrow_mut().advance(ix, original, opts.now);
            let spans = if let Some(original) = &flat.original {
                spans
                    .into_iter()
                    .filter_map(|(range, opacity)| {
                        let range = original.offsets.displayed(range.start)
                            ..original.offsets.displayed(range.end);
                        (!range.is_empty()).then_some((range, opacity))
                    })
                    .collect()
            } else {
                spans
            };
            apply_veil(flat.runs.clone(), &spans)
        }
        None => flat.runs.clone(),
    };
    let styled = StyledText::new(flat.text.clone()).with_runs(text_runs);
    let layout = styled.layout().clone();
    let text_el = styled.into_any_element();
    let link_layout = layout.clone();
    let active_match = active_match_overlay(&layout);
    // Underlay canvas: inline-code washes + the selection wash, painted
    // BEFORE the text (earlier sibling ⇒ underneath), reading glyph geometry
    // from the text's own layout handle. Pure paint — never in layout. The
    // same paint pass re-registers the frame-scoped window mouse listeners
    // that drive text selection (round 18; see markdown/selection.rs).
    let sel_key: std::sync::Arc<str> = format!("{}:{ix}", opts.row_key).into();
    let code_ranges = flat.code_ranges.clone();
    let flat_text = flat
        .original
        .as_ref()
        .map_or_else(|| flat.text.clone(), |original| original.text.clone());
    let offsets = flat
        .original
        .as_ref()
        .map(|original| original.offsets.clone());
    let wash = inline_code_wash(theme);
    let sel_wash = selection_wash(theme);
    let underlay = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let surface = PAINTING_SURFACE.with(Cell::get);
            for range in &code_ranges {
                for rect in range_rects(&layout, range, INLINE_CODE_PAD_X, INLINE_CODE_INSET_Y) {
                    window.paint_quad(quad(
                        rect,
                        px(INLINE_CODE_RADIUS),
                        wash,
                        px(0.0),
                        gpui::transparent_black(),
                        BorderStyle::default(),
                    ));
                }
            }
            paint_find_matches(
                window,
                surface,
                &sel_key,
                &flat_text,
                &layout,
                offsets.as_ref(),
            );
            if let Some(range) = super::selection::wash_range(surface, &sel_key) {
                let range = offsets
                    .as_ref()
                    .map_or_else(|| range.clone(), |map| map.displayed_range(range.clone()));
                for rect in range_rects(&layout, &range, 0.0, 0.0) {
                    window.paint_quad(quad(
                        rect,
                        px(0.0),
                        sel_wash,
                        px(0.0),
                        gpui::transparent_black(),
                        BorderStyle::default(),
                    ));
                }
            }
            // Register this element into the frame's document-ordered
            // registry (paint order IS document order), then the frame's
            // mouse listeners.
            REGISTRY.with(|r| {
                r.borrow_mut().push(RegEntry {
                    surface,
                    key: sel_key.clone(),
                    text: flat_text.clone(),
                    layout: layout.clone(),
                    offsets: offsets.clone(),
                })
            });
            register_selection_listeners(
                window,
                hitbox,
                &sel_key,
                surface,
                &flat_text,
                &layout,
                offsets.clone(),
            );
        },
    )
    .absolute()
    .size_full();
    let child = selectable_text_wrap()
        .child(underlay)
        .child(text_el)
        .children(active_match)
        .into_any_element();
    if flat.links.is_empty() {
        return child;
    }
    // A link's leading favicon or file icon slot activates the link too.
    let favicon_start = |range: &std::ops::Range<usize>| {
        flat.favicons
            .iter()
            .chain(&flat.file_glyphs)
            .find(|(slot, _)| slot.end == range.start)
            .map_or(range.start, |(slot, _)| slot.start)
    };
    let child = super::link_interaction::LinkRanges {
        id: format!(
            "{}-{}-t{ix}",
            opts.row_key,
            opts.link
                .as_ref()
                .and_then(|ui| ui.source_session.as_deref())
                .unwrap_or_default()
        )
        .into(),
        child,
        layout: link_layout.clone(),
        links: flat
            .links
            .iter()
            .map(|(range, url)| {
                (
                    favicon_start(range)..range.end,
                    LinkTarget::new(
                        flat.original
                            .as_ref()
                            .map_or(&flat.text[range.clone()], |original| {
                                &original.text[original.offsets.original(range.start)
                                    ..original.offsets.original(range.end)]
                            }),
                        url,
                    ),
                )
            })
            .collect(),
        ui: opts.link.clone(),
    }
    .into_any_element();
    // Leading file icons of resolved file links and favicons of web links
    // paint over the shaped text.
    if flat.file_glyphs.is_empty() && flat.favicons.is_empty() {
        return child;
    }
    super::link_presentation::FileLinkGlyphs {
        id: format!("{}-file-glyphs-{ix}", opts.row_key).into(),
        child,
        layout: link_layout,
        slots: flat.file_glyphs.clone(),
        favicons: flat.favicons.clone(),
    }
    .into_any_element()
}

/// Selection tint shared with native inputs and the composer.
fn selection_wash(theme: &Theme) -> Hsla {
    theme.selection
}

/// Selection support for a plain (non-markdown) text element — the user
/// bubble. Paints the selection wash under the glyphs, registers the element
/// into the frame's document-ordered registry (so drags span into adjacent
/// markdown rows and Cmd+C joins in order), and re-registers the mouse
/// listeners. Call from a paint-phase canvas that sits UNDER the text, passing
/// the hitbox inserted in that canvas's prepaint phase.
pub(crate) fn paint_text_selection(
    window: &mut Window,
    hitbox: gpui::Hitbox,
    key: &std::sync::Arc<str>,
    text: &SharedString,
    layout: &gpui::TextLayout,
    theme: &Theme,
) {
    paint_text_selection_with_wash(window, hitbox, key, text, layout, selection_wash(theme));
}

fn paint_text_selection_with_wash(
    window: &mut Window,
    hitbox: gpui::Hitbox,
    key: &std::sync::Arc<str>,
    text: &SharedString,
    layout: &gpui::TextLayout,
    wash: Hsla,
) {
    let surface = PAINTING_SURFACE.with(Cell::get);
    paint_find_matches(window, surface, key, text, layout, None);
    if let Some(range) = super::selection::wash_range(surface, key) {
        for rect in range_rects(layout, &range, 0.0, 0.0) {
            window.paint_quad(quad(
                rect,
                px(0.0),
                wash,
                px(0.0),
                gpui::transparent_black(),
                BorderStyle::default(),
            ));
        }
    }
    REGISTRY.with(|r| {
        r.borrow_mut().push(RegEntry {
            surface,
            key: key.clone(),
            text: text.clone(),
            layout: layout.clone(),
            offsets: None,
        })
    });
    register_selection_listeners(window, hitbox, key, surface, text, layout, None);
}

/// Find-in-chat washes for one painted text element, beneath the selection
/// wash. The active match is the row's Nth occurrence, so the elements of
/// the same row painted earlier this frame tell which one is local here.
fn paint_find_matches(
    window: &mut Window,
    surface: u64,
    key: &str,
    text: &str,
    layout: &gpui::TextLayout,
    offsets: Option<&super::link_presentation::OffsetMap>,
) {
    use crate::chat_find::{ActiveMatch, Highlight, current_highlight, match_ranges};
    crate::chat_find::set_active_match(None);
    let Some(find) = current_highlight(surface) else {
        return;
    };
    let ranges = match_ranges(text, &find.needle);
    if ranges.is_empty() {
        return;
    }
    let active = find
        .active
        .as_ref()
        .filter(|(row, _)| Highlight::key_in_row(key, row))
        .and_then(|(row, ordinal)| {
            let before: usize = REGISTRY.with(|registry| {
                registry
                    .borrow()
                    .iter()
                    .filter(|e| e.surface == surface && Highlight::key_in_row(&e.key, row))
                    .map(|e| match_ranges(&e.text, &find.needle).len())
                    .sum()
            });
            ordinal.checked_sub(before)
        });
    for (ix, range) in ranges.into_iter().enumerate() {
        let range = offsets.map_or_else(|| range.clone(), |map| map.displayed_range(range.clone()));
        if Some(ix) == active {
            let mut first = None;
            match_rows(window, layout, &range, |_, row| {
                first.get_or_insert(row.bounds);
            });
            if let Some(first) = first {
                crate::chat_find::note_active_bounds(first);
            }
            crate::chat_find::set_active_match(Some(ActiveMatch {
                range,
                fill: find.active_fill,
                text: find.active_text,
            }));
            continue;
        }
        match_rows(window, layout, &range, |window, row| {
            fill_match(window, row.bounds, find.wash)
        });
    }
}

/// The active match, over its text: text colors are fixed when a line is
/// shaped, so the fill covers the match and its glyphs are painted again on
/// top. A sibling right after the text; `None` while nothing is searched.
pub(crate) fn active_match_overlay(layout: &gpui::TextLayout) -> Option<impl IntoElement + use<>> {
    let layout = layout.clone();
    crate::chat_find::highlighting().then(|| {
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                if let Some(found) = crate::chat_find::take_active_match() {
                    paint_active_match(window, &layout, &found);
                }
            },
        )
        .absolute()
        .size_full()
    })
}

fn fill_match(window: &mut Window, bounds: Bounds<gpui::Pixels>, fill: gpui::Hsla) {
    window.paint_quad(quad(
        bounds,
        px(2.0),
        fill,
        px(0.0),
        gpui::transparent_black(),
        BorderStyle::default(),
    ));
}

fn paint_active_match(
    window: &mut Window,
    layout: &gpui::TextLayout,
    found: &crate::chat_find::ActiveMatch,
) {
    match_rows(window, layout, &found.range, |window, row| {
        fill_match(window, row.bounds, found.fill);
        let text = row.text;
        for run in &text.runs {
            for glyph in run.glyphs.iter().filter(|g| row.range.contains(&g.index)) {
                let at = row.origin + glyph.position;
                let painted = if glyph.is_emoji {
                    window.paint_emoji(at, run.font_id, glyph.id, text.font_size)
                } else {
                    window.paint_glyph(at, run.font_id, glyph.id, text.font_size, found.text)
                };
                if let Err(error) = painted {
                    tracing::debug!(%error, "a found word could not be drawn");
                }
            }
        }
    });
}

/// The part of a match on one visual row.
struct MatchRow<'a> {
    bounds: Bounds<gpui::Pixels>,
    text: &'a gpui::LineLayout,
    /// Bytes of `text` in the match.
    range: Range<usize>,
    /// Where the baseline of `text` would start, were it not wrapped.
    origin: gpui::Point<gpui::Pixels>,
}

/// Every visual row of a match. Unlike [`range_rects`] it follows the text's
/// alignment, as in the centered and right-aligned columns of a table.
fn match_rows(
    window: &mut Window,
    layout: &gpui::TextLayout,
    range: &Range<usize>,
    mut paint: impl FnMut(&mut Window, MatchRow),
) {
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let align = window.text_style().text_align;
    let mut top = bounds.top();
    let mut line_start = 0;
    for line in layout.line_layouts() {
        let text = &line.unwrapped_layout;
        let baseline = (line_height - text.ascent - text.descent) / 2. + text.ascent;
        let wraps = line
            .wrap_boundaries
            .iter()
            .map(|wrap| text.runs[wrap.run_ix].glyphs[wrap.glyph_ix].index);
        let mut row_start = 0;
        for row_end in wraps.chain([text.len]) {
            let start = range.start.saturating_sub(line_start).max(row_start);
            let end = range.end.saturating_sub(line_start).min(row_end);
            if start < end {
                // Where this visual row begins, in the unwrapped line.
                let row_x = text.x_for_index(row_start);
                let spare = bounds.size.width - (text.x_for_index(row_end) - row_x);
                let left = bounds.left() - row_x
                    + match align {
                        gpui::TextAlign::Left => px(0.0),
                        gpui::TextAlign::Center => spare / 2.,
                        gpui::TextAlign::Right => spare,
                    };
                let from = text.x_for_index(start);
                let row = MatchRow {
                    bounds: Bounds::new(
                        point(left + from, top),
                        size(text.x_for_index(end) - from, line_height),
                    ),
                    text,
                    range: start..end,
                    origin: point(left, top + baseline),
                };
                paint(window, row);
            }
            row_start = row_end;
            top += line_height;
        }
        line_start += text.len + 1;
    }
}

/// The wrapping div shared by every selectable text region: markdown
/// paragraphs (and their table/list/quote kin), code lines, and the
/// transcript's user bubbles. `relative` so the selection underlay can
/// paint beneath the text, I-beam so hovering the region reads as text.
/// Link hitboxes overlay the wrapper with `.cursor_pointer()` and the
/// topmost hitbox under the mouse wins, so links inside keep the hand
/// cursor.
pub(crate) fn selectable_text_wrap() -> Div {
    div().relative().cursor(CursorStyle::IBeam)
}

pub(crate) fn selectable_text_element(
    key: std::sync::Arc<str>,
    text: SharedString,
    runs: Vec<TextRun>,
    wash: Hsla,
) -> AnyElement {
    let styled = StyledText::new(text.clone()).with_runs(runs);
    let layout = styled.layout().clone();
    let active_match = active_match_overlay(&layout);
    let underlay = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            paint_text_selection_with_wash(window, hitbox, &key, &text, &layout, wash);
        },
    )
    .absolute()
    .size_full();
    selectable_text_wrap()
        .child(underlay)
        .child(styled)
        .children(active_match)
        .into_any_element()
}

fn code_line_selection_key(row_key: &str, code_ix: usize, line_ix: usize) -> std::sync::Arc<str> {
    format!("{row_key}-code{code_ix}-line{line_ix}").into()
}

/// One painted text element, registered per frame in document order — the
/// continuity model that lets a drag span paragraphs/list items (Zed gets
/// this for free from its single-element markdown; our tree rebuilds it).
struct RegEntry {
    /// Which painted transcript this element belongs to (see
    /// `selection_frame_reset_for`); 0 for surfaces that never share a frame.
    surface: u64,
    key: std::sync::Arc<str>,
    text: SharedString,
    layout: gpui::TextLayout,
    offsets: Option<super::link_presentation::OffsetMap>,
}

thread_local! {
    /// Collapsible sections the reader opened, by surface row key and block.
    static OPEN_DETAILS: RefCell<std::collections::HashSet<SharedString>> =
        RefCell::new(std::collections::HashSet::new());
}

fn details_open(key: &SharedString) -> bool {
    OPEN_DETAILS.with(|open| open.borrow().contains(key))
}

fn toggle_details(key: &SharedString) {
    OPEN_DETAILS.with(|open| {
        let mut open = open.borrow_mut();
        if !open.remove(key) {
            open.insert(key.clone());
        }
    });
}

thread_local! {
    static REGISTRY: RefCell<Vec<RegEntry>> = const { RefCell::new(Vec::new()) };
    /// The surface currently painting: set by its reset canvas, which paints
    /// before any of its text, and stamped onto each entry it registers.
    static PAINTING_SURFACE: Cell<u64> = const { Cell::new(0) };
    /// Surfaces whose reset painted since the latest one's previous reset.
    static PAINTED_SURFACES: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// First visible highlighted line, in window coordinates, for an annotation anchor.
pub(crate) fn selected_bounds(surface: u64) -> Option<gpui::Bounds<gpui::Pixels>> {
    let spans = super::selection::selected_spans(surface);
    REGISTRY.with(|registry| {
        let registry = registry.borrow();
        spans.iter().find_map(|span| {
            let entry = registry
                .iter()
                .find(|entry| entry.surface == surface && entry.key.as_ref() == span.key)?;
            let range = entry.offsets.as_ref().map_or(span.range.clone(), |map| {
                map.displayed_range(span.range.clone())
            });
            range_rects(&entry.layout, &range, 0.0, 0.0)
                .into_iter()
                .next()
        })
    })
}

/// A zero-size canvas that clears the selection registry — paint it FIRST in
/// the transcript root (before any markdown), so each frame's registry holds
/// exactly that frame's visible text elements in paint order.
pub fn selection_frame_reset() -> impl IntoElement {
    selection_frame_reset_for(0)
}

/// `selection_frame_reset` for one of several surfaces painted in the same
/// frame (the main chat beside a side chat or subagent tab). It clears only
/// its own surface's entries and stamps the text painted after it, so
/// another transcript's reset can't wipe this one's drag anchor.
///
/// A surface that stops painting (closed side chat or subagent tab) never
/// resets again, so its entries are dropped once a full cycle of this
/// surface's resets passes without it.
pub fn selection_frame_reset_for(surface: u64) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, _, _, _| {
            PAINTING_SURFACE.with(|s| s.set(surface));
            PAINTED_SURFACES.with(|painted| {
                let mut painted = painted.borrow_mut();
                // Seeing this surface again closes a cycle: `painted` now
                // holds every surface still on screen.
                let cycle = painted.contains(&surface);
                REGISTRY.with(|r| {
                    r.borrow_mut().retain(|e| {
                        !selection_scope(&e.key).is_empty()
                            || (e.surface != surface && (!cycle || painted.contains(&e.surface)))
                    })
                });
                if cycle {
                    painted.clear();
                }
                painted.push(surface);
            });
        },
    )
    .absolute()
    .w(px(0.0))
    .h(px(0.0))
}

fn selection_scope(key: &str) -> &str {
    if key.starts_with("md-preview-") {
        key.split_once('|').map_or("", |(scope, _)| scope)
    } else {
        ""
    }
}

pub(crate) fn clear_selection_surface(prefix: &str) {
    REGISTRY.with(|r| {
        r.borrow_mut()
            .retain(|entry| !entry.key.starts_with(prefix))
    });
    if let Some(anchor) = super::selection::anchor_key().filter(|key| key.starts_with(prefix)) {
        // Closing a surface can happen before mouse-up. Retire its active
        // drag too, without disturbing a selection owned by another view.
        super::selection::end_active_drag();
        super::selection::clear_if_owner(&anchor);
    }
}

pub fn selection_surface_reset(prefix: String) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, _, _, _| REGISTRY.with(|r| r.borrow_mut().retain(|e| !e.key.starts_with(&prefix))),
    )
    .absolute()
    .w(px(0.0))
    .h(px(0.0))
}

/// `(element index, byte offset)` for a window position: the registered
/// element whose bounds contain it, else the nearest horizontally within the
/// closest vertical band. Vertical distance stays primary so dragging beyond
/// a short paragraph's edge keeps selecting that line. Horizontal distance
/// distinguishes side-by-side text such as table cells and their padding.
fn registry_point(position: gpui::Point<gpui::Pixels>) -> Option<(usize, usize)> {
    REGISTRY.with(|r| {
        let reg = r.borrow();
        let anchor = super::selection::anchor_key().unwrap_or_default();
        // A drag only resolves against its own surface, so a second
        // transcript on screen can't capture it.
        let anchor_surface = super::selection::anchor_surface();
        let mut best: Option<(usize, f32, f32)> = None;
        for (ei, entry) in reg.iter().enumerate() {
            if selection_scope(&entry.key) != selection_scope(&anchor)
                || entry.surface != anchor_surface
            {
                continue;
            }
            let b = entry.layout.bounds();
            let dx = if position.x < b.left() {
                f32::from(b.left() - position.x)
            } else if position.x > b.right() {
                f32::from(position.x - b.right())
            } else {
                0.0
            };
            let dy = if position.y < b.top() {
                f32::from(b.top() - position.y)
            } else if position.y > b.bottom() {
                f32::from(position.y - b.bottom())
            } else {
                0.0
            };
            if best.is_none_or(|(_, best_dy, best_dx)| (dy, dx) < (best_dy, best_dx)) {
                best = Some((ei, dy, dx));
            }
            if dy == 0.0 && dx == 0.0 {
                break;
            }
        }
        let (ei, _, _) = best?;
        let ix = match reg[ei].layout.index_for_position(position) {
            Ok(ix) | Err(ix) => ix,
        };
        Some((
            ei,
            reg[ei].offsets.as_ref().map_or(ix, |map| map.original(ix)),
        ))
    })
}

/// Resolve the drag head into document-ordered spans over the frame's registry
/// and store them; true if the selection changed. The selection model retains
/// spans across overlapping virtualized frames once its anchor scrolls away.
fn resolve_drag(head: (usize, usize)) -> bool {
    REGISTRY.with(|r| {
        let reg = r.borrow();
        let Some(entry) = reg.get(head.0) else {
            return false;
        };
        let scope = selection_scope(&entry.key);
        let filtered: Vec<_> = reg
            .iter()
            .enumerate()
            .filter(|(_, e)| selection_scope(&e.key) == scope && e.surface == entry.surface)
            .collect();
        let Some(index) = filtered.iter().position(|(ix, _)| *ix == head.0) else {
            return false;
        };
        let elements: Vec<_> = filtered
            .iter()
            .map(|(_, e)| (e.key.as_ref(), e.text.as_ref()))
            .collect();
        super::selection::update_drag(&elements, (index, head.1))
    })
}

/// Continue the active drag at a window position. The transcript's edge-scroll
/// driver calls this between scroll steps, so a stationary pointer keeps
/// extending through newly painted rows.
pub(crate) fn update_drag_at(position: gpui::Point<gpui::Pixels>) -> bool {
    let Some(head) = registry_point(position) else {
        return false;
    };
    resolve_drag(head)
}

/// Register this frame's window-level mouse listeners for one text element's
/// selection (Zed-markdown mechanics: window-level so a drag keeps tracking
/// outside the element's bounds; frame-scoped, so paint re-registers).
fn register_selection_listeners(
    window: &mut Window,
    hitbox: gpui::Hitbox,
    key: &std::sync::Arc<str>,
    surface: u64,
    text: &SharedString,
    layout: &gpui::TextLayout,
    offsets: Option<super::link_presentation::OffsetMap>,
) {
    use gpui::{DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};
    {
        let (key, text, layout) = (key.clone(), text.clone(), layout.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _cx| {
            if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
                return;
            }
            // Geometry alone includes text hidden behind popups or clipping.
            // Only start a selection when this surface receives the press;
            // subsequent drag events stay window-wide to span text blocks.
            if hitbox.is_hovered(window) && layout.bounds().contains(&e.position) {
                let ix = match layout.index_for_position(e.position) {
                    Ok(ix) | Err(ix) => ix,
                };
                let ix = offsets.as_ref().map_or(ix, |map| map.original(ix));
                match e.click_count {
                    2 => {
                        let range = super::selection::word_range(&text, ix);
                        super::selection::begin_with_span_in(surface, &key, &text, range);
                    }
                    n if n >= 3 => {
                        super::selection::begin_with_span_in(surface, &key, &text, 0..text.len());
                    }
                    _ => super::selection::begin_in(surface, &key, ix),
                }
                window.refresh();
            } else if super::selection::clear_if_owner(&key) {
                window.refresh();
            }
        });
    }
    {
        let key = key.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _cx| {
            if phase != DispatchPhase::Bubble || !e.dragging() {
                return;
            }
            // Only the anchor element's listener drives the drag.
            if super::selection::drag_anchor(&key).is_none() {
                return;
            }
            if update_drag_at(e.position) {
                window.refresh();
            }
        });
    }
    {
        let key = key.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, _cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if let Some(_text) = super::selection::end_drag(&key) {
                // X11 middle-click paste parity (Zed does the same).
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                _cx.write_to_primary(gpui::ClipboardItem::new_string(_text));
            }
        });
    }
}

/// The wash boxes for one byte range: one box per visual line the range
/// covers (soft wraps split it), in window coordinates from the laid-out
/// text's own geometry. `pad_x` overhangs the box horizontally (inline code);
/// `inset_y` shrinks it vertically — both 0 for a selection wash, which wants
/// full-line-height boxes that tile seamlessly across wrapped rows.
pub(crate) fn range_rects(
    layout: &gpui::TextLayout,
    range: &Range<usize>,
    pad_x: f32,
    inset_y: f32,
) -> Vec<Bounds<gpui::Pixels>> {
    range_rects_with_positions(
        layout.bounds(),
        layout.line_height(),
        range,
        pad_x,
        inset_y,
        |ix| layout.position_for_index(ix),
    )
}

fn range_rects_with_positions(
    bounds: Bounds<gpui::Pixels>,
    line_height: gpui::Pixels,
    range: &Range<usize>,
    pad_x: f32,
    inset_y: f32,
    position_for_index: impl Fn(usize) -> Option<gpui::Point<gpui::Pixels>>,
) -> Vec<Bounds<gpui::Pixels>> {
    let mut rects = Vec::new();
    let mut cur = range.start;
    // Walk the range one visual row at a time: find the furthest index that
    // still sits on the current row (binary search over glyph positions).
    let mut guard = 0;
    while cur < range.end && guard < 256 {
        guard += 1;
        let Some(mut p1) = position_for_index(cur) else {
            break;
        };
        // GPUI gives a soft-wrap boundary upstream affinity: the boundary
        // index is reported at the end of the preceding visual row. When the
        // following byte advances to a lower row, `cur` is also the start of
        // that row; use its downstream position for the range start.
        if let Some(after) = position_for_index(cur.saturating_add(1))
            && after.y > p1.y
        {
            p1 = point(bounds.left(), after.y);
        }
        // `seg_end` closes the wash on this row; `next` is the first index on
        // the following row. A soft-wrap boundary belongs to both rows, so it
        // closes this rectangle with upstream affinity and starts the next
        // rectangle with the downstream correction above.
        let (seg_end, next) = match position_for_index(range.end) {
            Some(pe) if pe.y == p1.y => (range.end, range.end),
            _ => {
                // Largest ix on this row (probes stay on char boundaries only
                // at the ends; intermediate probes just need a y).
                let (mut lo, mut hi) = (cur, range.end);
                while hi - lo > 1 {
                    let mid = lo + (hi - lo) / 2;
                    match position_for_index(mid) {
                        Some(pm) if pm.y == p1.y => lo = mid,
                        _ => hi = mid,
                    }
                }
                (lo, lo)
            }
        };
        if let Some(p2) = position_for_index(seg_end)
            && p2.x > p1.x
        {
            rects.push(Bounds::new(
                point(p1.x - px(pad_x), p1.y + px(inset_y)),
                size(
                    p2.x - p1.x + px(2.0 * pad_x),
                    line_height - px(2.0 * inset_y),
                ),
            ));
        }
        if next <= cur {
            break;
        }
        cur = next;
    }
    rects
}

#[allow(clippy::too_many_arguments)]
fn text_element(
    runs: &[InlineRun],
    size: f32,
    line_height: f32,
    bold_default: bool,
    top_ix: usize,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
) -> AnyElement {
    if let Some(image_ui) = opts.media.as_ref().and_then(|media| media.image.as_ref()) {
        if runs.iter().any(|run| run.style.image.is_some()) {
            let mut elements = Vec::new();
            let mut start = 0;
            // Layout whitespace between images is spacing, not text.
            let has_text = |runs: &[InlineRun]| runs.iter().any(|run| !run.text.trim().is_empty());
            for (index, run) in runs.iter().enumerate() {
                if let Some(image) = &run.style.image {
                    if start < index && has_text(&runs[start..index]) {
                        elements.push(text_element(
                            &runs[start..index],
                            size,
                            line_height,
                            bold_default,
                            top_ix,
                            ix.wrapping_mul(4099).wrapping_add(start + 1000),
                            opts,
                            theme,
                        ));
                    }
                    elements.push(image_ui(
                        image,
                        format!("{}-image-{ix}-{index}", opts.row_key).into(),
                        theme,
                    ));
                    start = index + 1;
                }
            }
            if start < runs.len() && has_text(&runs[start..]) {
                elements.push(text_element(
                    &runs[start..],
                    size,
                    line_height,
                    bold_default,
                    top_ix,
                    ix.wrapping_mul(4099).wrapping_add(start + 1000),
                    opts,
                    theme,
                ));
            }
            // Icons and badges with a declared size flow with the text;
            // pictures stack.
            let compact = opts.media.as_ref().and_then(|media| media.inline.as_ref());
            let inline = runs
                .iter()
                .filter_map(|run| run.style.image.as_ref())
                .all(|image| {
                    (image.height.or(image.width).is_some_and(|side| side <= 48)
                        && image.width.is_none_or(|width| width <= 160))
                        || compact.is_some_and(|compact| compact(image))
                });
            return if inline {
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .when(opts.centered, |row| row.justify_center())
                    .gap(px(6.0))
                    .children(elements)
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .when(opts.centered, |column| column.items_center())
                    .gap(px(8.0))
                    .children(elements)
                    .into_any_element()
            };
        }
    }
    if let Some(lines) = opts
        .workspace_root
        .as_deref()
        .and_then(|root| plain_file_reference_lines(runs, root))
    {
        let style = runs[0].style.clone();
        return div()
            .flex()
            .flex_col()
            .children(lines.into_iter().enumerate().map(|(line_ix, text)| {
                text_element(
                    &[InlineRun {
                        text,
                        style: style.clone(),
                    }],
                    size,
                    line_height,
                    bold_default,
                    top_ix,
                    ix.wrapping_mul(4099).wrapping_add(line_ix + 2000),
                    opts,
                    theme,
                )
            }))
            .into_any_element();
    }
    let weight = if bold_default {
        FontWeight::SEMIBOLD
    } else {
        FontWeight::NORMAL
    };
    let flat = flatten_cached(runs, weight, top_ix, ix, opts, theme);
    let inner = flat_text_element(&flat, ix, opts, theme);
    let direct_file = opts
        .workspace_root
        .as_deref()
        .and_then(|root| sole_file_reference(runs, root))
        .or_else(|| sole_image_file_link(runs));
    let content = if let Some(path) = direct_file {
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(file_icon_well(&path, theme))
            .child(div().min_w_0().flex_1().child(inner))
            .into_any_element()
    } else {
        inner
    };
    div()
        .text_size(crate::typography::ui_rems(size))
        .line_height(crate::typography::ui_rems(line_height))
        .when(opts.centered, |text| text.w_full().text_center())
        .child(content)
        .into_any_element()
}

/// The file-type icon in its small rounded well, as it leads a paragraph that
/// is one file link (a photo for an image). Inline images use the same lead.
pub(crate) fn file_icon_well(path: &str, theme: &Theme) -> AnyElement {
    div()
        .size(px(20.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .bg(crate::file_icons::well_bg(theme))
        .child(
            crate::file_icons::icon(
                crate::file_icons::FileIconIdentity::file(path),
                theme.appearance,
            )
            .size(px(14.0)),
        )
        .into_any_element()
}

/// A file icon belongs beside a link only when the whole visible paragraph is
/// one safe workspace-file target. Mixed prose and external links retain the
/// ordinary inline Markdown layout.
fn sole_workspace_file_link(runs: &[InlineRun], workspace_root: &str) -> Option<String> {
    let mut target = None;
    for run in runs.iter().filter(|run| !run.text.is_empty()) {
        if run.style.image.is_some() || run.style.task.is_some() {
            return None;
        }
        let link = run.style.link.as_deref()?;
        if link == super::mend::PENDING_LINK_URL {
            return None;
        }
        match target {
            Some(previous) if previous != link => return None,
            None => target = Some(link),
            _ => {}
        }
    }
    crate::workspace_links::resolve_workspace_file_link(target?, workspace_root)
        .map(|link| link.path)
}

/// A paragraph that is one link to an image file keeps its photo lead even
/// where no workspace root is known yet (a cloud chat whose rows are still
/// loading, or a file outside every checkout), so image links always read
/// the same.
fn sole_image_file_link(runs: &[InlineRun]) -> Option<String> {
    let mut target = None;
    for run in runs.iter().filter(|run| !run.text.is_empty()) {
        if run.style.image.is_some() || run.style.task.is_some() {
            return None;
        }
        let link = run.style.link.as_deref()?;
        match target {
            Some(previous) if previous != link => return None,
            None => target = Some(link),
            _ => {}
        }
    }
    let target = target?;
    if target == super::mend::PENDING_LINK_URL || is_web_link(target) || target.contains("://") {
        return None;
    }
    let path = target.split(['#', '?']).next().unwrap_or(target);
    crate::attachments::is_image_path(path).then(|| path.to_owned())
}

/// A model sometimes emits a bare filename after being asked for a file list
/// instead of preserving the workspace link it would normally author. Treat a
/// whole paragraph as a decorative file identity only when the token resolves
/// safely within the workspace and the icon theme recognizes it. The stricter
/// mapping check keeps version numbers, domains, and unknown dotted prose from
/// acquiring file affordances; unlike a real link, this stays non-interactive.
fn sole_plain_file_reference(runs: &[InlineRun], workspace_root: &str) -> Option<String> {
    let mut text = String::new();
    for run in runs.iter().filter(|run| !run.text.is_empty()) {
        if run.style.link.is_some()
            || run.style.image.is_some()
            || run.style.task.is_some()
            || run.style.code
        {
            return None;
        }
        text.push_str(&run.text);
    }
    let candidate = text.trim();
    if candidate.is_empty() || candidate.chars().any(char::is_whitespace) {
        return None;
    }
    let path = crate::workspace_links::resolve_workspace_file_link(candidate, workspace_root)?.path;
    crate::file_icons::has_specific_file_icon(&path).then_some(path)
}

/// Preserve hard-break file lists as one compact paragraph while giving each
/// line its own icon. Limiting this path to one uniformly styled run avoids
/// rewriting mixed inline formatting or ordinary wrapped prose.
fn plain_file_reference_lines(runs: &[InlineRun], workspace_root: &str) -> Option<Vec<String>> {
    let [run] = runs else { return None };
    if run.style.link.is_some()
        || run.style.image.is_some()
        || run.style.task.is_some()
        || run.style.code
        || !run.text.contains('\n')
    {
        return None;
    }
    let lines = run
        .text
        .lines()
        .map(str::trim)
        .map(|candidate| {
            if candidate.is_empty() || candidate.chars().any(char::is_whitespace) {
                return None;
            }
            let path =
                crate::workspace_links::resolve_workspace_file_link(candidate, workspace_root)?
                    .path;
            crate::file_icons::has_specific_file_icon(&path).then(|| candidate.to_owned())
        })
        .collect::<Option<Vec<_>>>()?;
    (lines.len() > 1).then_some(lines)
}

fn sole_file_reference(runs: &[InlineRun], workspace_root: &str) -> Option<String> {
    sole_workspace_file_link(runs, workspace_root)
        .or_else(|| sole_plain_file_reference(runs, workspace_root))
}

#[allow(clippy::too_many_arguments)]
fn render_code_block(
    language: Option<&str>,
    code: &str,
    top_ix: usize,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
    highlight: CodeHighlight,
) -> AnyElement {
    if language.is_some_and(|l| l.eq_ignore_ascii_case("mermaid")) {
        if let Some(handler) = opts.media.as_ref().and_then(|media| media.diagram.as_ref()) {
            let frame_id: SharedString = format!("{}-mermaid-{ix}", opts.row_key).into();
            let diagram = match handler(code, frame_id.clone(), theme) {
                DiagramView::Source => {
                    return render_code_block_source(
                        language, code, top_ix, ix, opts, theme, highlight,
                    );
                }
                DiagramView::Failed(reason) => {
                    let notice = code_notice(format!("{frame_id}-failure").into(), reason, theme);
                    return render_code_block_source_with_actions(
                        language,
                        code,
                        top_ix,
                        ix,
                        opts,
                        theme,
                        highlight,
                        vec![notice],
                    );
                }
                DiagramView::Diagram(diagram) => diagram,
            };
            let toggle = diagram.toggle_source.clone();
            let toggle_action = code_icon_action(
                format!("{frame_id}-source-toggle").into(),
                if diagram.show_source {
                    "Show diagram"
                } else {
                    "Show source"
                },
                if diagram.show_source {
                    crate::icons::EYE
                } else {
                    crate::icons::FILE_CODE
                },
                Rc::new(move |window, cx| toggle(window, cx)),
                theme,
            );
            if diagram.show_source {
                return render_code_block_source_with_actions(
                    language,
                    code,
                    top_ix,
                    ix,
                    opts,
                    theme,
                    highlight,
                    vec![toggle_action],
                );
            }
            let mut actions = vec![toggle_action];
            actions.extend(code_copy_button(code, ix, opts, theme));
            return code_block_frame(frame_id, language, actions, diagram.body, theme)
                .into_any_element();
        }
    }
    render_code_block_source(language, code, top_ix, ix, opts, theme, highlight)
}

fn code_icon_action(
    id: SharedString,
    label: &'static str,
    icon_path: &'static str,
    handler: Rc<dyn Fn(&mut Window, &mut gpui::App)>,
    theme: &Theme,
) -> AnyElement {
    let fade_key = id.to_string();
    div()
        .id(id)
        .size(px(CODE_ACTION_SIZE))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(crate::motion::hover_blend(
            &fade_key,
            gpui::transparent_black(),
            crate::theme::ink(0.08),
        ))
        .on_hover(crate::motion::hover_listener(fade_key))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            handler(window, cx);
        })
        .anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
            cx.new(move |_| CodeBlockTooltip(label.into())).into()
        })
        .child(
            crate::icons::icon(icon_path)
                .size(px(13.0))
                .text_color(theme.text_muted),
        )
        .into_any_element()
}

/// A passive header marker whose tooltip explains why a fence stays source.
fn code_notice(id: SharedString, message: SharedString, theme: &Theme) -> AnyElement {
    div()
        .id(id)
        .size(px(CODE_ACTION_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
            let message = message.clone();
            cx.new(move |_| CodeBlockTooltip(message)).into()
        })
        .child(
            crate::icons::icon(crate::icons::DANGER_TRIANGLE)
                .size(px(13.0))
                .text_color(theme.warning_muted),
        )
        .into_any_element()
}

fn code_copy_button(
    code: &str,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
) -> Option<AnyElement> {
    opts.copy.clone().map(|copy| {
        let copied = copy.copied_ix == Some(ix);
        let code_text: SharedString = code.to_string().into();
        let handler = copy.handler.clone();
        let fade_key = format!("{}-copy{ix}", opts.row_key);
        div()
            .id(SharedString::from(fade_key.clone()))
            .h(px(CODE_ACTION_SIZE))
            .px(px(6.0))
            .rounded(px(5.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            .bg(crate::motion::hover_blend(
                &fade_key,
                gpui::transparent_black(),
                crate::theme::ink(0.08),
            ))
            .on_hover(crate::motion::hover_listener(fade_key))
            .text_size(px(10.5))
            .text_color(theme.text_muted)
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                handler(ix, code_text.clone(), window, cx);
            })
            .anchored_tooltip(crate::tooltip::Placement::Below, |_, cx| {
                cx.new(|_| CodeBlockTooltip("Copy code".into())).into()
            })
            .child(
                crate::icons::icon(if copied {
                    crate::icons::CHECK
                } else {
                    crate::icons::COPY
                })
                .size(px(12.0))
                .text_color(theme.text_muted),
            )
            .when(copied, |el| el.child(SharedString::from("Copied")))
            .into_any_element()
    })
}

fn code_block_header(
    language: Option<&str>,
    actions: Vec<AnyElement>,
    theme: &Theme,
) -> Option<gpui::Div> {
    if language.is_none() && actions.is_empty() {
        return None;
    }
    Some(
        div()
            .h(px(CODE_HEADER_HEIGHT))
            .flex_none()
            .pl(px(CODE_PADDING_X))
            .pr(px(5.0))
            .border_b_1()
            .border_color(theme.border)
            .bg(crate::theme::ink(0.02))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .min_w_0()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .children(language.map(|lang| SharedString::from(lang.to_string()))),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .children(actions),
            ),
    )
}

/// Shared visual shell for ordinary code and generated diagram fences.
fn code_block_frame(
    id: SharedString,
    language: Option<&str>,
    actions: Vec<AnyElement>,
    body: AnyElement,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .rounded(px(10.0))
        .bg(crate::theme::ink(0.035))
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .relative()
        .children(code_block_header(language, actions, theme))
        .child(body)
}

#[allow(clippy::too_many_arguments)]
fn render_code_block_source(
    language: Option<&str>,
    code: &str,
    top_ix: usize,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
    highlight: CodeHighlight,
) -> AnyElement {
    render_code_block_source_with_actions(
        language,
        code,
        top_ix,
        ix,
        opts,
        theme,
        highlight,
        Vec::new(),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_code_block_source_with_actions(
    language: Option<&str>,
    code: &str,
    top_ix: usize,
    ix: usize,
    opts: &RenderOptions,
    theme: &Theme,
    highlight: CodeHighlight,
    mut extra_actions: Vec<AnyElement>,
) -> AnyElement {
    let mono = font(theme.font_mono.clone());
    // Per-line strings + runs through the cross-frame cache (validity: code
    // length + highlight slice identity — a fresh highlight Arc re-derives).
    let hl_key = highlight.map_or((0, 0), |h| (h.as_ptr() as usize, h.len()));
    let build = || {
        let lines: Vec<(SharedString, Vec<TextRun>)> = code
            .split('\n')
            .enumerate()
            .map(|(li, line)| {
                let spans = highlight
                    .and_then(|h| h.get(li))
                    .map(|t| &t[..])
                    .unwrap_or(&[]);
                (
                    SharedString::from(line.to_string()),
                    runs_for_syntax_line(line, spans, &mono, theme),
                )
            })
            .collect();
        Rc::new(CachedCode {
            code_len: code.len(),
            hl_key,
            lines,
        })
    };
    let cached: Rc<CachedCode> = match &opts.cache {
        Some(cache) => {
            let mut cache = cache.borrow_mut();
            cache.sync_style();
            let entry = cache
                .code
                .entry((opts.row_key.clone(), top_ix, ix))
                .or_insert_with(&build);
            if entry.code_len != code.len() || entry.hl_key != hl_key {
                *entry = build();
            }
            entry.clone()
        }
        None => build(),
    };
    // Streaming veil over appended code, tracked on the whole code text and
    // sliced per line below (paint-only run recolor — heights stay exact).
    let veil_spans = match &opts.veil {
        Some(veil) => veil.borrow_mut().advance(ix, code, opts.now),
        None => Vec::new(),
    };
    let scroll_id: SharedString = format!("{}-code{ix}", opts.row_key).into();
    let sel_wash = selection_wash(theme);
    let code_ui = opts.code.as_ref().and_then(|code| code.get(&ix)).cloned();
    let fit_content = code_ui.as_ref().is_some_and(|ui| ui.fit_content);

    let fit_button = code_ui.as_ref().map(|ui| {
        let toggle = ui.toggle_fit.clone();
        let fade_key = format!("{}-fit{ix}", opts.row_key);
        let base = if fit_content {
            crate::theme::ink(0.09)
        } else {
            gpui::transparent_black()
        };
        let hover = crate::theme::ink(if fit_content { 0.13 } else { 0.08 });
        div()
            .id(SharedString::from(fade_key.clone()))
            .size(px(CODE_ACTION_SIZE))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(crate::motion::hover_blend(&fade_key, base, hover))
            .on_hover(crate::motion::hover_listener(fade_key))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                toggle(window, cx);
            })
            .anchored_tooltip(crate::tooltip::Placement::Below, move |_, cx| {
                cx.new(move |_| {
                    CodeBlockTooltip(
                        if fit_content {
                            "Use horizontal scrolling"
                        } else {
                            "Fit content"
                        }
                        .into(),
                    )
                })
                .into()
            })
            .child(
                crate::icons::icon(crate::icons::WRAP_TEXT)
                    .size(px(13.0))
                    .text_color(theme.text_muted),
            )
    });
    let mut actions = Vec::new();
    actions.extend(fit_button.map(IntoElement::into_any_element));
    actions.append(&mut extra_actions);
    actions.extend(code_copy_button(code, ix, opts, theme));

    let lines = div()
        .map(|el| {
            if fit_content {
                el.w_full().min_w_0()
            } else {
                el.min_w_full().flex_none()
            }
        })
        .px(px(CODE_PADDING_X))
        .py(px(CODE_PADDING_Y))
        .font_family(theme.font_mono.clone())
        .text_size(px(theme.code_font_size))
        .line_height(px(theme.code_font_size * CODE_LINE_HEIGHT_RATIO))
        .map(|el| {
            if fit_content {
                el.whitespace_normal()
            } else {
                el.whitespace_nowrap()
            }
        })
        .flex()
        .flex_col()
        .children((0..cached.lines.len()).scan(0usize, move |off, li| {
            let (line, runs) = &cached.lines[li];
            let start = *off;
            *off = start + line.len() + 1; // +1 for the '\n'
            let local = slice_spans(&veil_spans, start, start + line.len());
            let runs = apply_veil(runs.clone(), &local);
            let key = code_line_selection_key(&opts.row_key, ix, li);
            Some(
                div()
                    .map(|el| {
                        if fit_content {
                            el.w_full()
                                .min_w_0()
                                .min_h(px(theme.code_font_size * CODE_LINE_HEIGHT_RATIO))
                        } else {
                            el.h(px(theme.code_font_size * CODE_LINE_HEIGHT_RATIO))
                                .flex_none()
                        }
                    })
                    .child(selectable_text_element(key, line.clone(), runs, sel_wash)),
            )
        }));

    let body: AnyElement = if let Some(ui) = code_ui.as_ref() {
        if fit_content {
            div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .child(lines)
                .into_any_element()
        } else {
            let mut scroller = div()
                .id(scroll_id)
                .w_full()
                .min_w_0()
                .flex()
                .overflow_x_scroll()
                .track_scroll(&ui.scroll)
                .child(lines);
            // A vertical wheel over code must keep bubbling to the transcript;
            // only a true horizontal gesture moves this local viewport.
            scroller.style().restrict_scroll_to_axis = Some(true);
            scroller.into_any_element()
        }
    } else {
        // Non-transcript previews keep their existing native scroll behavior.
        div()
            .id(scroll_id)
            .w_full()
            .overflow_x_scroll()
            .child(lines)
            .into_any_element()
    };

    let scrollbar = (!fit_content)
        .then(|| code_ui.as_ref())
        .flatten()
        .and_then(|ui| {
            let bar = ui.scrollbar.as_ref()?;
            let metrics = bar.metrics;
            let hover = bar.hover.clone();
            let press = bar.press.clone();
            let release_up = bar.release.clone();
            let release_out = bar.release.clone();
            let thumb_height = if bar.active {
                crate::popover::MENU_SCROLLBAR_HOVER_THUMB_WIDTH
            } else {
                crate::popover::MENU_SCROLLBAR_THUMB_WIDTH
            };
            Some(
                div()
                    .id(SharedString::from(format!("{}-scrollbar", ui.key)))
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .h(px(CODE_SCROLLBAR_HIT_HEIGHT))
                    .cursor(CursorStyle::Arrow)
                    .on_hover(move |hovered, window, cx| hover(*hovered, window, cx))
                    .on_mouse_down(gpui::MouseButton::Left, move |event, window, cx| {
                        press(event.position.x, window, cx);
                    })
                    .on_drag(
                        CodeScrollbarDrag {
                            key: ui.key.clone(),
                        },
                        |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| CodeScrollbarDragGhost)
                        },
                    )
                    .on_mouse_up(gpui::MouseButton::Left, move |_, window, cx| {
                        release_up(window, cx)
                    })
                    .on_mouse_up_out(gpui::MouseButton::Left, move |_, window, cx| {
                        release_out(window, cx)
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(
                                crate::popover::MENU_SCROLLBAR_TRACK_INSET + metrics.thumb_left
                            ))
                            .bottom(px(2.0))
                            .w(px(metrics.thumb_width))
                            .h(px(thumb_height))
                            .rounded(px(thumb_height / 2.0))
                            .bg(theme
                                .text_faint
                                .opacity(if bar.active { 0.68 } else { 0.5 })),
                    ),
            )
        });

    let frame_body = div().w_full().relative().child(body).children(scrollbar);
    let mut block = code_block_frame(
        format!("{}-code-frame{ix}", opts.row_key).into(),
        language,
        actions,
        frame_body.into_any_element(),
        theme,
    );
    if let Some(ui) = code_ui {
        let viewport_hover = ui.viewport_hover.clone();
        let drag_move = ui.drag_move.clone();
        let drag_key = ui.key;
        block = block
            .on_hover(move |hovered, window, cx| viewport_hover(*hovered, window, cx))
            .on_drag_move(
                move |event: &gpui::DragMoveEvent<CodeScrollbarDrag>, window, cx| {
                    let Some(drag) = event.dragged_item().downcast_ref::<CodeScrollbarDrag>()
                    else {
                        return;
                    };
                    if drag.key == drag_key {
                        drag_move(event.event.position.x, window, cx);
                    }
                },
            );
    }
    block.into_any_element()
}

/// Paint color for a token class — the soft syntax palette (round 9: the
/// original's mdTheme code blocks are monochrome `#e7e7e7`, but the user
/// asked for color; these are the diff pane's hues, now shared by both).
pub fn token_color(kind: HighlightKind, theme: &Theme) -> Hsla {
    theme.syntax.color(kind)
}

/// Build the exact-cover `TextRun` list for one code line from its tokens.
/// Same font everywhere — recoloring can never change layout.
/// Build paint-only runs from the neutral Tree-sitter contract.
pub fn runs_for_syntax_line(
    line: &str,
    spans: &[HighlightSpan],
    mono: &gpui::Font,
    theme: &Theme,
) -> Vec<TextRun> {
    runs_for_syntax_line_with_plain(line, spans, mono, theme.text, theme)
}

pub fn runs_for_syntax_line_with_plain(
    line: &str,
    spans: &[HighlightSpan],
    mono: &gpui::Font,
    plain_color: Hsla,
    theme: &Theme,
) -> Vec<TextRun> {
    let plain = |len: usize| TextRun {
        len,
        font: mono.clone(),
        color: plain_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut at = 0usize;
    for span in spans {
        if span.range.start > at {
            runs.push(plain(span.range.start - at));
        }
        let mut run = plain(span.range.len());
        run.color = token_color(span.kind, theme);
        runs.push(run);
        at = span.range.end;
    }
    if at < line.len() {
        runs.push(plain(line.len() - at));
    }
    runs.retain(|run| run.len > 0);
    runs
}

/// Native fixture access to actual shaped link ranges; absent in shipped builds.
#[cfg(feature = "browser-fixture")]
pub fn fixture_link(target: &str) -> Option<(gpui::Point<gpui::Pixels>, gpui::FocusHandle)> {
    super::link_interaction::fixture_link(target)
}
