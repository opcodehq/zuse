//! The model menu: a provider rail, a searchable list (favorites first, then
//! one group per provider) and a detail card for the hovered model.
use super::*;
use crate::tooltip::TooltipExt as _;
use std::{cell::RefCell, sync::Arc};
use zuse_viewport::model_picker_style as ui;

/// The rule between provider groups.
const HAIRLINE: f32 = 0.45;

/// The list card's width (rail included) and tallest height.
pub(super) const MENU_WIDTH: f32 = 376.;
const LIST_INSET: f32 = 5.;
/// Tall enough for the search field, one heading and nine rows.
pub(super) const MENU_HEIGHT: f32 = 50. + HEADER_HEIGHT + 9. * (ROW_HEIGHT + popover::MENU_GAP);
const DETAIL_GAP: f32 = 8.;
/// Rows and group headings sit tighter than the other compact pickers: the
/// model list is long, and the detail card carries the extra information.
const ROW_HEIGHT: f32 = 28.;
const HEADER_HEIGHT: f32 = 26.;
/// The rail's tab height, and the inset its glyphs keep from the rail's edge
/// when expanded (so "All", every provider and the toggle share one column).
const RAIL_TAB: f32 = 32.;
const RAIL_GLYPH_INSET: f32 = 9.;

/// The engine appends the local login to the searchable label. Show it
/// separately from the model name, without rewriting third-party labels.
pub(super) fn display_label(model: &Model) -> (&str, Option<&str>) {
    if let Some((login, _)) = model
        .id
        .strip_prefix("local/")
        .and_then(|id| id.split_once('/'))
        && let Some((name, suffix)) = model.label.rsplit_once(" · ")
        && suffix.strip_suffix(" (local)") == Some(login)
    {
        return (name, Some(suffix));
    }
    (&model.label, None)
}

fn split_address(message: &str) -> Option<(&str, &str, &str)> {
    let start = message[..message.find("://")?].rfind(' ')? + 1;
    let end = message[start..]
        .find(' ')
        .map_or(message.len(), |end| start + end);
    let address = message[start..end].trim_end_matches('.');
    let after = message[start + address.len()..]
        .trim_start_matches('.')
        .trim();
    Some((message[..start].trim_end(), address, after))
}

fn picker_brand(harness: HarnessId, fallback: gpui::Hsla) -> (&'static str, gpui::Hsla) {
    let (path, tint) = harness_brand_icon(harness);
    (path, tint.unwrap_or(fallback))
}

#[derive(PartialEq)]
enum Item {
    /// The starred models' section label.
    Favorites(usize),
    /// A provider's group heading. `first` drops the separator above it.
    Header {
        count: usize,
        /// Whose mark the heading wears (a maker, or the agent itself).
        group: super::ModelGroup,
        /// The provider whose ways (accounts or CLIProxyAPI) the heading names.
        provider: HarnessId,
        name: SharedString,
        first: bool,
    },
    Row(usize),
}
// Share the exact row snapshot used by navigation. Headers only affect
// list offsets, never the row index used by keyboard and pointer actions.
struct Cache {
    rows: Arc<Vec<ModelRowData>>,
    items: Vec<Item>,
    offsets: Vec<usize>,
}

struct MakerIndex {
    cloud: bool,
    revision: u64,
    ordered: Vec<(ModelMaker, usize)>,
    tabs: Vec<ModelMaker>,
}
pub(super) struct MenuState {
    rail_expanded: bool,
    list: gpui::ListState,
    cache: RefCell<Option<Arc<Cache>>>,
    makers: RefCell<Option<Arc<MakerIndex>>>,
    /// Pointer intent from a row toward the detail card: moving diagonally
    /// across other rows on the way into the card keeps the card's model.
    pub(super) hover: popover::HoverIntent<usize>,
    pub(super) card_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    pub(super) card_left: bool,
    /// The detail card's expanded option select, keyed by the list row it
    /// was opened on (Fusion's lead/sidekick pickers): hovering to another
    /// model's card closes it.
    pub(super) open_option: Option<(String, String)>,
    /// Whether `card_left` has been decided for this opening of the menu.
    /// The side is chosen once, from the menu's measured frame, so the card
    /// never jumps sides while the pointer moves between rows.
    pub(super) card_side_decided: bool,
    /// The agent whose models came first when "Pay with" changed the chat's
    /// agent. They stay first until the menu opens again, so the switched
    /// row keeps its place.
    pub(super) listed_first: Option<HarnessId>,
    frame_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    #[cfg(test)]
    rows_built: usize,
}

/// The gutter the detail card keeps from the window's edge, both when
/// choosing its side and when the card is laid out.
const CARD_WINDOW_GUTTER: f32 = 4.;

/// Account badge colors, in the order a provider's accounts are listed.
const WAY_TINTS: [u32; 5] = [0xe9a86b, 0x7aa7ff, 0x8fcf7a, 0xc79bf2, 0xef8a8a];

fn way_tint(index: usize) -> gpui::Hsla {
    gpui::rgb(WAY_TINTS[index % WAY_TINTS.len()]).into()
}

/// Each way's badge letters: its label's first letter, or its first two
/// where that letter alone would match another way's.
fn way_initials(ways: &[accounts::WayChoice]) -> Vec<SharedString> {
    let first = |label: &str| {
        label
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default()
    };
    let firsts: Vec<String> = ways.iter().map(|w| first(&w.label)).collect();
    ways.iter()
        .zip(&firsts)
        .map(|(w, letter)| {
            if firsts.iter().filter(|f| *f == letter).count() < 2 {
                return letter.clone().into();
            }
            let mut chars = w.label.chars().filter(|c| c.is_alphanumeric());
            let one = chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>())
                .unwrap_or_default();
            let two = chars
                .next()
                .map(|c| c.to_lowercase().collect::<String>())
                .unwrap_or_default();
            format!("{one}{two}").into()
        })
        .collect()
}

