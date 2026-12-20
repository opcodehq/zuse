//! The app theme — two concrete appearances, one token set.
//!
//! Colors are precomputed from an oklch-derived neutral scale (perceptually even
//! lightness steps; the same scale zuse's Tailwind theme used) into gpui [`Hsla`].
//! **Numbers drive layout, colors are paint**: layout constants live here as plain
//! numbers and never depend on which color is painted.
//!
//! # Light is designed, not inverted
//!
//! Mirroring lightness produces the classic "washed-out inverted" look, for three
//! reasons this module handles explicitly:
//!
//! 1. **Surface order flips meaning.** In dark, the main content panel is the
//!    *darkest* plane and raised surfaces get *lighter*. In light, the content
//!    panel is *white* and the shell/sidebar goes *grey* — chrome recedes by
//!    getting darker, not lighter. Popovers stay white and earn separation from a
//!    border and shadow rather than from lightness.
//! 2. **Elevation reverses.** On dark, a faint *white* wash means "raised". Its
//!    literal translation — a faint *black* wash on white — means "recessed", so
//!    the composer read as a dent instead of a plate. Light lifts with white plus
//!    a border and shadow ([`Theme::input_bg`], the elevation ladder). Fill
//!    *alphas* carry over unchanged ([`INK_FILL_SCALE`]); only hairlines scale, so
//!    a 1px edge survives a bright surround ([`INK_HAIRLINE_SCALE`]).
//! 3. **Accents must move down the scale.** The dark palette's 400-level accents
//!    (indigo/red/amber) are chosen for contrast against near-black; on white they
//!    fall to 2–4:1 and fail WCAG AA. Light mode uses the 600-level siblings at the
//!    same hue, which restores the *contrast ratio* the dark token had.
//!
//! Text follows one ladder in both appearances — strong, default, subtle,
//! faint — and each step must read weaker than the one above it; that ordering
//! is verified in [`tests::text_ladder_steps_down_in_both_appearances`]. Light
//! uses the design system's authored neutrals (#292929 / #5D5D5D / #7F7F7F)
//! rather than tones matched to dark's contrast ratios.
//!
//! Installed as a gpui [`Global`] at boot; read with [`Theme::of`].

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use gpui::{App, Global, Hsla, SharedString, hsla};
use serde::{Deserialize, Serialize};
use zuse_syntax::HighlightKind;
use zuse_theme::{
    AccentPreset, AccentSelection, Color as ModelColor, SurfacePreference, SurfaceTreatment,
    ThemeRegistry, ThemeVariant,
};

/// User-selectable accent family. A choice is one color identity, not a
/// miniature multi-hue theme: every interactive accent role stays on the same
/// authored hue in both appearances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccentColor {
    /// Zuse’s app-palette lime.
    #[default]
    #[serde(alias = "violet", alias = "indigo", alias = "red", alias = "purple")]
    Zuse,
    Orange,
    Amber,
    Green,
    #[serde(alias = "teal")]
    Cyan,
    Blue,
    Pink,
}

impl AccentColor {
    pub const ALL: [Self; 7] = [
        Self::Zuse,
        Self::Orange,
        Self::Amber,
        Self::Green,
        Self::Cyan,
        Self::Blue,
        Self::Pink,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Zuse => "Zuse",
            Self::Orange => "Orange",
            Self::Amber => "Amber",
            Self::Green => "Green",
            Self::Cyan => "Cyan",
            Self::Blue => "Blue",
            Self::Pink => "Pink",
        }
    }

    fn tokens(self, appearance: Appearance) -> AccentTokens {
        // These are deliberately authored pairs. Runtime contrast correction
        // used to gamut-clip OKLCH into sRGB and then mutate HSL lightness,
        // producing different chroma and apparent hues across light/dark.
        let (primary, strong) = match (self, appearance) {
            (Self::Zuse, mode) => {
                let color = model_color(AccentPreset::Zuse.color(match mode {
                    Appearance::Dark => zuse_theme::Appearance::Dark,
                    Appearance::Light => zuse_theme::Appearance::Light,
                }));
                (color, color)
            }
            (Self::Orange, Appearance::Dark) => (oklch(0.75, 0.18, 55.0), oklch(0.54, 0.19, 55.0)),
            (Self::Orange, Appearance::Light) => (oklch(0.50, 0.19, 55.0), oklch(0.50, 0.19, 55.0)),
            (Self::Amber, Appearance::Dark) => (oklch(0.80, 0.17, 84.0), oklch(0.52, 0.14, 84.0)),
            (Self::Amber, Appearance::Light) => (oklch(0.48, 0.14, 84.0), oklch(0.48, 0.14, 84.0)),
            (Self::Green, Appearance::Dark) => (oklch(0.75, 0.17, 150.0), oklch(0.50, 0.15, 150.0)),
            (Self::Green, Appearance::Light) => {
                (oklch(0.46, 0.14, 150.0), oklch(0.46, 0.14, 150.0))
            }
            (Self::Cyan, Appearance::Dark) => (oklch(0.76, 0.13, 205.0), oklch(0.49, 0.12, 205.0)),
            (Self::Cyan, Appearance::Light) => (oklch(0.45, 0.11, 205.0), oklch(0.45, 0.11, 205.0)),
            (Self::Blue, Appearance::Dark) => (oklch(0.70, 0.17, 255.0), oklch(0.50, 0.20, 255.0)),
            (Self::Blue, Appearance::Light) => (oklch(0.47, 0.21, 255.0), oklch(0.47, 0.21, 255.0)),
            (Self::Pink, Appearance::Dark) => (oklch(0.72, 0.18, 350.0), oklch(0.51, 0.20, 350.0)),
            (Self::Pink, Appearance::Light) => (oklch(0.48, 0.20, 350.0), oklch(0.48, 0.20, 350.0)),
        };
        AccentTokens {
            primary,
            strong,
            wash: match appearance {
                Appearance::Dark => strong.opacity(0.45),
                Appearance::Light => primary.opacity(0.10),
            },
            selection: primary.opacity(if appearance.is_dark() { 0.35 } else { 0.24 }),
            caret: primary,
            // Neutral plate: the accent text already marks the span, and an
            // accent wash under accent text read as a loud double tint.
            code_wash: wash_for(appearance, 0.08),
            activity: primary,
            glyph: GlyphPalette::for_accent(primary, strong, appearance),
        }
    }
}

impl From<AccentColor> for AccentPreset {
    fn from(value: AccentColor) -> Self {
        match value {
            AccentColor::Zuse => Self::Zuse,
            AccentColor::Orange => Self::Orange,
            AccentColor::Amber => Self::Amber,
            AccentColor::Green => Self::Green,
            AccentColor::Cyan => Self::Cyan,
            AccentColor::Blue => Self::Blue,
            AccentColor::Pink => Self::Pink,
        }
    }
}

impl From<AccentPreset> for AccentColor {
    fn from(value: AccentPreset) -> Self {
        match value {
            AccentPreset::Zuse => Self::Zuse,
            AccentPreset::Orange => Self::Orange,
            AccentPreset::Amber => Self::Amber,
            AccentPreset::Green => Self::Green,
            AccentPreset::Cyan => Self::Cyan,
            AccentPreset::Blue => Self::Blue,
            AccentPreset::Pink => Self::Pink,
        }
    }
}

/// The three authored rows of the animated 2×3 pixel glyph. Keeping this as a
/// palette entity preserves the mark's light→mid→deep personality while letting
/// every accent preset own it as one coherent family.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphPalette {
    pub light: Hsla,
    pub mid: Hsla,
    pub deep: Hsla,
}

impl GlyphPalette {
    fn for_accent(primary: Hsla, strong: Hsla, appearance: Appearance) -> Self {
        let mut light = primary;
        let mut deep = strong;
        match appearance {
            Appearance::Dark => {
                light.l = (light.l + 0.14).min(0.90);
                light.s *= 0.72;
            }
            Appearance::Light => {
                light.l = (light.l + 0.11).min(0.76);
                light.s *= 0.78;
                deep.l = (deep.l - 0.09).max(0.22);
            }
        }
        Self {
            light,
            mid: primary,
            deep,
        }
    }

    pub fn rows(self) -> [Hsla; 3] {
        [self.light, self.mid, self.deep]
    }
}

#[derive(Debug, Clone, Copy)]
struct AccentTokens {
    primary: Hsla,
    strong: Hsla,
    wash: Hsla,
    selection: Hsla,
    caret: Hsla,
    code_wash: Hsla,
    activity: Hsla,
    glyph: GlyphPalette,
}

/// Which appearance the app is painting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

impl Appearance {
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    pub fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }

    /// Map a gpui window appearance onto ours (both vibrant variants are just
    /// the blurred flavour of the same tone).
    pub fn from_window(appearance: gpui::WindowAppearance) -> Self {
        use gpui::WindowAppearance::*;
        match appearance {
            Light | VibrantLight => Self::Light,
            Dark | VibrantDark => Self::Dark,
        }
    }
}

/// Process-wide mirror of the installed theme's appearance.
///
/// The paint helpers ([`ink`], [`hairline`], [`wash`], …) are free functions
/// called from deep inside element builders that have no `cx` in scope, so they
/// read the appearance from here instead of the gpui global. Appearance is
/// genuinely process-wide — one setting for every window — so a single mirror is
/// sound; [`Theme::install`] is the only writer outside tests.
static CURRENT_APPEARANCE: AtomicU8 = AtomicU8::new(0);

/// Bumped every time the appearance actually changes.
///
/// Anything that caches *resolved colors* — most importantly the markdown
/// renderer's cross-frame `TextRun` cache, which bakes an `Hsla` into every run —
/// is only valid for the palette that produced it. Those caches were written when
/// the theme was a compile-time constant, so their validity keys cover content
/// only. Rather than thread the palette through every key, they compare this
/// counter and drop everything when it moves.
static STYLE_GENERATION: AtomicU32 = AtomicU32::new(0);

/// The appearance the context-free paint helpers are painting for.
pub fn current_appearance() -> Appearance {
    match CURRENT_APPEARANCE.load(Ordering::Relaxed) {
        1 => Appearance::Light,
        _ => Appearance::Dark,
    }
}

/// Monotonic id of the current resolved style (palette + UI typography).
pub fn style_generation() -> u32 {
    STYLE_GENERATION.load(Ordering::Relaxed)
}

/// Invalidate caches that bake resolved text styles.
pub(crate) fn bump_style_generation() {
    STYLE_GENERATION.fetch_add(1, Ordering::Relaxed);
}

fn model_appearance(appearance: zuse_theme::Appearance) -> Appearance {
    match appearance {
        zuse_theme::Appearance::Dark => Appearance::Dark,
        zuse_theme::Appearance::Light => Appearance::Light,
    }
}

fn model_color(color: ModelColor) -> Hsla {
    let (h, s, l) = rgb_to_hsl(
        color.r as f32 / 255.0,
        color.g as f32 / 255.0,
        color.b as f32 / 255.0,
    );
    hsla(h, s, l, color.a as f32 / 255.0)
}

