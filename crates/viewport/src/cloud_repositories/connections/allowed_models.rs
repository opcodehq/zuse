//! The workspace policy's "Allowed models" picker: the repository picker's
//! centred palette, with a checkbox per model grouped by who runs it.
use super::super::repository_palette::look;
use super::*;
use std::collections::BTreeSet;

const WIDTH: f32 = 520.;

/// One row the arrow keys can reach, kept by identity so a catalog arriving
/// while the picker is open never moves the highlight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Every,
    /// A provider's heading, by provider id.
    Group(String),
    Model(String),
}

/// How much of a provider is allowed, as its heading's checkbox shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Off,
    Partial,
    On,
}

impl Mark {
    fn of(allowed: usize, total: usize) -> Self {
        match allowed {
            0 => Self::Off,
            n if n == total => Self::On,
            _ => Self::Partial,
        }
    }
}

/// The groups `query` leaves, by provider, model name or id. Saved ids the
/// catalog no longer lists follow under "Other", so they stay removable.
fn shown_groups(catalog: &[ModelGroup], allowed: &[String], query: &str) -> Vec<ModelGroup> {
    let query = query.trim().to_lowercase();
    let listed = |id: &String| {
        catalog
            .iter()
            .any(|g| g.models.iter().any(|(model, _)| model == id))
    };
    let other = ModelGroup {
        provider: String::new(),
        name: "Other".into(),
        models: allowed
            .iter()
            .filter(|id| !listed(id))
            .map(|id| (id.clone(), id.clone()))
            .collect(),
    };
    catalog
        .iter()
        .chain(std::iter::once(&other))
        .filter_map(|group| {
            let whole = group.name.to_lowercase().contains(&query);
            let models: Vec<_> = group
                .models
                .iter()
                .filter(|(id, label)| {
                    whole
                        || id.to_lowercase().contains(&query)
                        || label.to_lowercase().contains(&query)
                })
                .cloned()
                .collect();
            (!models.is_empty()).then(|| ModelGroup {
                models,
                ..group.clone()
            })
        })
        .collect()
}

/// Every row in list order. The list draws exactly one element per item, so
/// an item's index is also its scroll position.
fn items(groups: &[ModelGroup], searching: bool) -> Vec<Item> {
    let mut items = Vec::new();
    if !searching {
        items.push(Item::Every);
    }
    for group in groups {
        items.push(Item::Group(group.provider.clone()));
        items.extend(group.models.iter().map(|(id, _)| Item::Model(id.clone())));
    }
    items
}

/// The highlighted row: the last one chosen while it is still listed, else
/// "Every model", else the first model the search found.
fn highlighted(items: &[Item], active: Option<&Item>) -> Option<Item> {
    active
        .filter(|active| items.contains(active))
        .or_else(|| items.iter().find(|item| !matches!(item, Item::Group(_))))
        .cloned()
}

/// Checks all of `ids`, or unchecks them when every one already is.
fn toggle_all(allowed: &mut Vec<String>, ids: &[String]) {
    if ids.iter().all(|id| allowed.contains(id)) {
        allowed.retain(|id| !ids.contains(id));
    } else {
        for id in ids {
            if !allowed.contains(id) {
                allowed.push(id.clone());
            }
        }
    }
}

/// "All models allowed", or "3 of 14 allowed".
fn footer_summary(catalog: &[ModelGroup], allowed: &[String]) -> String {
    if allowed.is_empty() {
        return "All models allowed".into();
    }
    let known: BTreeSet<&String> = catalog
        .iter()
        .flat_map(|g| g.models.iter().map(|(id, _)| id))
        .chain(allowed)
        .collect();
    format!("{} of {} allowed", allowed.len(), known.len())
}

/// Details beside a name: model ids and what a heading's click does.
fn faint() -> Hsla {
    look::muted().opacity(0.65)
}

/// A model's box. While every model is allowed each shows a quiet check,
/// since nothing was picked one by one.
fn checkbox(on: bool, every: bool) -> Div {
    let (border, fill, check) = if on {
        (kit::accent(), kit::accent(), kit::on_accent())
    } else {
        (
            look::muted().opacity(0.55),
            transparent_black(),
            look::muted(),
        )
    };
    div()
        .flex_none()
        .size(px(16.))
        .rounded(px(5.))
        .border_1()
        .border_color(if every { transparent_black() } else { border })
        .bg(fill)
        .flex()
        .items_center()
        .justify_center()
        .when(on || every, |v| {
            v.child(icon("check").size(px(11.)).text_color(check))
        })
}