/// A provider's mark with an account's initial on a small colored badge at
/// its corner, ringed in the rail's color so it reads as its own shape.
fn way_mark(
    mark: impl IntoElement,
    initial: SharedString,
    color: gpui::Hsla,
    theme: &Theme,
) -> AnyElement {
    div()
        .relative()
        .size(px(16.))
        .child(mark)
        .child(
            div()
                .absolute()
                .right(px(-6.))
                .bottom(px(-5.))
                .h(px(12.))
                .min_w(px(12.))
                .px(px(2.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme.surface)
                .bg(color)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(8.))
                .line_height(px(10.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(gpui::rgb(0x141414))
                .child(initial),
        )
        .into_any_element()
}

/// Whether the detail card must open on the left of a menu whose right edge
/// sits at `menu_right` in a window `window_width` wide (both logical px, in
/// window coordinates). The card prefers the right and opens there whenever
/// it fits, with its gap and gutter, inside the window.
pub(super) fn card_opens_left(menu_right: f32, window_width: f32) -> bool {
    let needed = popover::NESTED_MENU_GAP + super::model_detail::CARD_WIDTH + CARD_WINDOW_GUTTER;
    window_width - menu_right < needed
}

impl MenuState {
    /// A fresh opening of the menu measures its frame, picks the card's side
    /// again and puts the chat's agent first.
    pub(super) fn reset_card_side(&mut self) {
        self.card_left = false;
        self.card_side_decided = false;
        self.frame_bounds = None;
        self.open_option = None;
        self.listed_first = None;
    }
}
impl Default for MenuState {
    fn default() -> Self {
        Self {
            rail_expanded: false,
            list: gpui::ListState::new(0, gpui::ListAlignment::Top, px(256.)),
            cache: RefCell::new(None),
            makers: RefCell::new(None),
            hover: popover::HoverIntent::default(),
            card_bounds: None,
            card_left: false,
            card_side_decided: false,
            listed_first: None,
            open_option: None,
            frame_bounds: None,
            #[cfg(test)]
            rows_built: 0,
        }
    }
}

impl Pickers {
    pub(super) fn settings_menu_height(&self, _cx: &App) -> f32 {
        MENU_HEIGHT
    }

    /// A provider's discovery failure belongs to that provider's tab. The
    /// All view keeps listing every healthy provider instead of leading with
    /// one agent's raw error (e.g. an agent that was never signed in).
    fn scoped_model_refresh_error(&self, cx: &App) -> Option<String> {
        let scope = self.model_scope?;
        self.rail_descriptors(cx)
            .iter()
            .any(|p| p.id == scope)
            .then(|| self.model_refresh_errors.get(&scope))
            .flatten()
            .map(|error| super::model_catalog_notice(error))
    }

    pub(super) fn proxy_down_note(
        &self,
        in_view: Option<HarnessId>,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if in_view != Some(HarnessId::ClaudeProxy) || self.cloud_models_active(cx) {
            return None;
        }
        let message = self.model_refresh_errors.get(&HarnessId::ClaudeProxy)?;
        let lines: Vec<AnyElement> = match split_address(message) {
            Some((before, address, after)) => {
                let selector = format!("model-menu-proxy-address {address}");
                vec![
                    div().child(before.to_owned()).into_any_element(),
                    div()
                        .id("model-menu-proxy-address")
                        .debug_selector(move || selector)
                        .truncate()
                        .tip(address.to_owned())
                        .child(SensitiveText::new(address.to_owned()))
                        .into_any_element(),
                    div().child(after.to_owned()).into_any_element(),
                ]
            }
            None => vec![
                div()
                    .child(SensitiveText::new(message.clone()))
                    .into_any_element(),
            ],
        };
        let device = self.proxy_device(cx);
        Some(
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .p(px(Theme::SPACE_SM))
                .text_size(crate::typography::text_xs())
                .text_color(theme.danger)
                .child(div().flex_1().min_w_0().flex().flex_col().children(lines))
                .child(
                    self.notice_control(
                        "model-menu-proxy-settings",
                        &self.proxy_settings_focus,
                        theme,
                        window,
                    )
                    .on_key_down(cx.listener({
                        let device = device.clone();
                        move |this, event: &KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                cx.stop_propagation();
                                this.open_proxy_settings_from_note(device.clone(), window, cx);
                            }
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_proxy_settings_from_note(device.clone(), window, cx)
                    }))
                    .child("Settings"),
                )
                .into_any_element(),
        )
    }

    fn open_proxy_settings_from_note(
        &mut self,
        device: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close(cx);
        if let Some(device) = device {
            window.dispatch_action(Box::new(crate::shell::OpenProxySettings(device)), cx);
        }
    }

    /// The menu's rows in display order: starred models first, then every
    /// other model grouped by provider (the current provider's group first
    /// while browsing). A provider picked on the rail narrows the list to it;
    /// search matches names and ids within the current view.
    pub(super) fn reference_model_rows(&self, cx: &App) -> Vec<ModelRowData> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let current = self.selection(cx).harness;
        let first = self.model_menu.listed_first.or(current);
        let mut providers = self.rail_descriptors(cx);
        if self.model_scope.is_none() && query.is_empty() {
            providers.sort_by_key(|p| Some(p.id) != first);
        }
        let matches = |id: &str, label: &str| {
            query.is_empty()
                || id.to_lowercase().contains(&query)
                || label.to_lowercase().contains(&query)
        };
        let mut favorites = vec![];
        let mut rows = vec![];
        let shared_claude = self.claude_tab_is_shared(&providers, cx);
        for provider in providers {
            // The Claude tab also lists the Zuse agent's Claude models.
            let shared = shared_claude
                && provider.id == HarnessId::Zuse
                && self.model_scope == Some(HarnessId::ClaudeCode);
            if !shared
                && self
                    .model_scope
                    .is_some_and(|scope| scope != accounts::family(provider.id))
            {
                continue;
            }
            let maker_filter = if shared {
                Some(ModelMaker::Claude)
            } else {
                self.model_maker
            };
            let Some(models) = self
                .catalog(cx)
                .models
                .get(&provider.id)
                .and_then(Loadable::ready)
            else {
                continue;
            };
            let mut push = |row: ModelRowData| {
                if self.is_starred(&row) {
                    favorites.push(row);
                } else {
                    rows.push(row);
                }
            };
            let mut add = |model: &Model| {
                if matches(&model.id, &model.label) {
                    push(ModelRowData {
                        account_id: None,
                        harness: provider.id,
                        harness_name: provider.name.clone().into(),
                        model: model.clone(),
                        selected_only: false,
                        ambiguous: false,
                    });
                }
            };
            if provider.id == HarnessId::Zuse {
                for &(maker, index) in &self.zuse_makers(cx).ordered {
                    if maker_filter.is_none_or(|filter| filter == maker) {
                        add(&models[index]);
                    }
                }
            } else {
                models.iter().for_each(add);
            }
            if Some(provider.id) == current
                && let Some(id) = self
                    .selection(cx)
                    .model_id
                    .filter(|id| !models.iter().any(|m| m.id == *id))
            {
                let label = self.selection(cx).label().unwrap_or_else(|| id.into());
                if matches(id, &label)
                    && maker_filter.is_none_or(|maker| {
                        provider.id != HarnessId::Zuse || ModelMaker::of(id, &label) == maker
                    })
                {
                    push(ModelRowData {
                        account_id: None,
                        harness: provider.id,
                        harness_name: provider.name.clone().into(),
                        model: Model {
                            id: id.into(),
                            label,
                            description: None,
                            reasoning_levels: vec![],
                            options: vec![],
                            unlimited: false,
                        },
                        selected_only: true,
                        ambiguous: false,
                    });
                }
            }
        }
        let mut favorites = self.list_once(favorites, cx);
        favorites.append(&mut self.list_once(rows, cx));
        let mut rows = favorites;
        // Catalogs can contain repeated entries for the same model ID. Keep
        // separate IDs, but make same-named choices distinguishable below.
        let mut seen = std::collections::HashSet::new();
        rows.retain(|row| seen.insert((row.harness, row.model.id.clone())));
        mark_ambiguous(&mut rows);
        rows
    }

    /// The list's group headings and where each stands.
    #[cfg(test)]
    pub(super) fn headings(&self, cx: &App) -> Vec<(usize, SharedString)> {
        let cache = self.reference_items(cx);
        let headings = cache.items.iter().enumerate();
        headings
            .filter_map(|(index, item)| match item {
                Item::Header { name, .. } => Some((index, name.clone())),
                _ => None,
            })
            .collect()
    }

    fn reference_items(&self, cx: &App) -> Arc<Cache> {
        let rows = self.model_rows(cx);
        if let Some(cache) = self
            .model_menu
            .cache
            .borrow()
            .as_ref()
            .filter(|c| Arc::ptr_eq(&c.rows, &rows))
        {
            return cache.clone();
        }
        let starred = rows.iter().take_while(|row| self.is_starred(row)).count();
        let mut items = Vec::with_capacity(rows.len() + 8);
        let mut offsets = Vec::with_capacity(rows.len());
        let mut previous = None;
        if starred > 0 {
            items.push(Item::Favorites(starred));
        }
        let mut heading = 0;
        // A model running on credits stays under its account's heading.
        let copies: Vec<_> = rows.iter().map(|row| self.own_copy(row, cx)).collect();
        let placed: Vec<&ModelRowData> = rows
            .iter()
            .zip(&copies)
            .map(|(row, copy)| match copy {
                Some(own_copy::OwnCopy::Here(own)) => own,
                _ => row,
            })
            .collect();
        let only_credits: Vec<bool> = rows
            .iter()
            .zip(&copies)
            .map(|(row, copy)| copy.is_none() && own_copy::spends_credits(&row.model))
            .collect();
        for (index, &row) in placed.iter().enumerate() {
            let group = super::ModelGroup::of(row.harness, &row.model);
            let credits = only_credits[index];
            if index >= starred
                && (index == starred
                    // The Zuse agent lists what credits pay beside a plan's.
                    || (row.harness != HarnessId::Zuse
                        && placed[index - 1].account_id != row.account_id)
                    || placed[index - 1].harness != row.harness
                    || only_credits[index - 1] != credits
                    || previous != Some(group))
            {
                let family = accounts::family(self.row_agent(row, cx));
                let provider = if family != row.harness && !self.ways(family, cx).is_empty() {
                    family
                } else {
                    row.harness
                };
                heading = items.len();
                items.push(Item::Header {
                    count: 0,
                    group,
                    provider,
                    // Claude Code and the Zuse agent both list Claude models.
                    name: if credits
                        && placed.iter().zip(&only_credits).any(|(r, credits)| {
                            !credits && super::ModelGroup::of(r.harness, &r.model) == group
                        }) {
                        format!("{} · Credits", group.name(&row.harness_name)).into()
                    } else if row.harness == HarnessId::Zuse
                        && group == super::ModelGroup::Maker(ModelMaker::Claude)
                        && placed.iter().any(|r| r.harness == HarnessId::ClaudeCode)
                    {
                        "Claude · Zuse agent".into()
                    } else {
                        group.name(&row.harness_name)
                    },
                    first: items.is_empty(),
                });
            }
            if let Some(Item::Header { count, .. }) = items.get_mut(heading) {
                *count += 1;
            }
            previous = Some(group);
            offsets.push(items.len());
            items.push(Item::Row(index));
        }
        // Fixed-height rows: metadata refreshes need no remeasurement.
        if self
            .model_menu
            .cache
            .borrow()
            .as_ref()
            .is_none_or(|c| c.items != items)
        {
            let offset = self.model_menu.list.logical_scroll_top();
            let old = self.model_menu.cache.borrow();
            let anchor = old
                .as_ref()
                .and_then(|cache| match cache.items.get(offset.item_ix) {
                    Some(Item::Row(index)) => cache.rows.get(*index),
                    _ => None,
                });
            let position = anchor
                .and_then(|anchor| rows.iter().position(|row| row.same_choice(anchor)))
                .and_then(|index| offsets.get(index).copied());
            self.model_menu.list.reset(items.len());
            if let Some(item_ix) = position {
                self.model_menu.list.scroll_to(gpui::ListOffset {
                    item_ix,
                    offset_in_item: offset.offset_in_item,
                });
            }
        }
        let cache = Arc::new(Cache {
            rows,
            items,
            offsets,
        });
        *self.model_menu.cache.borrow_mut() = Some(cache.clone());
        cache
    }
    pub(super) fn scroll_reference_row(&self, row: usize, cx: &App) {
        let items = self.reference_items(cx);
        if let Some(&index) = items.offsets.get(row) {
            if self.model_menu.list.bounds_for_item(index).is_some() {
                self.model_menu.list.scroll_to_reveal_item(index);
            } else {
                self.model_menu.list.scroll_to(gpui::ListOffset {
                    item_ix: index,
                    offset_in_item: px(0.),
                });
            }
        }
    }
    pub(super) fn reset_reference_scroll(&self) {
        self.model_menu.list.scroll_to(gpui::ListOffset::default());
    }

    /// Hovering a row shows its card; moving toward an open card across
    /// other rows keeps the card until the pointer settles.
    pub(super) fn hover_model_row(
        &mut self,
        index: usize,
        pointer: gpui::Point<gpui::Pixels>,
        entered: bool,
        cx: &mut Context<Self>,
    ) {
        let current = self.active;
        let bounds = self.model_menu.card_bounds;
        let left = self.model_menu.card_left;
        let action = if entered {
            self.model_menu
                .hover
                .enter(Some(&current), &index, pointer, bounds, left)
        } else {
            self.model_menu
                .hover
                .moved(Some(&current), &index, pointer, bounds, left)
        };
        match action {
            popover::HoverAction::None => {}
            popover::HoverAction::Open => {
                self.model_menu.hover.record_origin(pointer);
                if self.active != index || self.compact_keyboard {
                    self.active = index;
                    self.compact_keyboard = false;
                    cx.notify();
                }
            }
            popover::HoverAction::Defer => {
                // The row's identity, checked again when the grace ends: a
                // catalog refresh can move another model to this index.
                let hovered = self
                    .model_rows(cx)
                    .get(index)
                    .map(|row| (row.harness, row.model.id.clone()));
                self.model_menu.hover.defer(cx, move |this, cx| {
                    let still_there = this
                        .model_rows(cx)
                        .get(index)
                        .map(|row| (row.harness, row.model.id.clone()))
                        == hovered;
                    if this.is_open()
                        && this.active == current
                        && this.model_menu.hover.pending() == Some(&index)
                        && still_there
                    {
                        this.model_menu.hover.record_origin(pointer);
                        this.active = index;
                        this.compact_keyboard = false;
                        cx.notify();
                    }
                });
            }
        }
    }

    fn reference_item(
        &mut self,
        cache: &Cache,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        match &cache.items[index] {
            Item::Favorites(count) => div()
                .h(px(HEADER_HEIGHT))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(
                    div()
                        .size(px(14.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            crate::icons::icon(crate::icons::STAR_BOLD)
                                .size(px(12.))
                                .text_color(theme.text_muted),
                        ),
                )
                .child(div().flex_1().child("Favorites"))
                .child(count.to_string())
                .into_any_element(),
            Item::Header {
                count,
                group,
                provider,
                name,
                first,
            } => div()
                .w_full()
                .when(!first, |el| {
                    el.mt(px(4.))
                        .border_t_1()
                        .border_color(theme.border.opacity(HAIRLINE))
                })
                .h(px(HEADER_HEIGHT))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child({
                    // Centered in the rows' 14px icon column, in the
                    // heading's quiet gray: the rows carry the brand colors.
                    div()
                        .size(px(14.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::icons::mono_brand_icon(
                            group.icon().0,
                            12.,
                            theme.text_muted,
                        ))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SensitiveText::new(self.way_heading(
                            *provider,
                            name.clone(),
                            cx,
                        ))),
                )
                .child(count.to_string())
                .into_any_element(),
            Item::Row(index) => self.reference_row(&cache.rows[*index], *index, cx),
        }
    }

    /// A provider's group heading, naming the way (account or CLIProxy)
    /// its models are listed for when it has more than one.
    fn way_heading(&self, family: HarnessId, name: SharedString, cx: &App) -> SharedString {
        let Some(current) = self.current_way(family, cx) else {
            return name;
        };
        self.ways(family, cx)
            .into_iter()
            .find(|w| w.way == current)
            .map_or(name.clone(), |w| format!("{name} · {}", w.label).into())
    }

    fn reference_row(
        &mut self,
        row: &ModelRowData,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(test)]
        {
            self.model_menu.rows_built += 1;
        }
        let theme = Theme::of(cx).for_popup();
        let favorite = self.is_starred(row);
        let selected = self.row_is_selected(row, cx);
        let new_chat = self.opens_new_chat(row, cx).is_some();
        let highlighted = self.active == index;
        let is_default = crate::settings::default_model(cx).is_some_and(|model| {
            super::entry(model.provider, &model.model_options) == row.harness
                && model.model == row.model.id
        });
        // Same-named rows read alike in the list; the accessible name and
        // the card's tooltip tell them apart.
        let attribution: Option<SharedString> = row.ambiguous.then(|| {
            row.model
                .description
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .unwrap_or(&row.model.id)
                .to_owned()
                .into()
        });
        let (name, _) = display_label(&row.model);
        let label: SharedString = name.to_owned().into();
        let selector = format!("model-row-{}-{}", row.harness_name, row.model.id);
        // Favorites mix accounts under one heading; the account's short name
        // says whose copy each row is. Provider groups name it in their heading.
        let account = (self.model_account.is_none() && favorite)
            .then(|| self.account_tag(row, cx))
            .flatten();
        let runs_on = if new_chat {
            None
        } else if self.cloud_models_active(cx) {
            self.cloud_model_runs_on(row.harness, row.account_id.as_deref(), &row.model.id, cx)
        } else {
            zuse_viewport::model_runs_on::harness(&String::from(row.harness), &row.model.id, None)
        };
        let runs_on = runs_on
            .filter(|source| {
                favorite
                    || highlighted
                    || selected
                    || source.kind == zuse_viewport::model_runs_on::Kind::Key
            })
            .map(|runs_on| {
                ui::runs_on_badge(
                    ("model-runs-on", index),
                    gpui::svg()
                        .path(SharedString::from(format!("icons/{}.svg", runs_on.glyph)))
                        .text_color(theme.text_muted),
                    runs_on.tooltip,
                )
            });
        let badge = if new_chat {
            Some((
                "New chat",
                "Your own account runs this model in a new chat.",
            ))
        } else {
            super::payment_badge(&row.model)
        };
        let item = div()
            .id(("model-row", index))
            .when(name.chars().count() > 25 || row.ambiguous, |el| {
                el.tip(SharedString::from(row.model.label.clone()))
            })
            .debug_selector(move || selector)
            .role(gpui::Role::ListBoxOption)
            .aria_label(SharedString::from(match &attribution {
                Some(attribution) => {
                    format!("{} ({attribution}) · {}", row.model.label, row.harness_name)
                }
                None => format!("{} · {}", row.model.label, row.harness_name),
            }))
            .aria_selected(selected)
            .tab_index(0)
            .relative()
            .h(px(ROW_HEIGHT))
            .px(px(8.))
            .rounded(px(MODEL_ROW_RADIUS))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .text_size(crate::typography::text_sm())
            .text_color(theme.text)
            .when(selected, |el| el.text_color(theme.text_strong))
            .when(highlighted, |el| {
                el.bg(theme.text.opacity(0.09))
                    .text_color(theme.text_strong)
            })
            .when(self.compact_keyboard && highlighted, |el| {
                el.aria_active_descendant()
            })
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                if *hovered {
                    this.hover_model_row(index, window.mouse_position(), true, cx);
                } else {
                    this.model_menu.hover.leave(&index);
                }
            }))
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    this.hover_model_row(index, event.position, false, cx);
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.activate_model_index(index, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.activate_model_index(index, cx)))
            .child({
                // Each row wears its maker's own color (Claude's orange,
                // Gemini's blue...); monochrome marks stay muted.
                let (path, tint) = super::ModelGroup::of(row.harness, &row.model).icon();
                crate::icons::brand_icon(path, 14., tint.unwrap_or(theme.text))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(selected, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                            .child(label),
                    )
                    .when_some(account, |el, account| {
                        el.child(
                            div()
                                .min_w_0()
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(theme.muted_fill().opacity(0.6))
                                .truncate()
                                .text_size(px(10.))
                                .text_color(theme.text_muted)
                                .child(SensitiveText::new(account)),
                        )
                    })
                    .when_some(badge, |el, (badge, tip)| {
                        el.child(
                            div()
                                .id(("model-payment", index))
                                .flex_none()
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(theme.accent.opacity(0.14))
                                .text_size(px(10.))
                                .text_color(theme.accent)
                                .tip(SharedString::from(tip))
                                .child(badge),
                        )
                    }),
            )
            .when(favorite, |el| {
                el.child(
                    crate::icons::icon(crate::icons::STAR_BOLD)
                        .size(px(12.))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
            })
            .when(is_default, |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(theme.text_muted)
                        .child("Default"),
                )
            })
            // The check leads the trailing marks; where it runs closes the row.
            .when(selected, |el| el.child(model_check(&theme)))
            .when_some(runs_on, |el, badge| el.child(badge));
        div()
            .pb(px(popover::MENU_GAP))
            .child(item)
            .into_any_element()
    }

    /// A provider picked on the rail that the refreshed catalog no longer
    /// offers would hide every other model (search included): fall back to
    /// listing every model.
    pub(super) fn heal_model_scope(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.model_scope else {
            return;
        };
        if !matches!(self.catalog(cx).harnesses, Loadable::Ready(_)) {
            return;
        }
        let missing_maker = self.model_maker.is_some_and(|maker| {
            self.catalog(cx)
                .models
                .get(&HarnessId::Zuse)
                .and_then(Loadable::ready)
                .is_some()
                && !self.zuse_makers(cx).tabs.contains(&maker)
        });
        if missing_maker
            || !self
                .rail_descriptors(cx)
                .iter()
                .any(|p| accounts::family(p.id) == scope)
        {
            self.model_scope = None;
            self.model_maker = None;
            self.model_account = None;
            self.model_rail = ModelRail::All;
            self.model_menu.hover.reset();
            self.active = self.selected_model_index(cx);
            cx.notify();
        } else if self
            .model_account
            .as_ref()
            .is_some_and(|id| !self.account_choices(scope, cx).iter().any(|a| a.id == *id))
        {
            // A signed-out account's tab falls back to its provider's.
            self.model_account = None;
            self.model_menu.hover.reset();
            self.active = self.selected_model_index(cx);
            cx.notify();
        }
    }

    /// Narrow the list to one provider, or (`None`) list every model.
    pub(super) fn scope_model_menu(&mut self, scope: Option<HarnessId>, cx: &mut Context<Self>) {
        self.scope_model_account(scope, None, cx);
    }

    /// Narrow the list to one provider, and to one of its saved accounts
    /// when `account` names one.
    pub(super) fn scope_model_account(
        &mut self,
        scope: Option<HarnessId>,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.apply_model_scope(scope, account, None, cx);
    }

    fn apply_model_scope(
        &mut self,
        scope: Option<HarnessId>,
        account: Option<String>,
        maker: Option<ModelMaker>,
        cx: &mut Context<Self>,
    ) {
        let scope = scope.map(accounts::family);
        self.model_scope = scope;
        self.model_account = account.filter(|_| scope.is_some());
        self.model_maker = maker;
        self.model_rail = if scope.is_none() {
            ModelRail::All
        } else {
            ModelRail::Harness
        };
        if let Some(provider) = scope {
            let proxy = provider == HarnessId::ClaudeCode
                && (self.current_way(provider, cx) == Some(accounts::Way::Proxy)
                    || !self.rail_descriptors(cx).iter().any(|p| p.id == provider));
            self.ensure_models(
                if proxy {
                    HarnessId::ClaudeProxy
                } else {
                    provider
                },
                false,
                cx,
            );
        } else {
            self.prefetch_models(false, cx);
        }
        self.model_menu.hover.reset();
        self.active = self.selected_model_index(cx);
        self.reset_reference_scroll();
        if self.active > 0 {
            self.scroll_reference_row(self.active, cx);
        }
        self.refresh_compact_placeholder(cx);
        cx.notify();
    }

    /// A rail click narrows the list to that provider; clicking the
    /// highlighted tab again returns to every model.
    fn toggle_model_scope(&mut self, scope: Option<HarnessId>, cx: &mut Context<Self>) {
        let scope = scope.filter(|scope| self.model_scope != Some(*scope));
        self.scope_model_menu(scope, cx);
    }

    /// Whether one rail tab covers both Claude Code's models and the Zuse
    /// agent's Claude models: two tabs would wear the same mark. With several
    /// accounts Claude Code's tabs are badged, so the plain one stays apart.
    fn claude_tab_is_shared(&self, providers: &[HarnessDescriptor], cx: &App) -> bool {
        let offers = |id| providers.iter().any(|p| p.id == id);
        offers(HarnessId::ClaudeCode)
            && offers(HarnessId::Zuse)
            && self.ways(HarnessId::ClaudeCode, cx).is_empty()
    }

    /// The makers of the models the Zuse agent offers, in picker order.
    fn zuse_makers(&self, cx: &App) -> Arc<MakerIndex> {
        let cloud = self.cloud_models_active(cx);
        if let Some(index) = self
            .model_menu
            .makers
            .borrow()
            .as_ref()
            .filter(|index| index.revision == self.catalog_rev && index.cloud == cloud)
        {
            return index.clone();
        }
        let mut ordered: Vec<_> = self
            .catalog(cx)
            .models
            .get(&HarnessId::Zuse)
            .and_then(Loadable::ready)
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, model)| (ModelMaker::of(&model.id, &model.label), i))
            .collect();
        ordered.sort_unstable();
        let mut tabs: Vec<_> = ordered.iter().map(|&(maker, _)| maker).collect();
        tabs.dedup();
        let index = Arc::new(MakerIndex {
            cloud,
            revision: self.catalog_rev,
            ordered,
            tabs,
        });
        *self.model_menu.makers.borrow_mut() = Some(index.clone());
        index
    }

    /// A maker's rail tab narrows the Zuse agent's models to that maker;
    /// clicking the highlighted tab again returns to every model.
    fn pick_maker_tab(&mut self, maker: ModelMaker, cx: &mut Context<Self>) {
        if self.model_scope == Some(HarnessId::Zuse) && self.model_maker == Some(maker) {
            self.scope_model_menu(None, cx);
            return;
        }
        self.apply_model_scope(Some(HarnessId::Zuse), None, Some(maker), cx);
    }

    /// The device whose Settings → Providers holds this picker's proxy.
    fn proxy_device(&self, cx: &App) -> Option<String> {
        self.space_target(cx)
            .or_else(|| self.state.read(cx).local_device_id.clone())
    }

    fn account_tab(
        &self,
        id: impl Into<gpui::ElementId>,
        label: SharedString,
        active: bool,
        glyph: Option<AnyElement>,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let expanded = self.model_menu.rail_expanded && glyph.is_some();
        ui::provider_tab(id, label.clone(), active, false, glyph)
            .w_full()
            .h(px(RAIL_TAB))
            .text_color(theme.text)
            .when(active, |el| el.bg(theme.text.opacity(0.11)))
            .when(expanded, |el| {
                let (title, provider) = match label.split_once(" · ") {
                    Some((provider, account)) => (account, Some(provider)),
                    None => (label.as_ref(), None),
                };
                el.justify_start()
                    .pl(px(RAIL_GLYPH_INSET))
                    .pr(px(6.))
                    .gap(px(10.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .line_height(px(14.))
                            .child(div().truncate().child(SensitiveText::new(title.to_owned())))
                            .when_some(provider, |el, provider| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.))
                                        .text_color(theme.text_muted)
                                        .child(provider.to_owned()),
                                )
                            }),
                    )
            })
            .cursor_pointer()
            .tip(label)
    }

    fn toggle_account_labels(&mut self, cx: &mut Context<Self>) {
        self.model_menu.rail_expanded = !self.model_menu.rail_expanded;
        self.model_menu.reset_card_side();
        cx.stop_propagation();
        cx.notify();
    }

    fn maker_tab(
        &self,
        index: usize,
        maker: ModelMaker,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (path, tint) = super::maker_brand_icon(maker);
        let label: SharedString = maker.name().into();
        let active = self.model_scope == Some(HarnessId::Zuse) && self.model_maker == Some(maker);
        let selector = format!("model-tab {label}");
        let glyph = crate::icons::brand_icon(path, 16., tint.unwrap_or(theme.text));
        self.account_tab(
            ("maker-tab", index),
            label,
            active,
            Some(glyph.into_any_element()),
            theme,
        )
        .debug_selector(move || selector)
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                this.pick_maker_tab(maker, cx);
            }
        }))
        .on_click(cx.listener(move |this, _, _, cx| this.pick_maker_tab(maker, cx)))
        .into_any_element()
    }

    fn rail_tab(
        &self,
        id: impl Into<gpui::ElementId>,
        label: SharedString,
        active: bool,
        glyph: Option<AnyElement>,
        scope: Option<HarnessId>,
        way: Option<accounts::Way>,
        maker: Option<ModelMaker>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The shared provider tab: "All" as text, providers as their marks.
        let selector = format!("model-tab {label}");
        let key_way = way.clone();
        let theme = Theme::of(cx).for_popup();
        self.account_tab(id, label, active, glyph, &theme)
            .debug_selector(move || selector)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.pick_rail_tab(scope, key_way.clone(), maker, cx);
                }
            }))
            .on_click(
                cx.listener(move |this, _, _, cx| {
                    this.pick_rail_tab(scope, way.clone(), maker, cx)
                }),
            )
            .into_any_element()
    }

    /// A rail click. A provider tab narrows the list to that provider; an
    /// account's tab narrows it to the provider as that account runs it.
    /// Clicking the highlighted tab again returns to every model. `maker` is
    /// the group the Zuse agent lists that account's models under.
    fn pick_rail_tab(
        &mut self,
        scope: Option<HarnessId>,
        way: Option<accounts::Way>,
        maker: Option<ModelMaker>,
        cx: &mut Context<Self>,
    ) {
        let (Some(family), Some(way)) = (scope, way) else {
            self.toggle_model_scope(scope, cx);
            return;
        };
        if self.tab_is_open(family, maker) && self.current_way(family, cx) == Some(way.clone()) {
            self.scope_model_menu(None, cx);
        } else {
            // Apply the route and scope together: rebuilding the full list
            // between them would immediately discard that snapshot.
            self.ways_view.insert(family, way.clone());
            self.catalog_rev += 1;
            self.config_row = None;
            let scope = maker.map_or(family, |_| HarnessId::Zuse);
            self.apply_model_scope(Some(scope), None, maker, cx);
            // When already on this provider, clicking another account tab
            // immediately selects that account for the chat/draft.
            if let accounts::Way::Account(id) = way
                && self.selected_agent(cx) == Some(family)
            {
                self.select_account(family, id, cx);
            }
        }
    }

    /// Whether the list is narrowed to `family`, or to the `maker` whose
    /// models the Zuse agent runs on `family`'s accounts.
    fn tab_is_open(&self, family: HarnessId, maker: Option<ModelMaker>) -> bool {
        match maker {
            Some(_) => self.model_scope == Some(HarnessId::Zuse) && self.model_maker == maker,
            None => self.model_scope == Some(family),
        }
    }

    /// The agent whose several accounts run `maker`'s models on the Zuse agent.
    fn maker_accounts(&self, maker: ModelMaker, cx: &App) -> Option<HarnessId> {
        let models = self
            .catalog(cx)
            .models
            .get(&HarnessId::Zuse)
            .and_then(Loadable::ready)?;
        self.zuse_makers(cx)
            .ordered
            .iter()
            .filter(|(of, _)| *of == maker)
            .map(|&(_, index)| {
                self.account_agent(HarnessId::Zuse, Some(models[index].id.as_str()), cx)
            })
            .find(|agent| *agent != HarnessId::Zuse && !self.ways(*agent, cx).is_empty())
    }

    /// One tab per way `family`'s models run: its mark with the account's
    /// initial on a colored badge.
    fn way_tabs(
        &self,
        family: HarnessId,
        name: &str,
        maker: Option<ModelMaker>,
        next_id: &mut usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let ways = self.ways(family, cx);
        let current = self.current_way(family, cx);
        let open = self.tab_is_open(family, maker);
        let initials = way_initials(&ways);
        let mut tint_index = 0;
        ways.into_iter()
            .zip(initials)
            .map(|(choice, initial)| {
                let proxy = choice.way == accounts::Way::Proxy;
                let (path, tint) = if proxy {
                    picker_brand(HarnessId::ClaudeProxy, theme.text_muted)
                } else {
                    picker_brand(family, theme.text)
                };
                let color = if proxy {
                    theme.text_muted
                } else {
                    tint_index += 1;
                    way_tint(tint_index - 1)
                };
                let mark = crate::icons::brand_icon(
                    path,
                    16.,
                    if proxy { theme.text_muted } else { tint },
                );
                *next_id += 1;
                self.rail_tab(
                    ("way-tab", *next_id),
                    format!("{name} · {}", choice.label).into(),
                    open && current.as_ref() == Some(&choice.way),
                    Some(way_mark(mark, initial, color, &theme)),
                    Some(family),
                    Some(choice.way),
                    maker,
                    cx,
                )
            })
            .collect()
    }

    pub(super) fn render_reference_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.compact_model_list = true;
        self.heal_model_scope(cx);
        let theme = Theme::of(cx).for_popup();
        let items = self.reference_items(cx);
        let total = items.rows.len();
        let empty = total == 0;
        let proxy_down = (!matches!(self.catalog(cx).harnesses, Loadable::Error(_)))
            .then(|| {
                self.proxy_down_note(
                    // The proxy's trouble shows where its models would list.
                    (self.model_scope.is_none_or(|s| s == HarnessId::ClaudeCode)
                        && self.current_way(HarnessId::ClaudeCode, cx)
                            == Some(accounts::Way::Proxy))
                    .then_some(HarnessId::ClaudeProxy)
                    .or(self.model_scope),
                    &theme,
                    window,
                    cx,
                )
            })
            .flatten();
        let proxy_shown = proxy_down.is_some();
        let error = if self.cloud_models_active(cx) {
            self.cloud.model_error.clone()
        } else {
            None
        }
        .or_else(|| match self.catalog(cx).harnesses {
            Loadable::Error(message) => Some(message.clone()),
            _ => (!self.cloud_models_active(cx) && !proxy_shown)
                .then(|| self.scoped_model_refresh_error(cx))
                .flatten(),
        });
        let providers = self.rail_descriptors(cx);
        let loading = matches!(
            self.catalog(cx).harnesses,
            Loadable::Loading | Loadable::Idle
        ) || providers.iter().any(|p| {
            self.model_scope.is_none_or(|scope| scope == p.id)
                && matches!(
                    self.catalog(cx).models.get(&p.id),
                    None | Some(Loadable::Loading | Loadable::Idle)
                )
        });
        // Nothing is on its way while the computer is not connected: say so,
        // with Retry, never "Checking available agents…" forever.
        let unreachable = if loading {
            self.catalog_unreachable(cx)
        } else {
            None
        };
        let loading = loading && unreachable.is_none();
        let error = error.or(unreachable);
        self.compact_motion.frame_height = MENU_HEIGHT.min(self.menu_geometry().height);
        // A narrowed list always keeps its way back to every model, and a
        // provider with several accounts needs the rail to switch between them.
        let several_ways = providers.iter().any(|p| {
            !self.ways(accounts::family(p.id), cx).is_empty()
                || (p.id == HarnessId::Zuse
                    && (self.zuse_makers(cx).tabs.iter())
                        .any(|maker| self.maker_accounts(*maker, cx).is_some()))
        });
        let maker_tabs = providers.iter().any(|p| p.id == HarnessId::Zuse)
            && self.zuse_makers(cx).tabs.len() > 1;
        let expanded = self.model_menu.rail_expanded;
        let rail = (providers.len() > 1
            || self.model_scope.is_some()
            || several_ways
            || maker_tabs)
            .then(|| {
                let mut rail = div()
                    .id("model-provider-rail")
                    .overflow_y_scroll()
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.));
                let mut way_id = 0usize;
                // One tab per provider, and one per account where a provider
                // has several (its saved accounts, CLIProxyAPI): the provider's
                // mark with the account's initial on a colored badge.
                let claude = providers.iter().any(|p| p.id == HarnessId::ClaudeCode);
                let shared_claude = self.claude_tab_is_shared(&providers, cx);
                for (index, p) in providers.iter().enumerate() {
                    // The Zuse agent is not a choice users make: its models are
                    // offered under their makers' marks.
                    if p.id == HarnessId::Zuse {
                        for (n, maker) in self.zuse_makers(cx).tabs.iter().copied().enumerate() {
                            if shared_claude && maker == ModelMaker::Claude {
                                continue;
                            }
                            rail = match self.maker_accounts(maker, cx) {
                                Some(agent) => rail.children(self.way_tabs(
                                    agent,
                                    maker.name(),
                                    Some(maker),
                                    &mut way_id,
                                    cx,
                                )),
                                None => rail.child(self.maker_tab(n, maker, &theme, cx)),
                            };
                        }
                        continue;
                    }
                    if p.id == HarnessId::ClaudeProxy && claude {
                        continue;
                    }
                    let family = accounts::family(p.id);
                    let name: SharedString = p.name.clone().into();
                    if self.ways(family, cx).is_empty() {
                        let (path, tint) = picker_brand(p.id, theme.text);
                        rail = rail.child(self.rail_tab(
                            ("harness-tab", index),
                            name,
                            self.model_scope == Some(family),
                            Some(crate::icons::brand_icon(path, 16., tint).into_any_element()),
                            Some(family),
                            None,
                            None,
                            cx,
                        ));
                        continue;
                    }
                    rail = rail.children(self.way_tabs(family, &name, None, &mut way_id, cx));
                }
                let action = if expanded {
                    "Collapse accounts"
                } else {
                    "Expand accounts"
                };
                let toggle = div()
                    .id("model-rail-expand")
                    .role(gpui::Role::Button)
                    .aria_label(action)
                    .tab_index(0)
                    .w_full()
                    .h(px(RAIL_TAB))
                    .flex_none()
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .when(expanded, |el| {
                        el.justify_start().pl(px(RAIL_GLYPH_INSET)).gap(px(10.))
                    })
                    .when(!expanded, |el| el.justify_center())
                    .cursor_pointer()
                    .tip(action)
                    .hover(|el| el.bg(theme.text.opacity(0.08)))
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(15.))
                                    .h(px(13.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(theme.text_muted)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(px(5.))
                                            .border_r_1()
                                            .border_color(theme.text_muted),
                                    ),
                            ),
                    )
                    .when(expanded, |el| {
                        el.child(div().text_size(px(11.)).text_color(theme.text_muted).child(
                            crate::localization::text("providers-model_picker_collapse", cx),
                        ))
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_account_labels(cx)))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.toggle_account_labels(cx);
                        }
                    }));
                div()
                    .w(px(if expanded { 142. } else { 44. }))
                    .flex_none()
                    .h_full()
                    .p(px(6.))
                    .gap(px(2.))
                    .flex()
                    .flex_col()
                    .bg(theme.surface_dialog)
                    .child(self.rail_tab(
                        "model-tab-all",
                        // Localized: expanded, the tab prints this label.
                        crate::localization::text("providers-model_picker_all_models", cx).into(),
                        self.model_scope.is_none(),
                        // Expanded, "All" reads as a row like the providers
                        // below it: a glyph in their column, then its label.
                        expanded.then(|| {
                            crate::icons::icon(crate::icons::WIDGET)
                                .size(px(16.))
                                .text_color(theme.text_muted)
                                .into_any_element()
                        }),
                        None,
                        None,
                        None,
                        cx,
                    ))
                    .child(rail)
                    .child(toggle)
            });
        let list = gpui::list(
            self.model_menu.list.clone(),
            cx.processor(move |this, index, _, cx| this.reference_item(&items, index, cx)),
        )
        .size_full();
        let search = div()
            .flex_none()
            .mx(px(LIST_INSET))
            .mt(px(7.))
            .mb(px(3.))
            .rounded(px(8.))
            // A raised, ringed field that reads as an input on the dark card.
            .bg(theme.text.opacity(0.06))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .h(px(28.))
            // The magnifier sits in the rows' icon column.
            .px(px(7.))
            .flex()
            .items_center()
            .gap(px(7.))
            .child(
                crate::icons::icon(crate::icons::MAGNIFER)
                    .size(px(15.))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(div().flex_1().min_w_0().child(self.search.clone()))
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child(total.to_string()),
            );
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(search)
            .when_some(error, |body, message| {
                // Inset like the list, so the triangle and message share the
                // model rows' icon column and label line.
                body.child(div().px(px(LIST_INSET)).child(self.retry_row(
                    "model-menu-retry",
                    &message,
                    PickerKind::HarnessModel,
                    &theme,
                    window,
                    cx,
                )))
            })
            .children(proxy_down)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(LIST_INSET))
                    .pt(px(4.))
                    .pb(px(6.))
                    .when(!empty, |v| v.child(list))
                    .when(empty && !proxy_shown, |v| {
                        v.child(
                            div()
                                .px(px(12.))
                                .py(px(24.))
                                .text_size(px(12.))
                                .text_color(theme.text_muted)
                                .child(if loading && self.state.read(cx).computer_asleep() {
                                    "Waking the computer…".to_string()
                                } else if loading {
                                    crate::localization::text(
                                        "providers-model_picker_checking_available_agents",
                                        cx,
                                    )
                                } else {
                                    "No models match your search.".to_string()
                                }),
                        )
                    }),
            );
        // Reserve the detail column even for an empty search so the anchored list stays put.
        let available = (f32::from(window.viewport_size().width) - 16.).max(0.);
        let detail_width = DETAIL_GAP + model_detail::CARD_WIDTH;
        let panel_width = MENU_WIDTH + if expanded && rail.is_some() { 60. } else { 0. };
        if !self.is_settings_model() && available >= MENU_WIDTH + detail_width {
            self.model_menu.card_left = false;
            let width = panel_width.min(available - detail_width);
            let height = self.compact_motion.frame_height;
            let detail = self.render_model_detail(true, cx);
            if detail.is_none() {
                self.model_menu.card_bounds = None;
            }
            // Each card frosts only its own bounds: one blur across the whole
            // frame smeared the empty corner above the shorter detail card.
            let blur = popover::menu_blur_radius(self.open.closing_since());
            let glass =
                |card: gpui::Div| crate::frost::floating_glass(popover::CARD_RADIUS, blur, card);
            let content = div()
                .size_full()
                .flex()
                .items_end()
                .gap(px(DETAIL_GAP))
                .child(
                    div().h_full().flex_none().child(glass(
                        popover::popover_card_flush(&theme)
                            .bg(theme.surface_card)
                            .w(px(width))
                            .h_full()
                            .flex()
                            .gap_0()
                            .children(rail)
                            .child(body),
                    )),
                )
                .when_some(detail, |el, detail| {
                    el.child(
                        div().flex_none().child(glass(
                            popover::popover_card_flush(&theme)
                                .bg(theme.surface)
                                .w(px(model_detail::CARD_WIDTH))
                                .child(
                                    div()
                                        .id("model-inspector-scroll")
                                        .max_h(px(height))
                                        .overflow_y_scroll()
                                        .child(detail),
                                ),
                        )),
                    )
                })
                .into_any_element();
            return self.model_popover_frame(div(), width + detail_width, content, cx);
        }
        // In narrow windows and settings retain a single list column.
        if !self.model_menu.card_side_decided
            && let Some(frame) = self.model_menu.frame_bounds
        {
            self.model_menu.card_left = card_opens_left(
                f32::from(frame.right()),
                f32::from(window.viewport_size().width),
            );
            self.model_menu.card_side_decided = true;
        }
        let card = self
            .model_menu
            .card_side_decided
            .then(|| self.render_model_detail(false, cx))
            .flatten();
        if card.is_none() {
            self.model_menu.card_bounds = None;
        }
        // An automation's menu opens up from its form field: the card sits
        // at the menu's bottom, beside the field, not up at its top.
        let bottom = self.is_automation() && !self.menu_geometry().below;
        let card = card.map(|card| {
            popover::nested_menu_aligned(
                "model-detail",
                card,
                self.model_menu.card_left,
                CARD_WINDOW_GUTTER,
                bottom,
            )
        });
        let entity = cx.entity().downgrade();
        let content = div()
            .relative()
            .size_full()
            .flex()
            .items_stretch()
            .children(rail)
            .child(body)
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            if this.model_menu.frame_bounds != Some(bounds) {
                                this.model_menu.frame_bounds = Some(bounds);
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(card)
            .into_any_element();
        let blur = popover::menu_blur_radius(self.open.closing_since());
        crate::frost::floating_glass(
            popover::CARD_RADIUS,
            blur,
            self.popover_frame_flush(panel_width.min(available), content, cx),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bare_model, descriptor};
    use super::*;

    #[test]
    fn only_split_a_verified_local_login() {
        let label = "GPT · Astra · codex (local)";
        let model = bare_model("local/codex/astra", label);
        assert_eq!(
            display_label(&model),
            ("GPT · Astra", Some("codex (local)"))
        );
        assert_eq!(
            display_label(&bare_model("api/codex/astra", label)),
            (label, None)
        );
        assert_eq!(
            display_label(&bare_model("local/other/astra", label)),
            (label, None)
        );
    }

    #[gpui::test]
    fn maker_tabs_share_navigation_rows_and_refresh_with_catalog(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            crate::composer::init(cx, Default::default());
        });
        let handle = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            Pickers::new(state, cx)
        });
        handle
            .update(cx, |picker, _, cx| {
                let provider = HarnessId::Zuse;
                picker.config.harness = Some(provider);
                picker.config.model = Some("gpt-b".into());
                picker.harnesses = Loadable::Ready(vec![descriptor(provider, "Zuse")]);
                picker.models.insert(
                    provider,
                    Loadable::Ready(vec![
                        bare_model("gpt-a", "GPT A"),
                        bare_model("claude", "Claude"),
                        bare_model("gpt-b", "GPT B"),
                    ]),
                );
                picker.catalog_rev += 1;
                picker.open.open(PickerKind::HarnessModel);
                let makers = picker.zuse_makers(cx);
                assert_eq!(makers.tabs, [ModelMaker::Claude, ModelMaker::OpenAi]);
                let menu = picker.reference_items(cx);
                assert_eq!(menu.offsets, [1, 3, 4]);
                assert_eq!(picker.selected_model_index(cx), 2);
                picker.active = 1;
                assert!(Arc::ptr_eq(&menu, &picker.reference_items(cx)));
                assert!(Arc::ptr_eq(&menu.rows, &picker.model_rows(cx)));
                picker.pick_maker_tab(ModelMaker::OpenAi, cx);
                assert!(Arc::ptr_eq(&makers, &picker.zuse_makers(cx)));
                let filtered = picker.reference_items(cx);
                assert_eq!(filtered.offsets, [1, 2]);
                assert_eq!(filtered.rows[picker.active].model.id, "gpt-b");
                picker.models.insert(
                    provider,
                    Loadable::Ready(vec![bare_model("claude", "Claude")]),
                );
                picker.catalog_rev += 1;
                picker.heal_model_scope(cx);
                assert_eq!(picker.model_maker, None);
                assert_eq!(picker.zuse_makers(cx).tabs, [ModelMaker::Claude]);
            })
            .unwrap();
    }
    /// A chat and a favorite saved as "opus" are the catalog's Opus row: it
    /// is listed once, with its reasoning, and one Claude tab covers it.
    #[gpui::test]
    fn an_aliased_favorite_is_its_catalog_row_under_one_claude_tab(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            cx.set_reduce_motion(true);
            let mut settings = crate::settings::UiSettings::default();
            settings.compact_model_picker = true;
            crate::settings::init(settings, dir.path(), cx);
        });
        let (picker, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut picker = Pickers::new(state, cx);
            picker.harnesses = Loadable::Ready(vec![
                descriptor(HarnessId::ClaudeCode, "Claude Code"),
                descriptor(HarnessId::Zuse, "Zuse"),
            ]);
            picker.config.harness = Some(HarnessId::ClaudeCode);
            picker.config.model = Some("opus".into());
            picker
                .defaults
                .toggle_favorite(HarnessId::ClaudeCode, "opus");
            picker
        });
        picker.update(cx, |picker, cx| {
            let mut opus = bare_model("claude-opus-5-5", "Opus 5.5");
            opus.reasoning_levels = vec![ReasoningLevel::Low, ReasoningLevel::High];
            let claude = vec![bare_model("claude-fable-5-1", "Fable 5.1"), opus];
            picker.apply_model_catalog(HarnessId::ClaudeCode, Loadable::Ready(claude), cx);
            let zuse = vec![
                bare_model("local/claude/claude-opus-5-5", "Opus 5.5 · claude (local)"),
                bare_model("local/codex/gpt-6", "GPT-6 · codex (local)"),
            ];
            picker.apply_model_catalog(HarnessId::Zuse, Loadable::Ready(zuse), cx);
        });
        cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open_model_menu(window, cx)));
        cx.run_until_parked();
        let ids = |picker: &Pickers, cx: &App| {
            picker
                .model_rows(cx)
                .iter()
                .map(|row| row.model.id.clone())
                .collect::<Vec<_>>()
        };
        picker.read_with(cx, |picker, cx| {
            assert_eq!(
                ids(picker, cx),
                [
                    "claude-opus-5-5",
                    "claude-fable-5-1",
                    "local/claude/claude-opus-5-5",
                    "local/codex/gpt-6"
                ]
            );
            let detail = picker.model_detail(cx).expect("the favorite has a card");
            assert!(detail.favorite);
            assert_eq!(detail.row.model.id, "claude-opus-5-5");
            assert_eq!(detail.effort.expect("reasoning").labels.len(), 2);
        });
        assert!(cx.debug_bounds("model-tab Claude Code").is_some());
        assert!(cx.debug_bounds("model-tab OpenAI").is_some());
        assert!(cx.debug_bounds("model-tab Claude").is_none());
        picker.update(cx, |picker, cx| {
            picker.scope_model_menu(Some(HarnessId::ClaudeCode), cx);
            assert_eq!(
                ids(picker, cx),
                [
                    "claude-opus-5-5",
                    "claude-fable-5-1",
                    "local/claude/claude-opus-5-5"
                ]
            );
        });
    }
    #[gpui::test]
    fn large_model_menu_virtualizes_rows_and_keeps_its_place(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            cx.set_reduce_motion(true);
            let mut settings = crate::settings::UiSettings::default();
            settings.compact_model_picker = true;
            crate::settings::init(settings, dir.path(), cx);
        });
        let models: Vec<_> = (0..300)
            .map(|index| {
                // Locally only Unlimited open credit models are ever listed.
                let mut model = super::super::tests::bare_model(
                    &format!("managed/qwen-{index}"),
                    &format!("Qwen {index}"),
                );
                model.unlimited = true;
                model
            })
            .collect();
        let (picker, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut picker = Pickers::new(state, cx);
            picker.harnesses = Loadable::Ready(vec![super::super::tests::descriptor(
                HarnessId::Zuse,
                "Zuse",
            )]);
            picker
                .models
                .insert(HarnessId::Zuse, Loadable::Ready(models.clone()));
            picker
        });
        cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open_model_menu(window, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            picker.update(cx, |picker, _| picker.model_menu.rows_built = 0);
            window.refresh();
            window.draw(cx).clear();
        });
        let (items, initial_rows_built) = picker.read_with(cx, |picker, cx| {
            assert_eq!(picker.model_rows(cx).len(), 300);
            (picker.reference_items(cx), picker.model_menu.rows_built)
        });
        assert!(
            (1..48).contains(&initial_rows_built),
            "{initial_rows_built} rows on first frame"
        );

        let row = cx
            .debug_bounds("model-row-Zuse-managed/qwen-3")
            .expect("visible model");
        picker.update(cx, |picker, _| picker.model_menu.rows_built = 0);
        cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
        picker.read_with(cx, |picker, cx| {
            assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/qwen-3");
            assert!(Arc::ptr_eq(&items, &picker.reference_items(cx)));
            assert!(
                picker.model_menu.rows_built < 48,
                "{} rows on hover",
                picker.model_menu.rows_built
            );
        });

        picker.update(cx, |picker, cx| {
            let offset = gpui::ListOffset {
                item_ix: 81,
                offset_in_item: px(4.),
            };
            picker.model_menu.list.scroll_to(offset);
            let mut refreshed = models;
            let mut new = super::super::tests::bare_model("managed/qwen-new", "Qwen new");
            new.unlimited = true;
            refreshed.insert(0, new);
            picker.apply_model_catalog(HarnessId::Zuse, Loadable::Ready(refreshed), cx);
            assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/qwen-3");
            let _ = picker.reference_items(cx);
            assert_eq!(picker.model_menu.list.logical_scroll_top().item_ix, 82);
        });
    }
    #[gpui::test]
    fn search_edits_reset_compact_scroll_even_when_rows_are_identical(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            cx.set_reduce_motion(true);
            let mut settings = crate::settings::UiSettings::default();
            settings.compact_model_picker = true;
            crate::settings::init(settings, dir.path(), cx);
        });
        let models: Vec<_> = (0..300)
            .map(|index| {
                // Locally only Unlimited open credit models are ever listed.
                let mut model = super::super::tests::bare_model(
                    &format!("managed/qwen-{index}"),
                    &format!("Qwen {index}"),
                );
                model.unlimited = true;
                model
            })
            .collect();
        let (picker, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut picker = Pickers::new(state, cx);
            picker.harnesses = Loadable::Ready(vec![super::super::tests::descriptor(
                HarnessId::Zuse,
                "Zuse",
            )]);
            picker
                .models
                .insert(HarnessId::Zuse, Loadable::Ready(models.clone()));
            picker
        });
        cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open_model_menu(window, cx)));
        cx.run_until_parked();
        for query in ["qwen", "QWEN", " Qwen ", ""] {
            picker.update(cx, |picker, cx| {
                let _ = picker.reference_items(cx);
                picker.active = 80;
                picker.model_menu.list.scroll_to(gpui::ListOffset {
                    item_ix: 81,
                    offset_in_item: px(4.),
                });
                picker
                    .search
                    .update(cx, |input, cx| input.set_text(query, cx));
            });
            cx.run_until_parked();
            picker.read_with(cx, |picker, cx| {
                assert_eq!(picker.model_rows(cx).len(), 300);
                assert_eq!(picker.active, 0);
                assert_eq!(
                    picker.model_menu.list.logical_scroll_top().item_ix,
                    0,
                    "query {query:?}"
                );
                assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/qwen-0");
            });
        }
        picker.update(cx, |picker, cx| {
            picker.activate_model_row(cx);
            assert_eq!(picker.selection(cx).model_id, Some("managed/qwen-0"));
        });
    }

    #[gpui::test]
    fn compact_navigation_reveals_unmeasured_rows(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            cx.set_reduce_motion(true);
            let mut settings = crate::settings::UiSettings::default();
            settings.compact_model_picker = true;
            crate::settings::init(settings, dir.path(), cx);
        });
        let models: Vec<_> = (0..300)
            .map(|index| {
                // Locally only Unlimited open credit models are ever listed.
                let mut model = super::super::tests::bare_model(
                    &format!("managed/qwen-{index}"),
                    &format!("Qwen {index}"),
                );
                model.unlimited = true;
                model
            })
            .collect();
        let (picker, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut picker = Pickers::new(state, cx);
            picker.harnesses = Loadable::Ready(vec![super::super::tests::descriptor(
                HarnessId::Zuse,
                "Zuse",
            )]);
            picker
                .models
                .insert(HarnessId::Zuse, Loadable::Ready(models.clone()));
            picker
        });
        cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open_model_menu(window, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            picker.update(cx, |picker, cx| {
                picker.on_key_down(
                    &gpui::KeyDownEvent {
                        keystroke: gpui::Keystroke::parse("up").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    },
                    window,
                    cx,
                );
                assert_eq!(picker.active, 299);
                assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/qwen-299");
            })
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-row-Zuse-managed/qwen-299").is_some(),
            "keyboard target must be rendered"
        );
        picker.update(cx, |picker, cx| {
            picker.pick_model("managed/qwen-299".into(), cx);
            assert_eq!(picker.selection(cx).model_id, Some("managed/qwen-299"));
            picker.scope_model_menu(Some(HarnessId::Zuse), cx);
            assert_eq!(picker.active, 299);
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-row-Zuse-managed/qwen-299").is_some(),
            "tab switch must reveal the active model"
        );
        picker.update(cx, |picker, cx| {
            let mut refreshed = models.clone();
            refreshed.rotate_right(1);
            picker.apply_model_catalog(HarnessId::Zuse, Loadable::Ready(refreshed), cx);
            assert_eq!(picker.active, 0);
            assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/qwen-299");
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-row-Zuse-managed/qwen-299").is_some(),
            "catalog reorder must reveal the keyboard target"
        );
        picker.update(cx, |picker, cx| {
            picker.activate_model_row(cx);
            assert_eq!(picker.selection(cx).model_id, Some("managed/qwen-299"));
            picker.apply_model_catalog(HarnessId::Zuse, Loadable::Ready(models), cx);
        });
        cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open_model_menu(window, cx)));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-row-Zuse-managed/qwen-299").is_some(),
            "opening must reveal the selected model"
        );
    }
}