fn harden_model_foreground(
    color: ModelColor,
    backgrounds: &[ModelColor],
    minimum: f32,
    preferred_target: Option<ModelColor>,
) -> ModelColor {
    let minimum_contrast = |candidate: ModelColor| {
        backgrounds
            .iter()
            .map(|background| candidate.contrast(*background))
            .fold(f32::INFINITY, f32::min)
    };
    if minimum_contrast(color) >= minimum {
        return color;
    }
    let mut targets = Vec::with_capacity(3);
    if let Some(target) = preferred_target {
        targets.push(target);
    }
    targets.extend([ModelColor::BLACK, ModelColor::WHITE]);
    let mut best = color;
    let mut best_contrast = minimum_contrast(color);
    for target in targets {
        for step in 1..=100 {
            let candidate = color.mix(target, step as f32 / 100.0);
            let contrast = minimum_contrast(candidate);
            if contrast > best_contrast {
                best = candidate;
                best_contrast = contrast;
            }
            if contrast >= minimum {
                return candidate;
            }
        }
    }
    best
}

/// Point the context-free paint helpers at an appearance. Called by
/// [`Theme::install`]; exposed for tests that build a theme without an `App`.
pub fn set_current_appearance(appearance: Appearance) {
    zuse_viewport::palette::set_light(!appearance.is_dark());
    let encoded = match appearance {
        Appearance::Dark => 0,
        Appearance::Light => 1,
    };
    if CURRENT_APPEARANCE.swap(encoded, Ordering::Relaxed) != encoded {
        bump_style_generation();
    }
}

/// Light-mode alpha multiplier for **fills** (hover/active washes, chip and pill
/// backgrounds).
///
/// This was 0.5 on the theory that dark ink on a bright field reads heavier and
/// should be scaled back. That theory is right for a *large* wash and badly wrong
/// for everything else: this palette leans on very low alphas for its subtle
/// fills — the composer plate is `ink(0.03)`, key caps are `ink(0.05)` — and
/// halving those produced 1.5% black on white, which is nothing. The composer
/// lost its background entirely and selected tabs stopped reading as selected.
///
/// The established light-UI scales (Primer, Radix) land subtle ≈ 3–4%, hover ≈ 8%,
/// selected ≈ 14% black — which is where the dark palette's white alphas already
/// sit. So the honest multiplier is 1: the same number in both appearances, with
/// only the *tone* flipping. Any per-state correction belongs in that state's
/// token, not in a blanket multiplier.
pub const INK_FILL_SCALE: f32 = 1.0;

/// Light-mode alpha multiplier for **hairlines** (borders, dividers, rings).
/// Opposite of fills: a 1px edge has to hold its own against a bright surround,
/// and the dark palette's white hairlines are deliberately faint. Scaling up
/// keeps separators legible instead of dissolving into the panel.
pub const INK_HAIRLINE_SCALE: f32 = 1.35;

/// Paint-only syntax colors. The hues follow the Git history graph's lane
/// palette (indigo, pink, emerald, amber, red, neutral), while light-mode
/// variants are darkened enough to remain readable as text on white.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntaxPalette {
    pub comment: Hsla,
    pub keyword: Hsla,
    pub string: Hsla,
    pub string_special: Hsla,
    pub escape: Hsla,
    pub number: Hsla,
    pub boolean: Hsla,
    pub type_name: Hsla,
    pub type_builtin: Hsla,
    pub constructor: Hsla,
    pub function: Hsla,
    pub function_builtin: Hsla,
    pub macro_name: Hsla,
    pub property: Hsla,
    pub constant: Hsla,
    pub variable: Hsla,
    pub variable_special: Hsla,
    pub parameter: Hsla,
    pub operator: Hsla,
    pub punctuation: Hsla,
    pub tag: Hsla,
    pub attribute: Hsla,
    pub label: Hsla,
    pub markup_heading: Hsla,
    pub markup_raw: Hsla,
    pub markup_link: Hsla,
    pub markup_reference: Hsla,
    pub markup_emphasis: Hsla,
    pub markup_strong: Hsla,
    pub invalid: Hsla,
}

impl SyntaxPalette {
    pub fn color(&self, kind: HighlightKind) -> Hsla {
        match kind {
            HighlightKind::Comment => self.comment,
            HighlightKind::Keyword => self.keyword,
            HighlightKind::String => self.string,
            HighlightKind::StringSpecial => self.string_special,
            HighlightKind::Escape => self.escape,
            HighlightKind::Number => self.number,
            HighlightKind::Boolean => self.boolean,
            HighlightKind::Type => self.type_name,
            HighlightKind::TypeBuiltin => self.type_builtin,
            HighlightKind::Constructor => self.constructor,
            HighlightKind::Function => self.function,
            HighlightKind::FunctionBuiltin => self.function_builtin,
            HighlightKind::Macro => self.macro_name,
            HighlightKind::Property => self.property,
            HighlightKind::Constant => self.constant,
            HighlightKind::Variable => self.variable,
            HighlightKind::VariableSpecial => self.variable_special,
            HighlightKind::Parameter => self.parameter,
            HighlightKind::Operator => self.operator,
            HighlightKind::Punctuation | HighlightKind::Embedded => self.punctuation,
            HighlightKind::Tag => self.tag,
            HighlightKind::Attribute => self.attribute,
            HighlightKind::Label => self.label,
            HighlightKind::MarkupHeading => self.markup_heading,
            HighlightKind::MarkupRaw => self.markup_raw,
            HighlightKind::MarkupLink => self.markup_link,
            HighlightKind::MarkupReference => self.markup_reference,
            HighlightKind::MarkupEmphasis => self.markup_emphasis,
            HighlightKind::MarkupStrong => self.markup_strong,
            HighlightKind::Invalid => self.invalid,
        }
    }

    fn from_variant(variant: &ThemeVariant, fallback: Self) -> Self {
        let color = |key: &str, fallback: Hsla| {
            variant
                .syntax
                .get(key)
                .copied()
                .map(model_color)
                .unwrap_or(fallback)
        };
        Self {
            comment: color("comment", fallback.comment),
            keyword: color("keyword", fallback.keyword),
            string: color("string", fallback.string),
            string_special: color("stringSpecial", fallback.string_special),
            escape: color("escape", fallback.escape),
            number: color("number", fallback.number),
            boolean: color("boolean", fallback.boolean),
            type_name: color("type", fallback.type_name),
            type_builtin: color("typeBuiltin", fallback.type_builtin),
            constructor: color("constructor", fallback.constructor),
            function: color("function", fallback.function),
            function_builtin: color("functionBuiltin", fallback.function_builtin),
            macro_name: color("macro", fallback.macro_name),
            property: color("property", fallback.property),
            constant: color("constant", fallback.constant),
            variable: color("variable", fallback.variable),
            variable_special: color("variableSpecial", fallback.variable_special),
            parameter: color("parameter", fallback.parameter),
            operator: color("operator", fallback.operator),
            punctuation: color("punctuation", fallback.punctuation),
            tag: color("tag", fallback.tag),
            attribute: color("attribute", fallback.attribute),
            label: color("label", fallback.label),
            markup_heading: color("markupHeading", fallback.markup_heading),
            markup_raw: color("markupRaw", fallback.markup_raw),
            markup_link: color("markupLink", fallback.markup_link),
            markup_reference: color("markupReference", fallback.markup_reference),
            markup_emphasis: color("markupEmphasis", fallback.markup_emphasis),
            markup_strong: color("markupStrong", fallback.markup_strong),
            invalid: color("invalid", fallback.invalid),
        }
    }

    fn dark(text: Hsla, comment: Hsla, danger: Hsla) -> Self {
        // Same sources and 72% saturation treatment as history::graph_color.
        let indigo = git_graph_tone(hsla(83. / 360., 0.72, 0.46, 1.));
        let pink = git_graph_tone(oklch(0.718, 0.202, 349.761));
        let emerald = git_graph_tone(oklch(0.765, 0.177, 163.223));
        let amber = git_graph_tone(oklch(0.828, 0.189, 84.429));
        let red = git_graph_tone(danger);
        Self {
            comment,
            keyword: indigo,
            string: emerald,
            string_special: pink,
            escape: pink,
            number: amber,
            boolean: amber,
            type_name: amber,
            type_builtin: emerald,
            constructor: amber,
            function: indigo,
            function_builtin: pink,
            macro_name: pink,
            property: amber,
            constant: emerald,
            variable: text,
            variable_special: pink,
            parameter: text,
            operator: text,
            punctuation: text,
            tag: pink,
            attribute: amber,
            label: amber,
            markup_heading: indigo,
            markup_raw: emerald,
            markup_link: pink,
            markup_reference: amber,
            markup_emphasis: pink,
            markup_strong: indigo,
            invalid: red,
        }
    }

    fn light(text: Hsla, comment: Hsla, danger: Hsla) -> Self {
        // Match the light graph's hue families at text-safe lightness.
        let indigo = git_graph_tone(oklch(0.47, 0.20, 276.966));
        let pink = git_graph_tone(oklch(0.47, 0.17, 0.584));
        let emerald = git_graph_tone(oklch(0.46, 0.11, 163.225));
        let amber = git_graph_tone(oklch(0.47, 0.12, 48.998));
        let red = git_graph_tone(danger);
        Self {
            comment,
            keyword: indigo,
            string: emerald,
            string_special: pink,
            escape: pink,
            number: amber,
            boolean: amber,
            type_name: amber,
            type_builtin: emerald,
            constructor: amber,
            function: indigo,
            function_builtin: pink,
            macro_name: pink,
            property: amber,
            constant: emerald,
            variable: text,
            variable_special: pink,
            parameter: text,
            operator: text,
            punctuation: text,
            tag: pink,
            attribute: amber,
            label: amber,
            markup_heading: indigo,
            markup_raw: emerald,
            markup_link: pink,
            markup_reference: amber,
            markup_emphasis: pink,
            markup_strong: indigo,
            invalid: red,
        }
    }

    fn for_appearance(appearance: Appearance, text: Hsla, comment: Hsla, danger: Hsla) -> Self {
        match appearance {
            Appearance::Dark => Self::dark(text, comment, danger),
            Appearance::Light => Self::light(text, comment, danger),
        }
    }
}

/// Git history intentionally softens lane saturation so the graph remains
/// colorful without competing with content. Syntax uses the same treatment.
fn git_graph_tone(mut color: Hsla) -> Hsla {
    color.s *= 0.72;
    color
}

/// The app theme. Two concrete instances — [`Theme::dark`] and [`Theme::light`].
#[derive(Debug, Clone)]
pub struct Theme {
    /// Which appearance these tokens were built for.
    pub appearance: Appearance,
    /// Stable id of the resolved theme variant.
    pub variant_id: SharedString,
    /// Stable id of the family that owns [`Self::variant_id`].
    pub family_id: SharedString,
    /// Whether the base theme or a user preset owns interactive identity.
    pub accent_selection: AccentSelection,
    /// Effective wallpaper overlay; manual theme/accent selections remain intact.
    pub wallpaper_color: Option<zuse_theme::Color>,
    /// The persisted policy that resolved [`Self::surface_treatment`].
    pub surface_preference: SurfacePreference,
    /// The effective treatment after applying [`Self::surface_preference`] to
    /// the selected variant's recommendation.
    pub surface_treatment: SurfaceTreatment,
    /// The selected interactive accent used to build this theme.
    pub accent_color: AccentColor,

