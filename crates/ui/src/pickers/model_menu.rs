//! The model menu: a provider rail, a searchable list (favorites first, then
//! one group per provider) and a detail card for the hovered model.
use super::*;
use crate::tooltip::TooltipExt as _;
use std::{cell::RefCell, sync::Arc};
use zuse_viewport::model_picker_style as ui;

/// The rule between provider groups.
const HAIRLINE: f32 = 0.45;

/// The list card's width (rail included) and tallest height.
pub(super) const MENU_WIDTH: f32 = 344.;
const SEARCH_INSET: f32 = 10.;
pub(super) const MENU_HEIGHT: f32 = 380.;
const RAIL_WIDTH: f32 = 44.;
const ROW_HEIGHT: f32 = compact::COMPACT_ROW_HEIGHT;
const HEADER_HEIGHT: f32 = 30.;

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

#[derive(Clone)]
enum Item {
    /// The starred models' section label.
    Favorites,
    /// A provider's group heading. `first` drops the separator above it.
    Header {
        group: super::ModelGroup,
        /// The provider whose ways (accounts or CLIProxyAPI) the heading names.
        provider: HarnessId,
        name: SharedString,
        first: bool,
    },
    Row {
        row: ModelRowData,
        group: ModelGroup,
        index: usize,
    },
}
struct Cache {
    key: ModelRowsKey,
    items: Arc<Vec<Item>>,
}
impl Item {
    fn same_position(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Favorites, Self::Favorites) => true,
            (
                Self::Header {
                    group, provider, ..
                },
                Self::Header {
                    group: other_group,
                    provider: other_provider,
                    ..
                },
            ) => group == other_group && provider == other_provider,
            (Self::Row { row, .. }, Self::Row { row: other, .. }) => row.same_choice(other),
            _ => false,
        }
    }
}
pub(super) struct MenuState {
    list: gpui::ListState,
    cache: RefCell<Option<Cache>>,
    makers: Option<(u64, bool, Vec<ModelMaker>)>,
    /// Pointer intent from a row toward the detail card: moving diagonally
    /// across other rows on the way into the card keeps the card's model.
    pub(super) hover: popover::HoverIntent<usize>,
    pub(super) card_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    pub(super) detail_corner: Option<Entity<super::model_detail::DetailCorner>>,
    pub(super) card_left: bool,
    /// The detail card's expanded option select, keyed by the list row it
    /// was opened on (Fusion's lead/sidekick pickers): hovering to another
    /// model's card closes it.
    pub(super) open_option: Option<(String, String)>,
    /// Whether `card_left` has been decided for this opening of the menu.
    /// The side is chosen once, from the menu's measured frame, so the card
    /// never jumps sides while the pointer moves between rows.
    pub(super) card_side_decided: bool,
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
    /// A fresh opening of the menu measures its frame and picks the card's
    /// side again.
    pub(super) fn reset_card_side(&mut self) {
        self.card_left = false;
        self.card_side_decided = false;
        self.frame_bounds = None;
        self.open_option = None;
    }
}
impl Default for MenuState {
    fn default() -> Self {
        Self {
            list: gpui::ListState::new(0, gpui::ListAlignment::Top, px(256.)),
            cache: RefCell::new(None),
            makers: None,
            hover: popover::HoverIntent::default(),
            card_bounds: None,
            detail_corner: None,
            card_left: false,
            card_side_decided: false,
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
                        .child(address.to_owned())
                        .into_any_element(),
                    div().child(after.to_owned()).into_any_element(),
                ]
            }
            None => vec![div().child(message.clone()).into_any_element()],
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
        let selection = self.selection(cx);
        let current = selection.harness;
        let favorites_set: std::collections::HashSet<_> = self
            .defaults
            .favorites
            .iter()
            .map(|favorite| (favorite.harness, favorite.model.as_str()))
            .collect();
        let mut providers = self.rail_descriptors(cx);
        if self.model_scope.is_none() && query.is_empty() {
            providers.sort_by_key(|p| Some(p.id) != current);
        }
        let matches = |id: &str, label: &str| {
            query.is_empty()
                || id.to_lowercase().contains(&query)
                || label.to_lowercase().contains(&query)
        };
        let mut favorites = vec![];
        let mut rows = vec![];
        for provider in providers {
            if self
                .model_scope
                .is_some_and(|scope| scope != accounts::family(provider.id))
            {
                continue;
            }
            let Some(models) = self
                .catalog(cx)
                .models
                .get(&provider.id)
                .and_then(Loadable::ready)
            else {
                continue;
            };
            let mut push = |row: ModelRowData| {
                if favorites_set.contains(&(row.harness, row.model.id.as_str())) {
                    favorites.push(row);
                } else {
                    rows.push(row);
                }
            };
            let mut ordered: Vec<_> = models
                .iter()
                .map(|model| (ModelGroup::of(provider.id, model), model))
                .collect();
            if provider.id == HarnessId::Zuse {
                ordered.sort_by_key(|(group, _)| match group {
                    ModelGroup::Maker(maker) => Some(*maker),
                    ModelGroup::Agent(_) => None,
                });
            }
            for (group, model) in ordered {
                let in_maker = self.model_maker.is_none_or(|maker| {
                    provider.id != HarnessId::Zuse || group == ModelGroup::Maker(maker)
                });
                if in_maker && matches(&model.id, &model.label) {
                    push(ModelRowData {
                        account_id: None,
                        harness: provider.id,
                        harness_name: provider.name.clone().into(),
                        model: model.clone(),
                        selected_only: false,
                        ambiguous: false,
                    });
                }
            }
            if Some(provider.id) == current
                && let Some(id) = selection
                    .model_id
                    .filter(|id| !models.iter().any(|m| m.id == *id))
            {
                let label = selection.label().unwrap_or_else(|| id.into());
                if matches(id, &label) {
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
                        },
                        selected_only: true,
                        ambiguous: false,
                    });
                }
            }
        }
        favorites.append(&mut rows);
        let mut rows = favorites;
        // Catalogs can contain repeated entries for the same model ID. Keep
        // separate IDs, but make same-named choices distinguishable below.
        let mut seen = std::collections::HashSet::new();
        rows.retain(|row| seen.insert((row.harness, row.model.id.clone())));
        mark_ambiguous(&mut rows);
        rows
    }

    /// The leading run of starred rows in [`Self::model_rows`].
    pub(super) fn favorite_row_count(&self, cx: &App) -> usize {
        self.model_rows(cx)
            .iter()
            .take_while(|row| self.defaults.is_favorite(row.harness, &row.model.id))
            .count()
    }

    fn reference_items(&self, cx: &App) -> Arc<Vec<Item>> {
        let key = self.model_rows_key(cx);
        if let Some(cache) = self
            .model_menu
            .cache
            .borrow()
            .as_ref()
            .filter(|c| c.key == key)
        {
            return cache.items.clone();
        }
        let rows = self.model_rows(cx);
        let starred = self.favorite_row_count(cx);
        let mut items = vec![];
        if starred > 0 {
            items.push(Item::Favorites);
        }
        let mut previous_group = None;
        for (index, row) in rows.iter().enumerate() {
            let group = ModelGroup::of(row.harness, &row.model);
            if index >= starred
                && (index == starred
                    || rows[index - 1].account_id != row.account_id
                    || previous_group != Some(group))
            {
                let family = accounts::family(row.harness);
                let provider = if family != row.harness && !self.ways(family, cx).is_empty() {
                    family
                } else {
                    row.harness
                };
                items.push(Item::Header {
                    group,
                    provider,
                    name: group.name(&row.harness_name),
                    first: items.is_empty(),
                });
            }
            items.push(Item::Row {
                row: row.clone(),
                group,
                index,
            });
            previous_group = Some(group);
        }
        let items = Arc::new(items);
        let mut cache = self.model_menu.cache.borrow_mut();
        let unchanged = cache.as_ref().is_some_and(|old| {
            old.items.len() == items.len()
                && old
                    .items
                    .iter()
                    .zip(items.iter())
                    .all(|(a, b)| a.same_position(b))
        });
        if !unchanged {
            let offset = self.model_menu.list.logical_scroll_top();
            let anchor = cache
                .as_ref()
                .filter(|old| {
                    old.key.query == key.query
                        && old.key.scope == key.scope
                        && old.key.account == key.account
                        && old.key.maker == key.maker
                        && old.key.cloud == key.cloud
                })
                .and_then(|old| old.items.get(offset.item_ix));
            self.model_menu.list.reset(items.len());
            if let Some(index) =
                anchor.and_then(|anchor| items.iter().position(|item| item.same_position(anchor)))
            {
                self.model_menu.list.scroll_to(gpui::ListOffset {
                    item_ix: index,
                    offset_in_item: offset.offset_in_item,
                });
            }
        }
        *cache = Some(Cache {
            key,
            items: items.clone(),
        });
        items
    }
    pub(super) fn scroll_reference_row(&self, row: usize, cx: &App) {
        let items = self.reference_items(cx);
        if let Some(index) = items
            .iter()
            .position(|i| matches!(i,Item::Row{index,..}if *index==row))
        {
            // Reveal uses measured heights. A jump (including keyboard wrap)
            // can target a row that virtualization has never measured.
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
        item: &Item,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).for_popup();
        match item {
            Item::Favorites => div()
                .h(px(HEADER_HEIGHT))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(
                    crate::icons::icon(crate::icons::DITHER_BOOKMARK)
                        .size(px(14.))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child("Favorites")
                .into_any_element(),
            Item::Header {
                group,
                provider,
                name,
                first,
            } => {
                let (path, tint) = group.icon();
                let tint = tint.unwrap_or(theme.text_muted);
                div()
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
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(
                        div()
                            .flex_none()
                            .opacity(0.8)
                            .child(crate::icons::brand_icon(path, 13., tint)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(self.way_heading(
                        *provider,
                        name.clone(),
                        cx,
                    )))
                    .into_any_element()
            }
            Item::Row { row, index, group } => {
                self.reference_row(row, *index, *group, selected == Some(*index), cx)
            }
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
        group: ModelGroup,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(test)]
        {
            self.model_menu.rows_built += 1;
        }
        let theme = Theme::of(cx).for_popup();
        let (path, tint) = group.icon();
        let tint = tint.unwrap_or(theme.text_muted);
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
        let label: SharedString = row.model.label.clone().into();
        let selector = format!("model-row-{}-{}", row.harness_name, row.model.id);
        // Favorites mix accounts under one heading; the account's short name
        // says whose copy each row is. Provider groups name it in their heading.
        let account = (self.model_account.is_none()
            && self.defaults.is_favorite(row.harness, &row.model.id))
        .then(|| self.account_tag(row, cx))
        .flatten();
        let runs_on = if self.cloud_models_active(cx) {
            self.cloud_model_runs_on(row.harness, row.account_id.as_deref())
        } else {
            zuse_viewport::model_runs_on::harness(&String::from(row.harness), &row.model.id, None)
        };
        let runs_on = runs_on.map(|runs_on| {
            ui::runs_on_badge(
                ("model-runs-on", index),
                gpui::svg()
                    .path(SharedString::from(format!("icons/{}.svg", runs_on.glyph)))
                    .text_color(theme.text_muted),
                runs_on.tooltip,
            )
        });
        let item = div()
            .id(("model-row", index))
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
            .text_size(crate::typography::text_xs())
            .text_color(theme.text)
            .when(selected, |el| {
                el.bg(theme.accent.opacity(if highlighted { 0.14 } else { 0.10 }))
            })
            .when(!selected && highlighted, |el| {
                el.bg(theme.muted_fill().opacity(0.6))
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
            .child(crate::icons::brand_icon(path, 15., tint))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .max_w_full()
                            .truncate()
                            .font_weight(gpui::FontWeight::MEDIUM)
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
                                .child(account),
                        )
                    })
                    .when(super::is_billed_by_zuse(&row.model.id), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(theme.accent.opacity(0.14))
                                .text_size(px(10.))
                                .text_color(theme.accent)
                                .child("Credits"),
                        )
                    }),
            )
            .when_some(runs_on, |el, badge| el.child(badge))
            .when(is_default, |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_color(theme.text_muted)
                        .child("Default"),
                )
            })
            .when(selected, |el| el.child(model_check(&theme)));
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
        if !self
            .rail_descriptors(cx)
            .iter()
            .any(|p| accounts::family(p.id) == scope)
        {
            self.model_scope = None;
            self.model_account = None;
            self.model_rail = ModelRail::All;
            self.model_menu.hover.reset();
            self.active = self.selected_model_index(cx);
            self.reset_reference_scroll();
            if self.active > 0 {
                self.scroll_reference_row(self.active, cx);
            }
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
            self.reset_reference_scroll();
            if self.active > 0 {
                self.scroll_reference_row(self.active, cx);
            }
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
        let scope = scope.map(accounts::family);
        self.model_scope = scope;
        self.model_account = account.filter(|_| scope.is_some());
        self.model_maker = None;
        self.model_rail = if scope.is_none() {
            ModelRail::All
        } else {
            ModelRail::Harness
        };
        if let Some(provider) = scope {
            self.ensure_models(provider, false, cx);
            if self.current_way(provider, cx) == Some(accounts::Way::Proxy) {
                self.ensure_models(HarnessId::ClaudeProxy, false, cx);
            }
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

    /// The makers of the models the Zuse agent offers, in picker order.
    fn zuse_makers(&mut self, cx: &App) -> Vec<ModelMaker> {
        let cloud = self.cloud_models_active(cx);
        if let Some((rev, is_cloud, makers)) = &self.model_menu.makers
            && (*rev, *is_cloud) == (self.catalog_rev, cloud)
        {
            return makers.clone();
        }
        let mut makers: Vec<ModelMaker> = self
            .catalog(cx)
            .models
            .get(&HarnessId::Zuse)
            .and_then(Loadable::ready)
            .into_iter()
            .flatten()
            .map(|model| ModelMaker::of(&model.id, &model.label))
            .collect();
        makers.sort();
        makers.dedup();
        self.model_menu.makers = Some((self.catalog_rev, cloud, makers.clone()));
        makers
    }

    /// A maker's rail tab narrows the Zuse agent's models to that maker;
    /// clicking the highlighted tab again returns to every model.
    fn pick_maker_tab(&mut self, maker: ModelMaker, cx: &mut Context<Self>) {
        if self.model_scope == Some(HarnessId::Zuse) && self.model_maker == Some(maker) {
            self.scope_model_menu(None, cx);
            return;
        }
        self.scope_model_menu(Some(HarnessId::Zuse), cx);
        self.model_maker = Some(maker);
        self.active = self.selected_model_index(cx);
        self.reset_reference_scroll();
        if self.active > 0 {
            self.scroll_reference_row(self.active, cx);
        }
        cx.notify();
    }

    /// The device whose Settings → Providers holds this picker's proxy.
    fn proxy_device(&self, cx: &App) -> Option<String> {
        self.space_target(cx)
            .or_else(|| self.state.read(cx).local_device_id.clone())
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
        let glyph = crate::icons::brand_icon(path, 16., tint.unwrap_or(theme.text_muted));
        ui::provider_tab(
            ("maker-tab", index),
            label.clone(),
            active,
            false,
            Some(glyph.into_any_element()),
        )
        .debug_selector(move || selector)
        .cursor_pointer()
        .tip(label)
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The shared provider tab: "All" as text, providers as their marks.
        let selector = format!("model-tab {label}");
        let key_way = way.clone();
        ui::provider_tab(id, label.clone(), active, false, glyph)
            .debug_selector(move || selector)
            .cursor_pointer()
            .tip(label)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.pick_rail_tab(scope, key_way.clone(), cx);
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.pick_rail_tab(scope, way.clone(), cx)))
            .into_any_element()
    }

    /// A rail click. A provider tab narrows the list to that provider; an
    /// account's tab narrows it to the provider as that account runs it.
    /// Clicking the highlighted tab again returns to every model.
    fn pick_rail_tab(
        &mut self,
        scope: Option<HarnessId>,
        way: Option<accounts::Way>,
        cx: &mut Context<Self>,
    ) {
        let (Some(family), Some(way)) = (scope, way) else {
            self.toggle_model_scope(scope, cx);
            return;
        };
        if self.model_scope == Some(family) && self.current_way(family, cx) == Some(way.clone()) {
            self.scope_model_menu(None, cx);
        } else {
            self.show_way(family, way, cx);
            self.scope_model_menu(Some(family), cx);
        }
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
        let empty = items.is_empty();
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
            self.model_scope
                .is_none_or(|scope| scope == accounts::family(p.id))
                && matches!(
                    self.catalog(cx).models.get(&p.id),
                    None | Some(Loadable::Loading | Loadable::Idle)
                )
        });
        self.compact_motion.frame_height = MENU_HEIGHT.min(self.menu_geometry().height);
        // A narrowed list always keeps its way back to every model, and a
        // provider with several accounts needs the rail to switch between them.
        let several_ways = providers
            .iter()
            .any(|p| !self.ways(accounts::family(p.id), cx).is_empty());
        let makers = if providers.iter().any(|p| p.id == HarnessId::Zuse) {
            self.zuse_makers(cx)
        } else {
            Vec::new()
        };
        let maker_tabs = makers.len() > 1;
        let rail =
            (providers.len() > 1 || self.model_scope.is_some() || several_ways || maker_tabs).then(
                || {
                    let mut rail = div()
                        .id("model-provider-rail")
                        .overflow_y_scroll()
                        .w(px(RAIL_WIDTH))
                        .flex_none()
                        // Full height beside the search and the list, on a faint
                        // wash of its own.
                        .p(px(6.))
                        .border_r_1()
                        .border_color(theme.border.opacity(0.5))
                        .bg(theme.muted_fill().opacity(0.2))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.))
                        .child(self.rail_tab(
                            "model-tab-all",
                            "All models".into(),
                            self.model_scope.is_none(),
                            None,
                            None,
                            None,
                            cx,
                        ));
                    // One tab per provider, and one per account where a provider
                    // has several (its saved accounts, CLIProxyAPI): the provider's
                    // mark with the account's initial on a colored badge.
                    let claude = providers.iter().any(|p| p.id == HarnessId::ClaudeCode);
                    for (index, p) in providers.iter().enumerate() {
                        // The Zuse agent is not a choice users make: its models are
                        // offered under their makers' marks.
                        if p.id == HarnessId::Zuse {
                            for (n, maker) in makers.iter().copied().enumerate() {
                                rail = rail.child(self.maker_tab(n, maker, &theme, cx));
                            }
                            continue;
                        }
                        if p.id == HarnessId::ClaudeProxy && claude {
                            continue;
                        }
                        let family = accounts::family(p.id);
                        let name: SharedString = if family == p.id {
                            p.name.clone().into()
                        } else {
                            "Claude Code".into()
                        };
                        let ways = self.ways(family, cx);
                        if ways.is_empty() {
                            let (path, tint) = picker_brand(p.id, theme.text_muted);
                            rail = rail.child(self.rail_tab(
                                ("harness-tab", index),
                                name,
                                self.model_scope == Some(family),
                                Some(crate::icons::brand_icon(path, 16., tint).into_any_element()),
                                Some(family),
                                None,
                                cx,
                            ));
                            continue;
                        }
                        let current = self.current_way(family, cx);
                        let initials = way_initials(&ways);
                        let mut tint_index = 0;
                        for (n, (choice, initial)) in ways.into_iter().zip(initials).enumerate() {
                            let proxy = choice.way == accounts::Way::Proxy;
                            let (path, tint) = if proxy {
                                picker_brand(HarnessId::ClaudeProxy, theme.text_muted)
                            } else {
                                picker_brand(family, theme.text_muted)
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
                            rail = rail.child(self.rail_tab(
                                ("way-tab", index * 16 + n),
                                format!("{name} · {}", choice.label).into(),
                                self.model_scope == Some(family)
                                    && current.as_ref() == Some(&choice.way),
                                Some(way_mark(mark, initial, color, &theme)),
                                Some(family),
                                Some(choice.way),
                                cx,
                            ));
                        }
                    }
                    rail
                },
            );
        let selected = self.selected_model(cx);
        let list = gpui::list(
            self.model_menu.list.clone(),
            cx.processor(move |this, index, _, cx| {
                this.reference_item(&items[index], selected, cx)
            }),
        )
        .size_full();
        // A bordered field at the top of the list column, over a hairline.
        let search = div()
            .flex_none()
            .p(px(SEARCH_INSET))
            .border_b_1()
            .border_color(theme.border.opacity(0.5))
            .child(
                div()
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(px(MODEL_ROW_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        crate::icons::icon(crate::icons::MAGNIFER)
                            .size(px(14.))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            );
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(search)
            .when_some(error, |body, message| {
                body.child(self.retry_row(
                    "model-menu-retry",
                    &message,
                    PickerKind::HarnessModel,
                    &theme,
                    window,
                    cx,
                ))
            })
            .children(proxy_down)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(SEARCH_INSET - 4.))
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
                                .child(if loading {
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
        // The card opens on the right when it fits, else on the left. The
        // side is decided once per opening, from this opening's frame; until
        // the frame is measured (the first frame) the card waits.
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
            .then(|| self.render_model_detail(cx))
            .flatten();
        if card.is_none() {
            self.model_menu.card_bounds = None;
        }
        let card = card.map(|card| {
            popover::nested_menu_with_gutter(
                "model-detail",
                card,
                self.model_menu.card_left,
                CARD_WINDOW_GUTTER,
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
            .when(!self.model_menu.card_side_decided, |content| {
                content.child(
                    gpui::canvas(
                        move |bounds, _, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                if this.model_menu.frame_bounds.is_none() {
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
            })
            .children(card)
            .into_any_element();
        self.popover_frame_flush(MENU_WIDTH, content, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                super::super::tests::bare_model(
                    &format!("managed/gpt-{index}"),
                    &format!("GPT {index}"),
                )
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
            .debug_bounds("model-row-Zuse-managed/gpt-3")
            .expect("visible model");
        picker.update(cx, |picker, _| picker.model_menu.rows_built = 0);
        cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
        picker.read_with(cx, |picker, cx| {
            assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/gpt-3");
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
            refreshed.insert(
                0,
                super::super::tests::bare_model("managed/gpt-new", "GPT new"),
            );
            picker.apply_model_catalog(HarnessId::Zuse, Loadable::Ready(refreshed), cx);
            assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/gpt-3");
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
                super::super::tests::bare_model(
                    &format!("managed/gpt-{index}"),
                    &format!("GPT {index}"),
                )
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
        for query in ["gpt", "GPT", " GPT ", ""] {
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
                assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/gpt-0");
            });
        }
        picker.update(cx, |picker, cx| {
            picker.activate_model_row(cx);
            assert_eq!(picker.selection(cx).model_id, Some("managed/gpt-0"));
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
                super::super::tests::bare_model(
                    &format!("managed/gpt-{index}"),
                    &format!("GPT {index}"),
                )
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
                assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/gpt-299");
            })
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-row-Zuse-managed/gpt-299").is_some(),
            "keyboard target must be rendered"
        );
        picker.update(cx, |picker, cx| {
            picker.pick_model("managed/gpt-299".into(), cx);
            assert_eq!(picker.selection(cx).model_id, Some("managed/gpt-299"));
            picker.scope_model_menu(Some(HarnessId::Zuse), cx);
            assert_eq!(picker.active, 299);
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-row-Zuse-managed/gpt-299").is_some(),
            "tab switch must reveal the active model"
        );
        picker.update(cx, |picker, cx| {
            let mut refreshed = models.clone();
            refreshed.rotate_right(1);
            picker.apply_model_catalog(HarnessId::Zuse, Loadable::Ready(refreshed), cx);
            assert_eq!(picker.active, 0);
            assert_eq!(picker.detail_row(cx).unwrap().model.id, "managed/gpt-299");
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-row-Zuse-managed/gpt-299").is_some(),
            "catalog reorder must reveal the keyboard target"
        );
        picker.update(cx, |picker, cx| {
            picker.activate_model_row(cx);
            assert_eq!(picker.selection(cx).model_id, Some("managed/gpt-299"));
            picker.apply_model_catalog(HarnessId::Zuse, Loadable::Ready(models), cx);
        });
        cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open_model_menu(window, cx)));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("model-row-Zuse-managed/gpt-299").is_some(),
            "opening must reveal the selected model"
        );
    }
}