/// A provider's own mark, in its colours where the app has them.
fn provider_mark(provider: &str) -> AnyElement {
    let agent = match provider {
        "claude-code" => AgentId::Claude,
        "codex" => AgentId::Codex,
        "grok" => AgentId::Grok,
        "antigravity" => AgentId::Antigravity,
        "zuse" => {
            return icon("zuse-logo")
                .size(px(14.))
                .text_color(palette::rgb(TEXT))
                .into_any_element();
        }
        _ => {
            return icon(crate::shell::provider_icon(provider))
                .size(px(14.))
                .text_color(look::muted())
                .into_any_element();
        }
    };
    super::super::agents::agent_mark(agent)
}

impl RepositoryPanel {
    /// Adds or removes one model from the draft; the picker stays open.
    pub(super) fn toggle_allowed_model(&mut self, id: &str, cx: &mut Context<Self>) {
        self.connections.every_model = false;
        toggle_all(&mut self.connections.allowed, &[id.to_owned()]);
        cx.notify();
    }

    fn close_model_menu(&mut self, cx: &mut Context<Self>) {
        self.connections.model_menu = false;
        cx.notify();
    }

    fn set_model_menu(&mut self, open: bool, cx: &mut Context<Self>) {
        if open && (self.connections.catalog_stale || self.connections.catalog_error.is_some()) {
            self.connections.catalog_error = None;
            self.load_model_catalog(cx);
        }
        self.connections.model_menu = open;
        self.connections.model_active = None;
        self.connections.model_scroll.scroll_to_item(0);
        self.connections.model_search.update(cx, |input, cx| {
            input.set_value(String::new(), cx);
            if open {
                input.focus(cx);
            }
        });
        cx.notify();
    }

    /// What the search leaves, and its rows.
    fn model_rows(&self, cx: &App) -> (Vec<ModelGroup>, Vec<Item>) {
        let connections = &self.connections;
        let query = connections.model_search.read(cx).value(cx);
        let groups = shown_groups(&connections.catalog, &connections.allowed, &query);
        let items = items(&groups, !query.trim().is_empty());
        (groups, items)
    }

    /// Runs one row. A heading covers the models the search left under it.
    fn choose_model_item(&mut self, item: &Item, cx: &mut Context<Self>) {
        match item {
            Item::Every => {
                self.connections.every_model = true;
                self.connections.allowed.clear();
            }
            Item::Group(provider) => {
                let (groups, _) = self.model_rows(cx);
                let ids: Vec<String> = groups
                    .iter()
                    .filter(|g| g.provider == *provider)
                    .flat_map(|g| g.models.iter().map(|(id, _)| id.clone()))
                    .collect();
                self.connections.every_model = false;
                toggle_all(&mut self.connections.allowed, &ids);
            }
            Item::Model(id) => self.toggle_allowed_model(id, cx),
        }
        self.connections.model_active = Some(item.clone());
        cx.notify();
    }

    /// Up and Down wrap through the rows.
    fn move_model_highlight(&mut self, down: bool, cx: &mut Context<Self>) {
        let (_, items) = self.model_rows(cx);
        let Some(active) = highlighted(&items, self.connections.model_active.as_ref()) else {
            return;
        };
        let at = items.iter().position(|i| *i == active).unwrap_or(0);
        let next = if down {
            (at + 1) % items.len()
        } else {
            (at + items.len() - 1) % items.len()
        };
        self.connections.model_active = Some(items[next].clone());
        self.connections.model_scroll.scroll_to_item(next);
        cx.notify();
    }

    /// "Allowed models": a picker of the models cloud chats can run, its
    /// trigger summing up the choice. Nothing chosen allows every model.
    pub(super) fn allowed_models_row(&self, cx: &mut Context<Self>) -> Div {
        let connections = &self.connections;
        let open = connections.model_menu;
        let trigger = kit::select_trigger(
            "cloud-policy-models",
            if connections.no_models() {
                "Choose models".into()
            } else {
                allowed_summary(&connections.catalog, &connections.allowed)
            },
            open,
        )
        .w(px(240.))
        .on_click(cx.listener(|this, _, _, cx| this.set_model_menu(true, cx)));
        s::row(false)
            .flex_nowrap()
            .items_center()
            .child(div().flex_1().min_w_0().child(kit::title_with_tip(
                "Allowed models",
                "Applies to every connection, subscriptions included. Every model stays allowed until you pick some.",
            )))
            .child(trigger)
    }