    // ---- paint: neutral surfaces ----
    /// Main content panel. Dark: the deepest plane (#060606). Light: pure white —
    /// long-form content reads best on an unbroken white field.
    pub bg: Hsla,
    /// Shell / sidebar surface. Dark: one step *up* from `bg`. Light: one step
    /// *down* (grey) — chrome recedes from the content plane in both, which is
    /// the direction a naive invert gets backwards.
    pub surface: Hsla,
    /// Raised surface: opaque pills and chips that sit proud of the panel.
    /// Dark: lighter than `surface`. Light: white, separated by `border` +
    /// shadow rather than by lightness.
    pub surface_raised: Hsla,

    // ---- paint: elevation ladder ----
    //
    // Dark mode distinguishes floating planes by lightness, and the steps are
    // *small* (#0e → #10 → #16 → #1e). They are not interchangeable: collapsing
    // them onto one token visibly lifts popovers off their intended plane.
    //
    // Light mode cannot use the same trick, because the content plane is already
    // white and there is nothing lighter to climb to. All three land on white and
    // let `border` + shadow carry the separation instead — the standard light-UI
    // answer, and the reason this is a ladder of tokens rather than an arithmetic
    // offset applied to one.
    /// Inline card resting on the main panel (auth gate, empty-state cards).
    pub surface_card: Hsla,
    /// Modal dialog, floating over a [`Theme::scrim`].
    pub surface_dialog: Hsla,
    /// Popover, menu and command-palette surface — the highest plane.
    pub surface_overlay: Hsla,
    /// Hover wash for interactive rows/buttons.
    pub element_hover: Hsla,
    /// Active/selected wash.
    pub element_active: Hsla,
    /// Selected rows, tabs and navigation items (the design system's
    /// `bg-selected`: #F5F5F5 in Zuse Light).
    pub bg_selected: Hsla,
    /// Hairline border (#F2F2F2 in Zuse Light).
    pub border: Hsla,
    /// Stronger border for focused/raised edges.
    pub border_strong: Hsla,

    // ---- paint: text ----
    //
    // The design system's text ladder is strong → default → subtle:
    // `text_strong` for primary headings, titles and selected labels, `text`
    // for body copy, `text_muted` (the subtle role) for metadata.
    /// Strong text: primary headings, titles and selected labels (#292929 in
    /// Zuse Light).
    pub text_strong: Hsla,
    /// Default body text (#5D5D5D in Zuse Light).
    pub text: Hsla,
    /// Subtle text: timestamps, metadata, secondary labels (#7F7F7F in Zuse
    /// Light).
    pub text_muted: Hsla,
    /// Faint text: placeholders, disabled.
    pub text_faint: Hsla,
    /// One notch below `text_muted` — the diff file-path tone. It exists as its
    /// own token rather than being folded into `text_muted` because the dark
    /// value was sampled (#989898) and folding it would shift that label, which
    /// is a palette change dressed up as a refactor.
    pub text_dim: Hsla,

    // ---- paint: high-contrast solid (primary buttons) ----
    /// The maximum-contrast solid fill: near-white on dark, near-black on light.
    /// This is the primary button plate.
    pub solid: Hsla,
    /// Label/icon color on top of [`Self::solid`] — its inverse.
    pub on_solid: Hsla,

    // ---- paint: accents ----
    /// Primary tone in the selected accent family.
    pub accent: Hsla,
    /// Stronger accent for fills that carry [`Self::on_accent`] text.
    pub accent_strong: Hsla,
    /// Low-emphasis wash of the same accent for tinted identity surfaces.
    pub accent_wash: Hsla,
    /// Label color on top of [`Self::accent_strong`].
    pub on_accent: Hsla,
    /// Danger — red (errors, stop button).
    pub danger: Hsla,
    /// Softer danger for secondary/inline error copy.
    pub danger_muted: Hsla,
    /// Warning — amber (offline notices, awaiting-input).
    pub warning: Hsla,
    /// Softer warning for secondary copy.
    pub warning_muted: Hsla,
    /// Success / online — emerald.
    pub success: Hsla,
    /// Working / streaming indicator in the selected accent family.
    pub busy: Hsla,
    /// Three-tone animated pixel glyph palette in the selected accent family.
    pub glyph: GlyphPalette,
    /// Softer success for text on a success-tinted chip.
    pub success_muted: Hsla,

    // ---- paint: components ----
    /// Hover tone for an *opaque* raised pill. Hover must brighten the plate in
    /// dark mode, never swap it for a translucent wash (that made pills go
    /// see-through — user-reported); in light mode it darkens instead, same idea.
    pub surface_raised_hover: Hsla,
    /// Recessed band behind a palette/picker header or footer strip. Translucent
    /// so the glass still reads through.
    pub band: Hsla,
    /// The composer pill and other input plates.
    ///
    /// Its own token because "lifted" inverts between appearances. On dark, a
    /// faint *white* wash over near-black reads as raised. The literal light
    /// translation — a faint *black* wash on white — reads as **recessed**, a dent
    /// rather than a plate, which is why the prompt looked like bare text on a
    /// smudge. Light mode lifts the way light UIs actually do: pure white, with
    /// the border and shadow carrying the elevation.
    pub input_bg: Hsla,
    /// Text-selection highlight in the composer and inputs.
    pub selection: Hsla,
    /// Terminal block cursor.
    pub cursor: Hsla,
    /// Composer text caret in the selected accent family.
    pub caret: Hsla,
    /// Destructive-action button fill (danger plate, carries [`Self::on_accent`]).
    pub danger_strong: Hsla,

    // ---- paint: code & diff ----
    /// Inline-code text: neutral strong ink, not the accent.
    pub code_text: Hsla,
    /// Inline-code wash behind [`Self::code_text`].
    pub code_wash: Hsla,
    /// Shared paint-only syntax palette.
    pub syntax: SyntaxPalette,
    /// Diff: added lines.
    pub diff_add: Hsla,
    /// Diff: deleted lines.
    pub diff_del: Hsla,
    /// Diff: hunk-header wash (bluish grey).
    pub diff_hunk_bg: Hsla,

    /// Theme-owned terminal background, selection, and ANSI16 palette.
    pub terminal: TerminalColors,

    // ---- fonts ----
    /// UI font family: SF Pro (the macOS system UI font) by default, bundled
    /// Geist on platforms without it, or the user's device-local choice. The
    /// interface uses only its regular (400) and medium (500) weights.
    pub font_sans: SharedString,
    /// Fixed Geist chrome for code-adjacent surfaces and recovery controls.
    pub font_sans_fixed: SharedString,
    /// User-selected family for code, diffs, and file editors.
    pub font_mono: SharedString,
    /// User-selected family for terminal output.
    pub font_terminal: SharedString,
    /// Absolute pixel sizes for those two surfaces. They live on the theme
    /// because every render site that needs them already holds a `Theme`.
    pub code_font_size: f32,
    pub terminal_font_size: f32,
    /// Explicit system fallbacks, for callers that want to skip the lookup.
    pub font_sans_fallback: SharedString,
    pub font_mono_fallback: SharedString,
}

#[derive(Debug, Clone)]
pub struct TerminalColors {
    pub background: Hsla,
    pub foreground: Hsla,
    pub selection: Hsla,
    pub ansi: [Hsla; 16],
}

impl TerminalColors {
    fn from_variant(variant: &ThemeVariant) -> Self {
        Self {
            background: model_color(variant.terminal.background),
            foreground: model_color(variant.terminal.foreground),
            selection: model_color(variant.terminal.selection),
            ansi: variant.terminal.ansi.map(model_color),
        }
    }

    fn zuse(appearance: Appearance) -> Self {
        let id = match appearance {
            Appearance::Dark => "zuse-dark",
            Appearance::Light => "zuse-light",
        };
        let registry = ThemeRegistry::active();
        Self::from_variant(registry.variant(id).expect("Zuse terminal palette exists"))
    }
}

impl Theme {
    /// The green three-tone palette of the retro pixel loader that marks
    /// work in progress (actions, working chats), whatever the accent.
    pub fn loader_glyph(&self) -> GlyphPalette {
        AccentColor::Green.tokens(self.appearance).glyph
    }
    // ---- numbers drive layout (px) ----
    /// Frost translucency over the blurred window background (macOS vibrancy
    /// or Windows Acrylic). Linux stays opaque because compositor blur is not
    /// guaranteed; a merely transparent window would expose the raw desktop.
    /// Darkness matched by eye to a reference Electron app's dark glass. That
    /// scrim is 0.76 over `hsl(0 0% 3%)`, but it sits on Electron's
    /// `under-window` vibrancy MATERIAL, which pre-darkens the blur; our bare
    /// backdrop blur has no material layer, so the scrim runs heavier to land
    /// on the same perceived tone (see [`Theme::glass`]). Since lightened so
    /// the sidebar reads as glass rather than a tinted slab; the contrast
    /// guard in [`Theme::glass`] still raises it where shell text needs it.
    pub const GLASS_ALPHA: f32 = if cfg!(any(target_os = "macos", target_os = "windows")) {
        0.68
    } else {
        1.0
    };
    /// Light-mode frost alpha — glass-forward, like dark mode.
    ///
    /// A light tint controls the blur less than a dark one: the desktop's
    /// colour bleeds through more readily, so light frost runs *heavier* than
    /// an equal-looking dark frost to keep the chrome on a known-enough
    /// background for its labels (macOS light sidebars do the same — their
    /// vibrancy material is mostly white). Floating cards compensate further:
    /// see [`Self::glass_overlay`], where light coverage steps up to keep menu
    /// text legible over an unknown backdrop.
    pub const GLASS_ALPHA_LIGHT: f32 = if cfg!(any(target_os = "macos", target_os = "windows")) {
        0.80
    } else {
        1.0
    };
    /// Main-panel header height (zuse `h-11`) — in-card headers (changes pane).
    pub const HEADER_HEIGHT: f32 = 44.0;
    /// The unified window titlebar (traffic lights + cluster + tabs). Content
    /// rides [`Self::TITLEBAR_TOP_PAD`] lower than center so the air above
    /// matches the perceived gap to the inset card below (border + card body).
    pub const TITLEBAR_HEIGHT: f32 = 38.0;
    /// Top-only padding moves the flex center by half this value. On macOS,
    /// 38 / 2 + 4 / 2 = 21 matches the native traffic lights' center.
    pub const TITLEBAR_TOP_PAD: f32 = 4.0;
    /// The header band over the conversation and its side pane, which
    /// carries tabs: taller than the window's titlebar, and its row drops
    /// to [`Self::SESSION_TITLEBAR_TOP_PAD`], so a tab sits as far below the
    /// card's top edge as it sits in from the card's left edge.
    pub const SESSION_TITLEBAR_HEIGHT: f32 = 46.0;
    pub const SESSION_TITLEBAR_TOP_PAD: f32 = 8.0;
    /// Reserved status strip under the content outlet (zuse `h-6`) — the
    /// WorkingIndicator row; reserving it keeps the composer from shifting.
    pub const STATUS_STRIP_HEIGHT: f32 = 24.0;
    /// Height of the gradient that fades the transcript into the panel
    /// background at its bottom edge. The transcript's last row must pad
    /// itself past this band so settled content (message text, the
    /// hover-revealed timestamp) never sits inside the fade when scrolled
    /// to the bottom.
    pub const TRANSCRIPT_FADE_BAND: f32 = 24.0;
    /// Message bubble corner radius.
    pub const BUBBLE_RADIUS: f32 = 16.0;
    /// Panel / card corner radius.
    pub const PANEL_RADIUS: f32 = 10.0;
    /// Small control radius (buttons, chips).
    pub const CONTROL_RADIUS: f32 = 6.0;
    /// Base spacing steps.
    pub const SPACE_XS: f32 = 4.0;
    pub const SPACE_SM: f32 = 8.0;
    pub const SPACE_MD: f32 = 12.0;
    pub const SPACE_LG: f32 = 16.0;
    /// Optical separation for a tightly coupled title/description stack.
    /// This is intentionally outside the base spacing ladder: it corrects
    /// line-box whitespace rather than separating layout regions.
    pub const TEXT_STACK_GAP: f32 = 1.0;

    /// The selected theme's shell tint painted over the blurred window
    /// background (macOS glass). Keeping the hue theme-owned matters when a
    /// user forces frost onto a palette authored for an opaque workbench: a
    /// fixed Zuse grey would erase that palette's identity.
    pub fn glass(&self) -> Hsla {
        if self.surface_treatment == SurfaceTreatment::Opaque {
            return self.surface;
        }
        let base = match self.appearance {
            Appearance::Dark => Self::GLASS_ALPHA,
            Appearance::Light => Self::GLASS_ALPHA_LIGHT,
        };
        self.surface
            .opacity(self.contrast_checked_glass_alpha(base))
    }

    /// Raise a requested tint's coverage until primary and muted shell text
    /// remain legible against the adverse desktop luminance for this
    /// appearance. A theme with unusually delicate contrast may therefore get
    /// denser glass, never silently broken text.
    fn contrast_checked_glass_alpha(&self, base: f32) -> f32 {
        self.contrast_checked_tint_alpha(self.surface, base, self.window_backdrop())
    }

    /// The desktop the window glass is guarded against. The compositor blurs
    /// whatever sits behind the window before our tint lands, which averages
    /// away pure white or black, so the shell checks a softened extreme. In-app
    /// frosted surfaces keep [`Self::adverse_backdrop`]: their blur runs over
    /// content we do not control the brightness of.
    fn window_backdrop(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => grey(0xd8),
            Appearance::Light => grey(0x28),
        }
    }

    /// Increase tint coverage only as far as needed for Zuse's shared text
    /// roles. This is used for both window glass and in-app frosted surfaces,
    /// whose blurred content can otherwise invalidate an imported palette's
    /// original solid-background assumptions.
    fn contrast_checked_tint_alpha(&self, tint: Hsla, base: f32, backdrop: Hsla) -> f32 {
        for step in 0..=20 {
            let alpha = base + (1.0 - base) * step as f32 / 20.0;
            let composite = flatten(tint.opacity(alpha), backdrop);
            if painted_contrast(self.text, composite) >= 4.5
                && painted_contrast(self.text_muted, composite) >= 3.0
            {
                return alpha;
            }
        }
        1.0
    }

    fn adverse_backdrop(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => grey(0xff),
            Appearance::Light => grey(0),
        }
    }

    /// Whether this appearance paints translucent chrome over the blurred
    /// desktop. Window-glass recipes such as translucent chrome and per-glyph
    /// edge fades must gate on this, not on
    /// [`Self::GLASS_ALPHA`]: that constant is platform-wide, while the frost
    /// alpha (and with it whether glass is on at all) is per-appearance.
    pub fn is_glass(&self) -> bool {
        self.glass().a < 1.0
    }

    /// Coverage of the content cards (conversation, right pane) over the
    /// window glass: denser than the sidebar, so the desktop tints through
    /// faintly and the cards still read as the working plane.
    pub const CARD_GLASS_ALPHA: f32 = 0.82;

    /// Shared background for the conversation card, the right pane and the
    /// panes inside it, so content panes read as one plane beside the
    /// sidebar. Over the window glass it is a faint frost (see
    /// [`Self::CARD_GLASS_ALPHA`]); opaque, it is the solid panel tone.
    pub fn panel_bg(&self) -> Hsla {
        if !self.is_glass() {
            return self.bg;
        }
        self.bg.opacity(self.contrast_checked_tint_alpha(
            self.bg,
            Self::CARD_GLASS_ALPHA,
            flatten(self.glass(), self.window_backdrop()),
        ))
    }

    /// Whether FLOATING surfaces (popovers, the composer pill) paint their
    /// backdrop blur and translucent tints. Unlike [`Self::is_glass`] this is
    /// scene-level: the blur runs on in-app content inside the window, not on
    /// the desktop behind it, so it needs no compositor vibrancy — macOS
    /// rasterizes it in Metal, Linux in wgpu, and Windows in Direct3D.
    /// Windows window chrome uses native Acrylic independently of these
    /// scene-level blurs.
    pub fn is_frost(&self) -> bool {
        self.surface_treatment == SurfaceTreatment::Frosted
            && cfg!(any(
                target_os = "macos",
                target_os = "linux",
                target_os = "windows"
            ))
    }

    /// Theme-owned hover wash for chrome that sits on glass (sidebar rows,
    /// tabs, titlebar buttons). The importer maps this role from the source
    /// theme, so forcing frost does not reintroduce Zuse's neutral hover.
    pub fn glass_hover(&self) -> Hsla {
        self.element_hover
    }

    /// Preserve the theme's text hierarchy on floating surfaces. Small labels
    /// need readable contrast after both their alpha and the glass are painted;
    /// replacing authored colors with fixed foreground opacities loses that.
    pub fn for_popup(&self) -> Self {
        let mut popup = self.clone();
        if self.is_frost() {
            if matches!(self.appearance, Appearance::Dark) {
                popup.text_muted = self.text.opacity(0.64);
                popup.text_faint = self.text.opacity(0.48);
                return popup;
            }
            // Use the least coverage primary text allows. Correcting muted
            // text can reduce the coverage requested by glass_overlay, so its
            // previous result is not a stable background for this calculation.
            let mut primary_surface = self.clone();
            primary_surface.text_muted = self.text;
            let background = flatten(
                primary_surface.glass_overlay(),
                flatten(self.glass(), self.adverse_backdrop()),
            );
            // Keep light glass transparent; strengthen its foreground instead
            // of increasing the fill when content underneath is dark.
            if matches!(self.appearance, Appearance::Light)
                && painted_contrast(popup.text, background) < 4.5
            {
                for step in 1..=100 {
                    popup.text = mix(self.text, grey(0), step as f32 / 100.0);
                    if painted_contrast(popup.text, background) >= 4.5 {
                        break;
                    }
                }
            }
            for color in [
                &mut popup.text_muted,
                &mut popup.text_dim,
                &mut popup.text_faint,
            ] {
                let original = *color;
                if painted_contrast(original, background) >= 4.5 {
                    continue;
                }
                for step in 1..=100 {
                    *color = mix(original, popup.text, step as f32 / 100.0);
                    if painted_contrast(*color, background) >= 4.5 {
                        break;
                    }
                }
            }
        }
        popup
    }

    /// Settings uses the app palette, including its authored light background.
    pub fn for_settings_surface(&self) -> Self {
        self.clone()
    }

    pub fn settings_frame_bg(&self) -> Hsla {
        match self.variant_id.as_ref() {
            "zuse-dark" => zuse_viewport::settings_style::FRAME_BG,
            "zuse-light" => hsla(0., 0., 0.94, 1.),
            _ => self.surface_raised,
        }
    }

    /// The theme-owned tint floating cards paint over their backdrop blur (see
    /// [`crate::frost::frosted`]). Light frost has fixed coverage so content
    /// remains visible through it. Dark floating cards use composer_sidebar_tint.
    pub fn glass_overlay(&self) -> Hsla {
        if !self.is_frost() {
            return self.surface_overlay;
        }
        // Light glass must keep the blurred scene visible. A contrast guard
        // against solid black raised this to 85–100%, effectively selecting
        // opaque material even when the user explicitly chose frost.
        if matches!(self.appearance, Appearance::Light) {
            return self.surface_overlay.opacity(0.45);
        }
        self.surface_overlay
            .opacity(self.contrast_checked_tint_alpha(
                self.surface_overlay,
                0.50,
                self.adverse_backdrop(),
            ))
    }

    /// Compensated tint for the composer and dark floating surfaces. Preserve
    /// the original dark glass recipe, including its 15% scene coverage.
    /// The composer pill's fill: the dark frosted tint on dark glass, the
    /// input glass otherwise. Shared by controls that should read as the
    /// same material (the titlebar's project-action button).
    pub fn composer_surface_bg(&self) -> Hsla {
        if self.is_frost() && matches!(self.appearance, Appearance::Dark) {
            self.composer_sidebar_tint()
        } else {
            self.input_glass_bg()
        }
    }

    /// The composer pill's edge: a translucent cool silver/slate on frost
    /// (sits more naturally there than the general-purpose separator), the
    /// theme border otherwise.
    pub fn composer_surface_border(&self) -> Hsla {
        if self.is_frost() {
            match self.appearance {
                Appearance::Dark => hsla(210.0 / 360.0, 0.18, 0.78, 0.09),
                Appearance::Light => hsla(210.0 / 360.0, 0.18, 0.32, 0.10),
            }
        } else {
            self.border
        }
    }

    pub fn composer_sidebar_tint(&self) -> Hsla {
        let target = if self.is_glass() {
            flatten(self.bg.opacity(0.4), flatten(self.glass(), self.bg))
        } else {
            self.bg
        };
        let canvas = flatten(self.glass(), self.bg);
        let canvas = hsl_to_rgb(canvas.h, canvas.s, canvas.l);
        let target = hsl_to_rgb(target.h, target.s, target.l);
        let mut alpha: f32 = 0.60;
        for (base, desired) in canvas.into_iter().zip(target) {
            let needed = if desired > base {
                (desired - base) / (1.0 - base).max(f32::EPSILON)
            } else {
                (base - desired) / base.max(f32::EPSILON)
            };
            alpha = alpha.max(needed);
        }
        let rgb = std::array::from_fn::<_, 3, _>(|i| {
            ((target[i] - canvas[i] * (1.0 - alpha)) / alpha).clamp(0.0, 1.0)
        });
        let (h, s, l) = rgb_to_hsl(rgb[0], rgb[1], rgb[2]);
        hsla(h, s, l, 0.15)
    }

    /// Shared fill for the composer, queue tray, and input panels. Without
    /// frost, composite the theme's input tint onto the page to preserve its
    /// color while hiding the transcript and overlapping surfaces underneath.
    /// Light frost retains fixed translucent coverage; dark input panels keep
    /// their original contrast-checked tint.
    pub fn input_glass_bg(&self) -> Hsla {
        // input_bg may be a translucent white/black wash. Resolve the intended
        // input tone before applying the material's coverage.
        let tint = flatten(self.input_bg, self.bg);
        if !self.is_frost() {
            return tint;
        }
        if matches!(self.appearance, Appearance::Light) {
            return tint.opacity(0.35);
        }
        let window = flatten(self.glass(), self.adverse_backdrop());
        self.input_bg.opacity(self.contrast_checked_tint_alpha(
            self.input_bg,
            self.input_bg.a,
            window,
        ))
    }

    /// Whether floating popovers, menus and dialogs wear the glass material:
    /// a translucent tone over a backdrop blur. Every appearance uses it
    /// whatever the window treatment — the blur is scene-level, so it needs
    /// no compositor vibrancy, and the tint is dense enough to read alone.
    pub fn floating_glass(&self) -> bool {
        cfg!(any(
            target_os = "macos",
            target_os = "linux",
            target_os = "windows"
        ))
    }

    /// The tone glass popovers tint with: the elevated tone on dark, the
    /// card tone (white) on light.
    fn popover_glass_tint(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => self.surface_raised,
            Appearance::Light => self.surface_card,
        }
    }

    /// Coverage of the glass popover tint: 78% of the elevated tone on dark,
    /// 82% of the card tone on light, raised only as far as text contrast
    /// needs over the most adverse scene underneath.
    pub fn popover_glass_alpha(&self) -> f32 {
        let base = match self.appearance {
            Appearance::Dark => 0.92,
            Appearance::Light => 0.92,
        };
        self.contrast_checked_tint_alpha(self.popover_glass_tint(), base, self.adverse_backdrop())
    }

    /// Fill for glass popovers, menus and dialogs: the tint at
    /// [`Self::popover_glass_alpha`] under a faint top-to-bottom white sheen.
    /// Without [`Self::floating_glass`] it is the opaque overlay tone.
    pub fn popover_glass_fill(&self) -> gpui::Background {
        if !self.floating_glass() {
            return self.surface_overlay.opacity(1.0).into();
        }
        // A flat neutral plate: dense enough to read as a solid card, with
        // just enough of the blur showing through to keep it light.
        self.popover_glass_tint()
            .opacity(self.popover_glass_alpha())
            .into()
    }

    /// The glass card's hairline ring (its 1px border): white on dark, ink
    /// on light.
    pub fn popover_glass_border(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => hsla(0.0, 0.0, 1.0, 0.075),
            Appearance::Light => hsla(0.0, 0.0, 0.0, 0.09),
        }
    }

    /// Edge treatment for glass popovers: a 1px top highlight and a soft
    /// drop. A spread ring would paint under the whole translucent card, so
    /// the hairline ring is the card's border instead.
    pub fn popover_glass_shadows(&self) -> Vec<gpui::BoxShadow> {
        let (highlight, drop) = match self.appearance {
            Appearance::Dark => (0.05, 0.5),
            Appearance::Light => (0.8, 0.14),
        };
        vec![
            gpui::BoxShadow::new(gpui::px(0.0), gpui::px(1.0), hsla(0.0, 0.0, 1.0, highlight))
                .inset(),
            gpui::BoxShadow::new(gpui::px(0.0), gpui::px(10.0), hsla(0.0, 0.0, 0.0, drop))
                .blur_radius(gpui::px(28.0))
                .spread_radius(gpui::px(-10.0)),
        ]
    }

    /// The composer card's fill: a near-opaque glass plate (blur shows only
    /// at the edges of what scrolls under it). Light keeps the card tone.
    pub fn composer_glass_bg(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark if self.variant_id.as_ref() == "zuse-dark" => {
                hsla(0.0, 0.0, 0.118, 0.9)
            }
            Appearance::Dark => {
                flatten(self.surface_raised.opacity(0.6), self.surface_card).opacity(0.9)
            }
            Appearance::Light => self.surface_card.opacity(0.94),
        }
    }

    pub(crate) fn wallpaper_composer_fill(&self, input_opacity: u8) -> Hsla {
        let fill = self.composer_glass_bg();
        if input_opacity >= 100 {
            return fill;
        }
        fill.opacity(self.contrast_checked_tint_alpha(
            fill,
            fill.a * f32::from(input_opacity) / 100.0,
            self.adverse_backdrop(),
        ))
    }

    /// The composer card's edge: white at 8% on dark, a softened theme border
    /// on light.
    pub fn composer_glass_border(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => hsla(0.0, 0.0, 1.0, 0.08),
            Appearance::Light => self.border.opacity(self.border.a * 0.7),
        }
    }

    /// Fill of a raised, embossed control. Reserved for the few selected
    /// states that use it (the active tab and segment); most controls are flat.
    pub fn emboss_fill(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => hsla(0.0, 0.0, 0.13, 1.0),
            Appearance::Light => hsla(0.0, 0.0, 1.0, 1.0),
        }
    }

    /// The embossed control's lit top edge.
    pub fn emboss_rim(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => hsla(0.0, 0.0, 1.0, 0.16),
            Appearance::Light => hsla(0.0, 0.0, 1.0, 1.0),
        }
    }

    /// The embossed control's small contact shadow.
    pub fn emboss_shadow(&self) -> Vec<gpui::BoxShadow> {
        let alpha = match self.appearance {
            Appearance::Dark => 0.45,
            Appearance::Light => 0.14,
        };
        vec![
            gpui::BoxShadow::new(gpui::px(0.0), gpui::px(1.0), hsla(0.0, 0.0, 0.0, alpha))
                .blur_radius(gpui::px(2.0)),
        ]
    }

    /// The user message bubble's plate: Zuse Dark's authored bubble tone,
    /// the shared translucent wash elsewhere.
    pub fn user_bubble_fill(&self) -> Hsla {
        match self.variant_id.as_ref() {
            "zuse-dark" => hsla(0.0, 0.0, 0.135, 1.0),
            _ => user_bubble_bg(),
        }
    }

    /// The viewer's own bubble in an Intern's chat, where teammates and the
    /// Intern speak too: the accent, tinted so every body color still reads.
    pub fn own_bubble_fill(&self) -> Hsla {
        let tint = if self.appearance == Appearance::Dark {
            0.2
        } else {
            0.16
        };
        flatten(self.accent.opacity(tint), self.bg)
    }

    /// A softer body color for long-form conversation text in dark themes.
    pub(crate) fn transcript_text(&self) -> Hsla {
        if self.appearance != Appearance::Dark {
            return self.text;
        }
        let bubble = flatten(self.user_bubble_fill(), self.bg);
        let softened = flatten(self.text.opacity(0.88), self.bg);
        if contrast_ratio(self.text, self.bg) > 10.0 && contrast_ratio(softened, bubble) >= 4.5 {
            softened
        } else {
            self.text
        }
    }

    /// The muted fill (chips, segmented tracks, toolbar washes).
    pub fn muted_fill(&self) -> Hsla {
        match self.variant_id.as_ref() {
            "zuse-dark" => hsla(0.0, 0.0, 0.16, 1.0),
            "zuse-light" => self.bg_selected,
            _ => flatten(self.text.opacity(0.04), self.surface_raised),
        }
    }

    /// The neutral accent fill (active tabs, pressed ghost controls).
    pub fn accent_fill(&self) -> Hsla {
        match self.variant_id.as_ref() {
            "zuse-dark" => hsla(0.0, 0.0, 0.19, 1.0),
            "zuse-light" => self.bg_selected,
            _ => self.element_hover,
        }
    }

    /// Section-card fill (settings cards and similar in-panel cards). The
    /// opaque `surface` tone read as a harsh solid slab floating on the
    /// frosted blur (user report), so glass thins it to a translucent tint;
    /// opaque platforms keep the true card tone.
    pub fn card_glass_bg(&self) -> Hsla {
        if !self.is_frost() {
            return self.surface;
        }
        let window = flatten(self.glass(), self.adverse_backdrop());
        self.surface
            .opacity(self.contrast_checked_tint_alpha(self.surface, 0.40, window))
    }

    /// The standard modal backdrop — see [`scrim`].
    pub fn scrim(&self) -> Hsla {
        scrim_for(self.appearance, SCRIM_ALPHA_DARK)
    }

    /// How the platform should composite the window behind our paint.
    ///
    /// Only dark macOS wants the blurred desktop — light chrome is opaque by
    /// design ([`Self::GLASS_ALPHA_LIGHT`]), so it keeps opaque compositing
    /// (subpixel-friendly, no vibrancy cost for a blur nothing shows). This is
    /// a method rather than a constant because it has to be *re-applied* after
    /// every theme swap: gpui's macOS backend tears the `NSVisualEffectView`
    /// out of the hierarchy whenever the value is anything but `Blurred`, and
    /// the re-apply in `appearance::apply` is what restores vibrancy when the
    /// user switches back to dark. See zed's `crates/zed/src/main.rs`, which
    /// runs the same loop on every settings change.
    ///
    /// Linux composites with alpha instead: the shell draws CSD chrome, and
    /// rounded window corners (when floating) need the corner cutouts to be
    /// genuinely transparent. The frost itself is opaque off macOS
    /// ([`Self::GLASS_ALPHA`]), so nothing else shows through — only the
    /// corners.
    pub fn window_background_appearance(&self) -> gpui::WindowBackgroundAppearance {
        if cfg!(target_os = "linux") {
            gpui::WindowBackgroundAppearance::Transparent
        } else if self.is_glass() {
            gpui::WindowBackgroundAppearance::Blurred
        } else {
            gpui::WindowBackgroundAppearance::Opaque
        }
    }

    /// Build the authored Zuse dark app palette.
    pub fn dark() -> Self {
        Self::dark_with_accent(AccentColor::default())
    }

    pub fn dark_with_accent(accent_color: AccentColor) -> Self {
        let accent = accent_color.tokens(Appearance::Dark);
        Self {
            appearance: Appearance::Dark,
            variant_id: "zuse-dark".into(),
            family_id: "zuse".into(),
            accent_selection: AccentSelection::Preset(accent_color.into()),
            wallpaper_color: None,
            surface_preference: SurfacePreference::ThemeDefault,
            surface_treatment: SurfaceTreatment::Opaque,
            accent_color,
            bg: grey(0x10),      // the conversation panel
            surface: grey(0x16), // the sidebar and window shell, a step lighter
            surface_raised: grey(0x26),
            surface_card: grey(0x1c),
            surface_dialog: grey(0x1f),
            surface_overlay: grey(0x22),
            element_hover: hsla(0.0, 0.0, 0.92, 0.11),
            element_active: hsla(0.0, 0.0, 0.92, 0.16),
            bg_selected: hsla(0.0, 0.0, 0.92, 0.11),
            border: grey(0x28),
            border_strong: grey(0x33),
            text_strong: grey(0xf4),
            text: grey(0xdf),
            text_muted: grey(0xb9),
            text_faint: grey(0x8b),
            text_dim: grey(0x98),
            solid: neutral(0.922), // near-white plate
            on_solid: grey(0x0e),  // near-black label
            accent: accent.primary,
            accent_strong: accent.strong,
            accent_wash: accent.wash,
            on_accent: if accent_color == AccentColor::Zuse {
                hsla(132. / 360., 0.30, 0.07, 1.)
            } else {
                neutral(0.985)
            },
            danger: oklch(0.704, 0.191, 22.216),       // red-400
            danger_muted: oklch(0.808, 0.114, 19.571), // red-300
            warning: oklch(0.828, 0.189, 84.429),      // amber-400
            warning_muted: oklch(0.924, 0.12, 95.746), // amber-200
            success: oklch(0.765, 0.177, 163.223),     // emerald-400
            busy: accent.activity,
            glyph: accent.glyph,
            success_muted: oklch(0.845, 0.143, 164.978), // emerald-300
            surface_raised_hover: grey(0x30),
            band: band_for(Appearance::Dark),
            input_bg: hsla(0.0, 0.0, 1.0, 0.03),
            selection: accent.selection,
            cursor: hsla(0.0, 0.0, 1.0, 0.35),
            caret: accent.caret,
            danger_strong: oklch(0.58, 0.16, 25.0),
            // Inline code stays neutral — the mono face and the faint plate
            // mark it; an accent tint on every span read as noise.
            code_text: grey(0xf4),
            code_wash: accent.code_wash,
            syntax: SyntaxPalette::for_appearance(
                Appearance::Dark,
                neutral(0.922),
                neutral(0.60),
                oklch(0.704, 0.191, 22.216),
            ),
            diff_add: oklch(0.765, 0.177, 163.223), // emerald-400
            diff_del: oklch(0.704, 0.191, 22.216),  // red-400
            diff_hunk_bg: hsla(0.6, 0.35, 0.6, 0.05),
            terminal: TerminalColors::zuse(Appearance::Dark),
            font_sans: crate::typography::UiFontFamily::default()
                .family_name()
                .to_owned()
                .into(),
            font_sans_fixed: "Geist".into(),
            font_mono: "Geist Mono".into(),
            font_terminal: "Geist Mono".into(),
            code_font_size: crate::typography::CODE_FONT_SIZE_DEFAULT,
            terminal_font_size: crate::typography::TERMINAL_FONT_SIZE_DEFAULT,
            font_sans_fallback: system_sans().into(),
            font_mono_fallback: system_mono().into(),
        }
    }

    /// Build the light theme.
    ///
    /// Neutrals are the same oklch scale read from the other end, but the *roles*
    /// are reassigned rather than mirrored (see the module docs): content plane
    /// white, chrome grey, raised surfaces white-plus-shadow. Text tones are
    /// picked to reproduce the dark theme's contrast ratios, and accents drop
    /// from the 400 to the 600 step at identical hue so they clear WCAG AA on
    /// white instead of glowing.
    pub fn light() -> Self {
        Self::light_with_accent(AccentColor::default())
    }

    pub fn light_with_accent(accent_color: AccentColor) -> Self {
        let accent = accent_color.tokens(Appearance::Light);
        Self {
            appearance: Appearance::Light,
            variant_id: "zuse-light".into(),
            family_id: "zuse".into(),
            accent_selection: AccentSelection::Preset(accent_color.into()),
            wallpaper_color: None,
            surface_preference: SurfacePreference::ThemeDefault,
            surface_treatment: SurfaceTreatment::Opaque,
            accent_color,
            // The design system's neutrals on a white canvas.
            bg: grey(0xff),
            surface: grey(0xf9), // the sidebar and window shell, off-white beside the white panel
            surface_raised: grey(0xf3),
            surface_card: grey(0xff),
            surface_dialog: grey(0xff),
            surface_overlay: grey(0xff),
            element_hover: grey(0xf3),
            element_active: grey(0xf5),
            bg_selected: grey(0xf0),
            border: grey(0xeb),
            border_strong: grey(0xdc),
            text_strong: grey(0x0f),
            text: grey(0x1b),
            text_muted: grey(0x60),
            text_faint: grey(0x8e),
            text_dim: grey(0x73),
            solid: neutral(0.205),    // near-black plate, deeper than body text
            on_solid: neutral(0.985), // near-white label
            accent: accent.primary,
            accent_strong: accent.strong,
            accent_wash: accent.wash,
            on_accent: neutral(0.985),
            danger: oklch(0.577, 0.245, 27.325),        // red-600
            danger_muted: oklch(0.505, 0.213, 27.518),  // red-700
            warning: oklch(0.555, 0.163, 48.998),       // amber-700 — carries 12px text
            warning_muted: oklch(0.473, 0.137, 46.201), // amber-800
            success: oklch(0.596, 0.145, 163.225),      // emerald-600
            busy: accent.activity,
            glyph: accent.glyph,
            success_muted: oklch(0.508, 0.118, 165.612), // emerald-700
            // Opaque pills darken on hover here rather than brighten — same
            // "brighten the plate, don't wash it out" rule, read the other way.
            surface_raised_hover: neutral(0.900),
            // A recessed strip on white needs far less ink than on near-black;
            // the dark 16% would read as a bruise.
            band: band_for(Appearance::Light),
            input_bg: grey(0xff),
            selection: accent.selection,
            cursor: hsla(0.0, 0.0, 0.0, 0.55),
            caret: accent.caret,
            danger_strong: oklch(0.51, 0.20, 25.0),
            code_text: grey(0x0f),
            code_wash: accent.code_wash,
            syntax: SyntaxPalette::for_appearance(
                Appearance::Light,
                neutral(0.25),
                neutral(0.48),
                oklch(0.505, 0.213, 27.518),
            ),
            diff_add: oklch(0.596, 0.145, 163.225), // emerald-600
            diff_del: oklch(0.577, 0.245, 27.325),  // red-600
            diff_hunk_bg: hsla(0.6, 0.35, 0.35, 0.07),
            terminal: TerminalColors::zuse(Appearance::Light),
            font_sans: crate::typography::UiFontFamily::default()
                .family_name()
                .to_owned()
                .into(),
            font_sans_fixed: "Geist".into(),
            font_mono: "Geist Mono".into(),
            font_terminal: "Geist Mono".into(),
            code_font_size: crate::typography::CODE_FONT_SIZE_DEFAULT,
            terminal_font_size: crate::typography::TERMINAL_FONT_SIZE_DEFAULT,
            font_sans_fallback: system_sans().into(),
            font_mono_fallback: system_mono().into(),
        }
    }

    /// Build the theme for an appearance.
    pub fn for_appearance(appearance: Appearance) -> Self {
        Self::for_preferences(appearance, AccentColor::default())
    }

    pub fn for_preferences(appearance: Appearance, accent: AccentColor) -> Self {
        match appearance {
            Appearance::Dark => Self::dark_with_accent(accent),
            Appearance::Light => Self::light_with_accent(accent),
        }
    }

    fn with_font_sans(mut self, family: SharedString) -> Self {
        self.font_sans = family;
        self
    }

    fn with_font_mono(mut self, family: SharedString) -> Self {
        self.font_mono = family;
        self
    }

    fn with_font_terminal(mut self, family: SharedString) -> Self {
        self.font_terminal = family;
        self
    }

    fn with_code_font_size(mut self, size: f32) -> Self {
        self.code_font_size = size;
        self
    }

    fn with_terminal_font_size(mut self, size: f32) -> Self {
        self.terminal_font_size = size;
        self
    }

    /// Red/green keeps the theme's own diff colors; Blue/orange swaps in a
    /// pair that stays distinct under red-green color blindness.
    fn with_diff_colors(mut self, preference: crate::settings::DiffColors) -> Self {
        if preference == crate::settings::DiffColors::RedGreen {
            return self;
        }
        let (added, deleted) = match self.appearance {
            Appearance::Light => (0x1557a4, 0xa64b14),
            Appearance::Dark => (0x7fbdff, 0xefa565),
        };
        self.diff_add = gpui::rgb(added).into();
        self.diff_del = gpui::rgb(deleted).into();
        self
    }

    /// Resolve one complete registered variant and then apply the narrowly
    /// scoped accent policy. Components consume only the resulting semantic
    /// tokens; VS Code keys never escape the importer.
    pub fn for_selection(
        appearance: Appearance,
        variant_id: &str,
        accent_selection: AccentSelection,
        surface_preference: SurfacePreference,
    ) -> Self {
        Self::for_selection_with_wallpaper(
            appearance,
            variant_id,
            accent_selection,
            surface_preference,
            None,
        )
    }

    fn for_selection_with_wallpaper(
        appearance: Appearance,
        variant_id: &str,
        accent_selection: AccentSelection,
        surface_preference: SurfacePreference,
        wallpaper_color: Option<zuse_theme::Color>,
    ) -> Self {
        let registry = ThemeRegistry::active();
        let fallback_id = match appearance {
            Appearance::Dark => "zuse-dark",
            Appearance::Light => "zuse-light",
        };
        let scheme = match appearance {
            Appearance::Dark => zuse_theme::Appearance::Dark,
            Appearance::Light => zuse_theme::Appearance::Light,
        };
        let variant = registry
            .variant_for(variant_id, scheme)
            .or_else(|| registry.variant(fallback_id))
            .expect("the built-in registry contains both Zuse appearances");
        if let Some(color) = wallpaper_color {
            let mut variant = variant.clone();
            crate::settings::wallpaper_colors::tint_variant(&mut variant, color);
            let mut theme =
                Self::from_variant(&variant, AccentSelection::ThemeDefault, surface_preference);
            theme.accent_selection = accent_selection;
            theme.wallpaper_color = Some(color);
            if theme.surface_treatment == SurfaceTreatment::Frosted {
                // Glass interactions lift toward white rather than laying a
                // dark wallpaper accent over the translucent surface.
                theme.element_hover = gpui::white().opacity(0.09);
                theme.element_active = gpui::white().opacity(0.15);
                theme.bg_selected = gpui::white().opacity(0.12);
                theme.band = theme.element_hover;
            }
            theme
        } else {
            Self::from_variant(variant, accent_selection, surface_preference)
        }
    }

    pub(crate) fn from_variant(
        variant: &ThemeVariant,
        accent_selection: AccentSelection,
        surface_preference: SurfacePreference,
    ) -> Self {
        let appearance = model_appearance(variant.appearance);
        let accent_color = match accent_selection {
            AccentSelection::ThemeDefault => AccentColor::Zuse,
            AccentSelection::Preset(preset) => preset.into(),
        };
        let mut theme = Self::for_preferences(appearance, accent_color);
        let colors = &variant.colors;
        let accent = variant.accent_for(accent_selection);
        let text_backgrounds = [
            colors.background,
            colors.shell,
            colors.raised,
            colors.card,
            colors.dialog,
            colors.overlay,
            colors.input,
        ];
        let is_curated_builtin = ThemeRegistry::builtin()
            .variant(&variant.id)
            .is_some_and(|builtin| builtin == variant);
        let safe_text = if is_curated_builtin {
            colors.text
        } else {
            harden_model_foreground(colors.text, &text_backgrounds, 4.5, None)
        };
        let safe_text_strong = if is_curated_builtin {
            colors.text_strong
        } else {
            harden_model_foreground(colors.text_strong, &text_backgrounds, 4.5, Some(safe_text))
        };
        let safe_text_muted = if is_curated_builtin {
            colors.text_muted
        } else {
            harden_model_foreground(colors.text_muted, &text_backgrounds, 4.5, Some(safe_text))
        };
        theme.variant_id = variant.id.clone().into();
        theme.family_id = variant.family_id.clone().into();
        theme.accent_selection = accent_selection;
        theme.surface_preference = surface_preference;
        theme.surface_treatment = surface_preference.resolve(variant.recommended_surface_treatment);
        theme.bg = model_color(colors.background);
        theme.surface = model_color(colors.shell);
        theme.surface_raised = model_color(colors.raised);
        theme.surface_card = model_color(colors.card);
        theme.surface_dialog = model_color(colors.dialog);
        theme.surface_overlay = model_color(colors.overlay);
        theme.element_hover = model_color(colors.hover);
        theme.element_active = model_color(colors.active);
        theme.bg_selected = model_color(colors.selected);
        theme.border = model_color(colors.border);
        theme.border_strong = model_color(colors.border_strong);
        theme.text_strong = model_color(safe_text_strong);
        theme.text = model_color(safe_text);
        theme.text_muted = model_color(safe_text_muted);
        theme.text_faint = model_color(colors.text_faint);
        theme.text_dim = model_color(safe_text_muted);
        theme.solid = model_color(colors.solid);
        theme.on_solid = model_color(if is_curated_builtin {
            colors.on_solid
        } else {
            harden_model_foreground(colors.on_solid, &[colors.solid], 4.5, Some(safe_text))
        });
        theme.accent = model_color(accent.primary);
        theme.accent_strong = model_color(accent.strong);
        theme.accent_wash = model_color(accent.wash);
        theme.on_accent = model_color(accent.on);
        theme.danger = model_color(colors.danger);
        theme.danger_muted = model_color(colors.danger_muted);
        theme.warning = model_color(colors.warning);
        theme.warning_muted = model_color(colors.warning_muted);
        theme.success = model_color(colors.success);
        theme.success_muted = model_color(colors.success_muted);
        theme.busy = model_color(accent.activity);
        theme.glyph = GlyphPalette {
            light: model_color(accent.glyph[0]),
            mid: model_color(accent.glyph[1]),
            deep: model_color(accent.glyph[2]),
        };
        theme.surface_raised_hover = model_color(colors.raised);
        theme.band = model_color(colors.hover);
        theme.input_bg = model_color(colors.input);
        theme.selection = model_color(accent.selection);
        theme.cursor = model_color(colors.cursor);
        theme.caret = model_color(accent.caret);
        theme.danger_strong = model_color(colors.danger);
        theme.code_text = theme.text_strong;
        theme.code_wash = theme.wash(0.08);
        theme.syntax = SyntaxPalette::from_variant(variant, theme.syntax);
        theme.diff_add = model_color(colors.diff_add);
        theme.diff_del = model_color(colors.diff_delete);
        theme.diff_hunk_bg = model_color(colors.diff_hunk);
        theme.terminal = TerminalColors::from_variant(variant);
        if !is_curated_builtin {
            theme.terminal.foreground = model_color(harden_model_foreground(
                variant.terminal.foreground,
                &[variant.terminal.background],
                4.5,
                Some(safe_text),
            ));
        }
        theme
    }

    /// Install the theme for `appearance` as the gpui global and point the
    /// context-free paint helpers at it. The **only** way the appearance should
    /// change — setting the global directly leaves [`current_appearance`] stale.
    pub fn install(appearance: Appearance, cx: &mut App) {
        Self::install_preferences(appearance, AccentColor::default(), cx);
    }

    pub fn install_preferences(appearance: Appearance, accent: AccentColor, cx: &mut App) {
        let accent_changed = cx
            .try_global::<Theme>()
            .is_some_and(|theme| theme.accent_color != accent);
        set_current_appearance(appearance);
        let next = Self::for_preferences(appearance, accent)
            .with_font_sans(crate::typography::effective_family_name(cx))
            .with_font_mono(crate::typography::code_effective_family_name(cx))
            .with_font_terminal(crate::typography::terminal_effective_family_name(cx))
            .with_code_font_size(crate::typography::code_font_size(cx))
            .with_terminal_font_size(crate::typography::terminal_font_size(cx));
        sync_gpui_base_scrollbar(&next, cx);
        crate::tooltip::install(cx);
        cx.set_global(next);
        // An accent-only swap leaves CURRENT_APPEARANCE unchanged, but cached
        // resolved colors still need to be discarded for the next frame.
        if accent_changed {
            bump_style_generation();
        }
    }

    pub fn install_selection(
        appearance: Appearance,
        variant_id: &str,
        accent_selection: AccentSelection,
        surface_preference: SurfacePreference,
        cx: &mut App,
    ) {
        Self::install_selection_inner(
            appearance,
            variant_id,
            accent_selection,
            surface_preference,
            false,
            cx,
        );
    }

    /// Re-resolve a selection after its registry entry changed in place.
    /// Linked themes keep stable ids across reloads, so identity comparisons
    /// cannot detect that their resolved colors moved. Forcing the generation
    /// invalidates paint caches that contain already-resolved colors.
    pub fn reinstall_selection(
        appearance: Appearance,
        variant_id: &str,
        accent_selection: AccentSelection,
        surface_preference: SurfacePreference,
        cx: &mut App,
    ) {
        Self::install_selection_inner(
            appearance,
            variant_id,
            accent_selection,
            surface_preference,
            true,
            cx,
        );
    }

    fn install_selection_inner(
        appearance: Appearance,
        variant_id: &str,
        accent_selection: AccentSelection,
        surface_preference: SurfacePreference,
        force_generation: bool,
        cx: &mut App,
    ) {
        let next = Self::for_selection_with_wallpaper(
            appearance,
            variant_id,
            accent_selection,
            surface_preference,
            crate::settings::wallpaper_colors::active(cx),
        )
        .with_diff_colors(crate::settings::diff_colors(cx))
        .with_font_sans(crate::typography::effective_family_name(cx))
        .with_font_mono(crate::typography::code_effective_family_name(cx))
        .with_font_terminal(crate::typography::terminal_effective_family_name(cx))
        .with_code_font_size(crate::typography::code_font_size(cx))
        .with_terminal_font_size(crate::typography::terminal_font_size(cx));
        let changed = cx.try_global::<Theme>().is_some_and(|theme| {
            theme.variant_id != next.variant_id
                || theme.accent_selection != next.accent_selection
                || theme.surface_preference != next.surface_preference
                || theme.appearance != next.appearance
                || theme.wallpaper_color != next.wallpaper_color
        });
        set_current_appearance(appearance);
        sync_gpui_base_scrollbar(&next, cx);
        crate::tooltip::install(cx);
        cx.set_global(next);
        if changed || force_generation {
            bump_style_generation();
        }
    }

    /// Read the theme global.
    pub fn of(cx: &App) -> &Theme {
        cx.global::<Theme>()
    }

    /// Overlay ink at `alpha` — see [`ink`].
    pub fn ink(&self, alpha: f32) -> Hsla {
        ink_for(self.appearance, alpha)
    }

    // Component colors. Every card, pill and badge reads these (through
    // `crate::card`), so a theme switch, or one edit here, restyles them all.
    // Opaque themes use their own surface ladder; glass themes a faint ink
    // lift so the frost still reads through.

    /// A card's fill.
    pub fn card_bg(&self) -> Hsla {
        if self.is_glass() {
            self.ink(0.035)
        } else {
            self.surface_card
        }
    }

    /// A card's hairline edge.
    pub fn card_border(&self) -> Hsla {
        if self.is_glass() {
            self.hairline(0.08)
        } else {
            self.border
        }
    }

    /// The rule between a card's rows.
    pub fn card_divider(&self) -> Hsla {
        self.ink(0.04)
    }

    /// A row's hover wash inside a card.
    pub fn card_row_hover(&self) -> Hsla {
        self.ink(0.02)
    }

    /// A pill's fill: toolbar groups, small buttons, a segmented track.
    pub fn pill_bg(&self) -> Hsla {
        if self.is_glass() {
            self.ink(0.09)
        } else {
            self.surface_raised
        }
    }

    /// A pill under the pointer: the pill fill lifted a step, so it changes
    /// even in themes whose raised and raised-hover tones coincide.
    pub fn pill_hover(&self) -> Hsla {
        if self.is_glass() {
            self.ink(0.13)
        } else {
            self.surface_raised.blend(self.ink(0.06))
        }
    }

    /// The selected segment raised on a pill track: clearly lighter than
    /// the track in dark appearances, a white plate in light ones.
    pub fn pill_selected(&self) -> Hsla {
        match self.appearance {
            Appearance::Light => self.surface_card,
            Appearance::Dark if self.is_glass() => self.ink(0.12),
            Appearance::Dark => self.text.opacity(0.14),
        }
    }

    /// The hairline between a pane's header and the content below it.
    pub fn separator(&self) -> Hsla {
        self.ink(0.07)
    }

    /// The conventional merged-pull-request purple, deepened on light
    /// surfaces. Fixed rather than taken from the accent, so a merge reads
    /// as one in every theme.
    pub fn merged(&self) -> Hsla {
        gpui::rgb(if self.appearance.is_dark() {
            0xc084fc
        } else {
            0x9333ea
        })
        .into()
    }

    /// A soft wash of a status color, for badges and chips; never an outline.
    pub fn tint(&self, color: Hsla) -> Hsla {
        color.opacity(0.14)
    }

    /// [`Self::tint`] under the pointer.
    pub fn tint_hover(&self, color: Hsla) -> Hsla {
        color.opacity(0.2)
    }

    /// Hairline ink at `alpha` — see [`hairline`].
    pub fn hairline(&self, alpha: f32) -> Hsla {
        hairline_for(self.appearance, alpha)
    }

    /// State wash at `alpha` — see [`wash`].
    pub fn wash(&self, alpha: f32) -> Hsla {
        wash_for(self.appearance, alpha)
    }
}