    /// A row's shared frame: its highlight, pointer and click.
    fn model_item(
        &self,
        item: Item,
        active: Option<&Item>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = match &item {
            Item::Every => "cloud-policy-model-every".to_owned(),
            Item::Group(provider) => format!("cloud-policy-models-of-{provider}"),
            Item::Model(id) => format!("cloud-policy-model-{id}"),
        };
        let hover = item.clone();
        look::row(SharedString::from(id), active == Some(&item))
            .cursor_pointer()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.connections.model_active.as_ref() != Some(&hover) {
                    this.connections.model_active = Some(hover.clone());
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.choose_model_item(&item, cx)))
    }

    /// The open picker over a quieted window.
    pub(in crate::cloud_repositories) fn allowed_models_palette(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let connections = &self.connections;
        if !connections.model_menu {
            return None;
        }
        let viewport = window.viewport_size();
        let allowed = &connections.allowed;
        let every = connections.every_model;
        let (groups, items) = self.model_rows(cx);
        let active = highlighted(&items, connections.model_active.as_ref());
        let active = active.as_ref();
        let searching = !matches!(items.first(), Some(Item::Every));

        // One child per item, so the highlight scrolls into view by index.
        let mut list = column()
            .id("cloud-policy-models-list")
            .min_h_0()
            .max_h(px(look::list_max(viewport)))
            .overflow_y_scroll()
            .track_scroll(&connections.model_scroll)
            .p(px(8.));
        if !searching {
            list = list.child(
                self.model_item(Item::Every, active, cx)
                    .role(Role::CheckBox)
                    .aria_label("Every model")
                    .aria_toggled(if every { Toggled::True } else { Toggled::False })
                    .child(checkbox(every, false))
                    .child(div().flex_1().child("Every model"))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(faint())
                            .child("New models included"),
                    ),
            );
        }
        for group in &groups {
            let total = group.models.len();
            let on = group
                .models
                .iter()
                .filter(|(id, _)| allowed.contains(id))
                .count();
            let mark = Mark::of(on, total);
            let item = Item::Group(group.provider.clone());
            let highlighted = active == Some(&item);
            let heading = self
                .model_item(item, active, cx)
                .h(px(28.))
                .text_size(px(12.))
                .text_color(look::muted())
                .role(Role::CheckBox)
                .aria_label(SharedString::from(format!("All {} models", group.name)))
                .aria_toggled(match mark {
                    Mark::Off => Toggled::False,
                    Mark::Partial => Toggled::Mixed,
                    Mark::On => Toggled::True,
                })
                .child(
                    div()
                        .flex_none()
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(provider_mark(&group.provider)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(group.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(if highlighted {
                            palette::rgb(TEXT).into()
                        } else {
                            faint()
                        })
                        .child(if mark == Mark::On {
                            "Clear"
                        } else {
                            "Select all"
                        }),
                );
            list = list.child(div().flex_none().pt(px(10.)).child(heading));
            for (id, label) in &group.models {
                let on = allowed.contains(id);
                list = list.child(
                    self.model_item(Item::Model(id.clone()), active, cx)
                        .h(px(32.))
                        .role(Role::CheckBox)
                        .aria_label(SharedString::from(label.clone()))
                        .aria_toggled(if on || every {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .child(checkbox(on, every))
                        .child(div().flex_none().child(label.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .justify_end()
                                .text_size(px(12.))
                                .text_color(faint())
                                .when(label != id, |v| {
                                    v.child(div().min_w_0().truncate().child(id.clone()))
                                }),
                        ),
                );
            }
        }
        if let Some(error) = connections.catalog_error.clone() {
            list = list.child(
                row()
                    .px(px(8.))
                    .py(px(10.))
                    .gap(px(8.))
                    .items_center()
                    .child(div().flex_1().min_w_0().child(s::description_text(format!(
                        "Couldn’t load models. {error}"
                    ))))
                    .child(
                        kit::quiet_button("cloud-policy-models-retry", "Retry").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.connections.catalog_error = None;
                                this.load_model_catalog(cx);
                                cx.notify();
                            }),
                        ),
                    ),
            );
        } else if groups.is_empty() {
            list = list.child(
                div()
                    .py(px(20.))
                    .flex()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(look::muted())
                    .child(if searching {
                        "No matches"
                    } else {
                        "Models appear once a coding agent is connected."
                    }),
            );
        }

        let footer = row()
            .flex_none()
            .h(px(46.))
            .pl(px(16.))
            .pr(px(10.))
            .gap(px(14.))
            .border_t_1()
            .border_color(look::border())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(look::muted())
                    .child(if connections.no_models() {
                        "Choose at least one model".into()
                    } else {
                        footer_summary(&connections.catalog, allowed)
                    }),
            )
            .child(look::hint(
                icon("return").size(px(12.)).text_color(look::muted()),
                "Toggle",
            ))
            .child(
                kit::primary_button("cloud-policy-models-done", "Done", true)
                    .on_click(cx.listener(|this, _, _, cx| this.close_model_menu(cx))),
            );

        let card = look::card("cloud-policy-models-menu", WIDTH, viewport)
            .aria_label("Allowed models")
            .capture_action(cx.listener(|this, _: &gpui_base::input::MoveUp, _, cx| {
                this.move_model_highlight(false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &gpui_base::input::MoveDown, _, cx| {
                this.move_model_highlight(true, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &gpui_base::input::Enter, _, cx| {
                let (_, items) = this.model_rows(cx);
                if let Some(item) = highlighted(&items, this.connections.model_active.as_ref()) {
                    this.choose_model_item(&item, cx);
                }
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &gpui_base::input::Escape, _, cx| {
                this.close_model_menu(cx);
                cx.stop_propagation();
            }))
            .child(look::header(connections.model_search.clone()))
            .child(look::results(list))
            .child(footer);
        Some(look::overlay(
            look::scrim("cloud-policy-models-scrim", viewport)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_model_menu(cx)),
                )
                .child(card),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Item, Mark, ModelGroup, footer_summary, highlighted, items, shown_groups, toggle_all,
    };

    fn catalog() -> Vec<ModelGroup> {
        let group = |provider: &str, name: &str, models: &[(&str, &str)]| ModelGroup {
            provider: provider.into(),
            name: name.into(),
            models: models
                .iter()
                .map(|(id, label)| ((*id).into(), (*label).into()))
                .collect(),
        };
        vec![
            group(
                "claude-code",
                "Claude Code",
                &[("claude-opus-5", "Opus 5"), ("claude-sonnet-5", "Sonnet 5")],
            ),
            group("codex", "Codex", &[("gpt-5.5", "GPT-5.5")]),
        ]
    }

    #[test]
    fn search_finds_names_ids_and_whole_providers() {
        let catalog = catalog();
        let found = |query: &str| items(&shown_groups(&catalog, &[], query), true);
        assert_eq!(
            found("opus"),
            [
                Item::Group("claude-code".into()),
                Item::Model("claude-opus-5".into())
            ]
        );
        assert_eq!(
            found(" CODEX "),
            [Item::Group("codex".into()), Item::Model("gpt-5.5".into())]
        );
        assert!(found("llama").is_empty());
        // Enter after a search lands on the model, not its heading.
        assert_eq!(
            highlighted(&found("opus"), Some(&Item::Every)),
            Some(Item::Model("claude-opus-5".into()))
        );
    }

    #[test]
    fn saved_models_the_catalog_dropped_stay_removable() {
        let mut allowed = vec!["retired".to_owned()];
        let groups = shown_groups(&catalog(), &allowed, "");
        assert_eq!(groups.last().unwrap().name, "Other");
        assert_eq!(footer_summary(&catalog(), &allowed), "1 of 4 allowed");
        toggle_all(&mut allowed, &["retired".into()]);
        assert_eq!(shown_groups(&catalog(), &allowed, "").len(), 2);
        assert_eq!(footer_summary(&catalog(), &allowed), "All models allowed");
    }

    #[test]
    fn a_heading_completes_its_group_before_it_clears_it() {
        let ids = ["claude-opus-5".to_owned(), "claude-sonnet-5".to_owned()];
        let mut allowed = vec!["gpt-5.5".to_owned(), ids[1].clone()];
        toggle_all(&mut allowed, &ids);
        assert_eq!(allowed, ["gpt-5.5", "claude-sonnet-5", "claude-opus-5"]);
        toggle_all(&mut allowed, &ids);
        assert_eq!(allowed, ["gpt-5.5"]);
        assert_eq!(Mark::of(1, 2), Mark::Partial);
        assert_eq!(Mark::of(2, 2), Mark::On);
    }
}