fn scrollbar_thumb_colors(theme: &Theme) -> (Hsla, Hsla, Hsla) {
    (
        theme.text.opacity(0.30),
        theme.text.opacity(0.42),
        theme.text.opacity(0.55),
    )
}

fn sync_gpui_base_scrollbar(theme: &Theme, cx: &mut App) {
    zuse_viewport::palette::set_accent(crate::popover::themed_accent(theme));
    zuse_viewport::palette::set_settings(
        (!matches!(theme.variant_id.as_ref(), "zuse-dark" | "zuse-light")
            || theme.wallpaper_color.is_some())
        .then_some(zuse_viewport::palette::SettingsColors {
            frame: theme.settings_frame_bg(),
            card: theme.surface_card,
            border: theme.border,
            text: theme.text_strong,
            muted: theme.text_muted,
            faint: theme.text_faint,
        }),
    );
    zuse_viewport::palette::set_usage_menu(
        (theme.family_id.as_ref() != "zuse" || theme.wallpaper_color.is_some()).then_some(
            zuse_viewport::palette::UsageMenuColors {
                surface: theme.surface_overlay,
                border: theme.border_strong,
                text: theme.text_strong,
                muted: theme.text_muted,
                hover: theme.element_hover,
                active: theme.element_active,
            },
        ),
    );
    let (normal, hover, active) = scrollbar_thumb_colors(theme);
    gpui_base::Theme::global_mut(cx).scrollbar.styles = gpui_base::ScrollbarStyles::default()
        .thumb(|style| style.bg(normal))
        .thumb_hover(|style| style.bg(hover))
        .thumb_active(|style| style.bg(active));
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Global for Theme {}

fn system_sans() -> &'static str {
    if cfg!(target_os = "macos") {
        "Helvetica"
    } else if cfg!(target_os = "windows") {
        "Segoe UI"
    } else {
        "DejaVu Sans"
    }
}

fn system_mono() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}

/// A neutral (chroma 0) oklch tone as Hsla. Chroma 0 means r == g == b exactly,
/// so this goes straight to an achromatic Hsla (skipping the hue math avoids
/// float-noise saturation).
pub fn neutral(lightness: f32) -> Hsla {
    let [v, _, _] = oklch_to_srgb(lightness, 0.0, 0.0);
    hsla(0.0, 0.0, v, 1.0)
}

/// Translucent **fill** ink for interactive states and chip plates: soft-white on
/// dark, soft-black on light at [`INK_FILL_SCALE`] of the alpha.
///
/// Alphas are quoted in *dark-mode terms* at every call site — the dark theme is
/// the tuned one — and the light value is derived. Callers keep one number and
/// both appearances stay in the relationship the dark tuning established.
///
/// Fills must never rest on transparent BLACK in dark mode: fully opaque washes
/// killed the glass and flashed dark mid-fade (user reports), so hover fades rest
/// on `ink(0.0)`, which stays tonally correct at zero alpha.
pub fn ink(alpha: f32) -> Hsla {
    ink_for(current_appearance(), alpha)
}

fn ink_for(appearance: Appearance, alpha: f32) -> Hsla {
    match appearance {
        // Soft-white, not pure white: alphas are high enough to stay visible at
        // the brightest backdrop the 0.90 glass scrim can produce.
        Appearance::Dark => hsla(0.0, 0.0, 1.0, alpha),
        Appearance::Light => hsla(0.0, 0.0, 0.0, alpha * INK_FILL_SCALE),
    }
}

/// Translucent **hairline** ink for borders, dividers and rings: white on dark,
/// black on light at [`INK_HAIRLINE_SCALE`] of the alpha.
///
/// Separate from [`ink`] because edges and fills scale in opposite directions
/// when the field brightens — a 1px line needs *more* ink on white, a plate needs
/// less.
pub fn hairline(alpha: f32) -> Hsla {
    hairline_for(current_appearance(), alpha)
}

fn hairline_for(appearance: Appearance, alpha: f32) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 1.0, alpha),
        Appearance::Light => hsla(0.0, 0.0, 0.0, (alpha * INK_HAIRLINE_SCALE).min(0.5)),
    }
}

/// Interactive-state wash: a softened [`ink`] that stops short of pure black or
/// white so hover plates read as tinted glass rather than paint.
pub fn wash(alpha: f32) -> Hsla {
    wash_for(current_appearance(), alpha)
}

fn wash_for(appearance: Appearance, alpha: f32) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 0.92, alpha),
        Appearance::Light => hsla(0.0, 0.0, 0.10, alpha * INK_FILL_SCALE),
    }
}

/// Alpha of the standard modal backdrop in dark mode. Call sites that need a
/// heavier or lighter scrim pass their own dark-mode alpha to [`scrim`].
pub const SCRIM_ALPHA_DARK: f32 = 0.60;

/// Modal backdrop at `alpha_dark` (quoted, as everywhere, in dark-mode terms).
///
/// Black in both appearances — a scrim's job is to darken what is behind it, and
/// a "light scrim" of white would wash the modal out rather than seat it. What
/// changes is strength: on a bright field a dark-mode-weight scrim reads as a
/// blackout, so light mode scales to roughly half.
pub fn scrim(alpha_dark: f32) -> Hsla {
    scrim_for(current_appearance(), alpha_dark)
}

fn scrim_for(appearance: Appearance, alpha_dark: f32) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 0.0, alpha_dark),
        Appearance::Light => hsla(0.0, 0.0, 0.0, 0.32 * (alpha_dark / SCRIM_ALPHA_DARK)),
    }
}

/// Recessed band behind a palette/picker header or footer strip.
///
/// A free function as well as a [`Theme`] field because the picker chrome that
/// paints it is built from context-free helpers; both resolve to the same value.
pub fn band() -> Hsla {
    band_for(current_appearance())
}

fn band_for(appearance: Appearance) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 0.0, 0.16),
        // A recessed strip on white needs far less ink than on near-black; the
        // dark 16% would read as a bruise.
        Appearance::Light => hsla(0.0, 0.0, 0.0, 0.045),
    }
}

/// Selected-state glass treatment (tabs, session rows, space rows): a
/// translucent wash that lets the vibrancy show through. Dark uses the 11%
/// [`wash`]; light uses a 4% black wash to stay subtle over bright surfaces.
/// Selection *inside floating cards* is different — see [`card_selected_bg`].
pub fn glass_selected_bg() -> Hsla {
    selected_wash()
}

/// The translucent selected wash used by workspace rows and chips inside
/// floating cards.
fn selected_wash() -> Hsla {
    match current_appearance() {
        Appearance::Dark => wash(0.11),
        Appearance::Light => hsla(0.0, 0.0, 0.0, 0.04),
    }
}

/// The user message bubble's plate: the same translucent wash family as
/// [`glass_selected_bg`], one step softer — at the selection weight the
/// bubble read too strong for settled content (user report), and an opaque
/// plate before that read as a solid slab over glass.
pub fn user_bubble_bg() -> Hsla {
    match current_appearance() {
        Appearance::Dark => wash(0.08),
        Appearance::Light => wash(0.04),
    }
}

/// Selected/keyboard-active treatment for rows and chips INSIDE a floating
/// card (menu rows, the picker rail, segmented chips). The card is already the
/// bright plane in light mode, so a white lift can't read there — selection is
/// the light `bg-selected` wash (dark's 11% read too dark on the bright plane,
/// user report).
pub fn card_selected_bg() -> Hsla {
    selected_wash()
}

/// The selected chip's bright outline, as an INSET shadow: gpui paints inset
/// shadows ON TOP of the background, edges only — a border with zero layout
/// cost. Drop shadows are filled rects painted BEHIND the element, and behind
/// a 5% fill they showed straight through as an opaque dark plate with a
/// greyed ring (user report) — nothing may paint behind a glass chip.
///
/// Light pins the ring at a flat 7% black rather than the scaled hairline:
/// heavier rings (the [`INK_HAIRLINE_SCALE`]d value, then 12%) outlined every
/// selected chip in a dark box (user reports) — the ring should define the
/// chip the way dark's 9% white ring does, not frame it.
///
/// There is deliberately NO drop-shadow seat under the light chip. Three
/// recipes were tried (a tight 10% layer, a 6% contact + 5% ambient pair, a
/// lone 4% whisper) and every one failed on sight: layers sum into a grey rim
/// exactly where the chip meets the frost, gpui's small-radius blur reads
/// coarse on a bright field, and the tab strip is a scroll container that
/// clips its children vertically — any shadow escaping the chip gets cut off
/// mid-fade. The selection fill plus ring carry selection without a drop-shadow
/// seat.
pub fn glass_selected_shadows() -> Vec<gpui::BoxShadow> {
    card_selected_shadows()
}

/// Selection outline for rows and chips INSIDE a floating card (menu rows,
/// the picker rail, segmented chips): the inset ring alone, in both
/// appearances. Card rows fill with a translucent wash
/// ([`card_selected_bg`]); the card already carries the elevation shadow, so
/// selection inside it only needs the edge.
pub fn card_selected_shadows() -> Vec<gpui::BoxShadow> {
    let color = match current_appearance() {
        Appearance::Dark => hairline(0.09),
        Appearance::Light => hsla(0.0, 0.0, 0.0, 0.07),
    };
    vec![gpui::BoxShadow {
        color,
        offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
        blur_radius: gpui::px(0.0),
        spread_radius: gpui::px(1.0),
        inset: true,
    }]
}

/// An exact achromatic tone from an 8-bit channel value (`grey(13)` ≡ `#0d0d0d`)
/// — for surfaces matched against reference-screenshot samples.
pub fn grey(value: u8) -> Hsla {
    hsla(0.0, 0.0, value as f32 / 255.0, 1.0)
}

/// Convert an oklch color (CSS notation: L 0..1, C, H in degrees) to gpui Hsla.
pub fn oklch(l: f32, c: f32, h_deg: f32) -> Hsla {
    let [r, g, b] = oklch_to_srgb(l, c, h_deg);
    let (h, s, l) = rgb_to_hsl(r, g, b);
    hsla(h, s, l, 1.0)
}

/// oklch → sRGB (each 0..1, clamped/gamut-clipped per channel).
/// Reference: Björn Ottosson's OKLab definition (the same matrices CSS Color 4 uses).
pub(crate) fn oklch_to_srgb(l: f32, c: f32, h_deg: f32) -> [f32; 3] {
    let h = h_deg.to_radians();
    let a = c * h.cos();
    let b = c * h.sin();

    // OKLab → LMS (cube roots undone)
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);

    // LMS → linear sRGB
    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
    let b = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;

    [gamma_encode(r), gamma_encode(g), gamma_encode(b)]
}

fn gamma_encode(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB (0..1 components) → HSL, all components 0..1 (gpui's Hsla convention).
pub(crate) fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let delta = max - min;
    if delta < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        delta / (2.0 - max - min)
    } else {
        delta / (max + min)
    };
    let h = if (max - r).abs() < f32::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < f32::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    } / 6.0;
    (h, s, l)
}

/// HSL (gpui convention, all 0..1) → sRGB components 0..1.
pub(crate) fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= f32::EPSILON {
        return [l, l, l];
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue = |mut t: f32| {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0)]
}

/// WCAG 2.1 relative luminance of an opaque color.
pub fn relative_luminance(color: Hsla) -> f32 {
    let lin = |c: f32| {
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let [r, g, b] = hsl_to_rgb(color.h, color.s, color.l);
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// WCAG 2.1 contrast ratio between two opaque colors (1.0 … 21.0).
///
/// Used by the palette tests to prove each light token reproduces the contrast
/// its dark counterpart had, rather than merely looking plausible.
pub fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn painted_contrast(foreground: Hsla, background: Hsla) -> f32 {
    contrast_ratio(flatten(foreground, background), background)
}

/// Composite `fg` (which may be translucent) over an opaque `bg`, returning the
/// opaque result — the color the eye actually receives.
pub fn flatten(fg: Hsla, bg: Hsla) -> Hsla {
    let a = fg.a.clamp(0.0, 1.0);
    let [fr, fg_, fb] = hsl_to_rgb(fg.h, fg.s, fg.l);
    let [br, bg_, bb] = hsl_to_rgb(bg.h, bg.s, bg.l);
    let (h, s, l) = rgb_to_hsl(
        fr * a + br * (1.0 - a),
        fg_ * a + bg_ * (1.0 - a),
        fb * a + bb * (1.0 - a),
    );
    hsla(h, s, l, 1.0)
}

/// Shared silver/slate edge for the composer and its companion surfaces.
pub fn composer_surface_border(theme: &Theme) -> Hsla {
    if theme.is_frost() {
        match theme.appearance {
            Appearance::Dark => hsla(210.0 / 360.0, 0.18, 0.78, 0.09),
            Appearance::Light => hsla(210.0 / 360.0, 0.18, 0.32, 0.10),
        }
    } else {
        theme.border
    }
}

/// Linear per-component mix of two colors (paint helper for the gradient spinner).
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    // Mix through hue naively — both spinner endpoints sit close enough on the
    // wheel that shortest-arc handling isn't needed for our palette.
    hsla(
        lerp(a.h, b.h),
        lerp(a.s, b.s),
        lerp(a.l, b.l),
        lerp(a.a, b.a),
    )
}
