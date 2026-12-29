//! Settings that live on a computer (its providers and agent updates,
//! accounts, plugins and archived chats) name the computer they edit. With
//! more than one computer, one "Settings for" selector at the end of each
//! such page's title line chooses it for all of them. It starts on the computer of the
//! chat in front when that one is connected (else this computer) each time
//! Settings opens. "All
//! computers" is an explicit edit of every connected computer, while offline
//! ones keep their values; a control whose value differs between them shows
//! "Mixed". Pages whose values cannot be shared (sign-ins, plugin
//! connections, archived chats) ask for one computer instead. A picked
//! computer that is offline says so and is never swapped for another. App
//! preferences stay on this device and show no scope.
use super::*;
use crate::computers::LOCAL;

/// Which computer a computer's settings page edits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum SettingsTarget {
    /// One computer, by key ([`LOCAL`] for this one).
    One(String),
    /// Every connected computer.
    All,
    #[default]
    This,
}

/// Where Settings starts: the computer of the chat in front, else this one.
pub(super) fn default_target(front: Option<&str>) -> SettingsTarget {
    match front {
        Some(key) if key != LOCAL => SettingsTarget::One(key.to_owned()),
        _ => SettingsTarget::This,
    }
}

/// What a computer settings page shows for the selected scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    /// The page of this computer, with edits also sent to these others.
    Edit { shown: String, also: Vec<String> },
    /// The picked computer is offline: say so, edit nothing.
    Offline(String),
    /// "All computers" on a page edited one computer at a time.
    PickOne,
}

/// The scope a page with `bulk` editing (or not) shows for `target`.
pub(super) fn scope(target: &SettingsTarget, computers: &[SettingsComputer], bulk: bool) -> Scope {
    if *target == SettingsTarget::All && !bulk {
        return Scope::PickOne;
    }
    if let Some(key) = target.key()
        && let Some(computer) = computers.iter().find(|computer| computer.key == key)
        && !computer.online
        && computers.len() > 1
    {
        return Scope::Offline(computer.label.clone());
    }
    let (shown, also) = edits(target, computers);
    Scope::Edit { shown, also }
}

impl SettingsTarget {
    fn key(&self) -> Option<&str> {
        match self {
            Self::This => Some(LOCAL),
            Self::One(key) => Some(key),
            Self::All => None,
        }
    }
}

/// A computer as the picker lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SettingsComputer {
    pub key: String,
    pub label: String,
    pub online: bool,
}

/// The picker's options: each computer (this one first), then "All
/// computers" when the page can edit several at once (`all`) and more than
/// one is connected. Empty with one computer.
pub(super) fn options(
    computers: &[SettingsComputer],
    all: bool,
) -> Vec<(SettingsTarget, String, bool)> {
    if computers.len() < 2 {
        return Vec::new();
    }
    let mut options: Vec<_> = computers
        .iter()
        .map(|computer| {
            let target = if computer.key == LOCAL {
                SettingsTarget::This
            } else {
                SettingsTarget::One(computer.key.clone())
            };
            (target, computer.label.clone(), computer.online)
        })
        .collect();
    if all && computers.iter().filter(|computer| computer.online).count() > 1 {
        options.push((SettingsTarget::All, "All computers".into(), true));
    }
    options
}

/// Whether a computer settings page can send one edit to several computers.
pub(super) fn bulk_edits(section: SettingsSection) -> bool {
    section == SettingsSection::Harnesses
}

/// The computer whose page shows, and the others an edit also goes to.
/// "All computers" shows the first connected one (this computer when it
/// is) and sends each edit to the rest of the connected ones; a computer
/// that is offline gets nothing and keeps its values. A computer that is
/// gone falls back to this one.
pub(super) fn edits(
    target: &SettingsTarget,
    computers: &[SettingsComputer],
) -> (String, Vec<String>) {
    match target.key() {
        Some(key) if computers.iter().any(|computer| computer.key == key) => {
            (key.to_owned(), Vec::new())
        }
        Some(_) => (LOCAL.to_owned(), Vec::new()),
        None => {
            let mut connected = computers
                .iter()
                .filter(|computer| computer.online)
                .map(|computer| computer.key.clone());
            let shown = connected.next().unwrap_or_else(|| LOCAL.to_owned());
            (shown, connected.collect())
        }
    }
}

impl Shell {
    /// Settings sections whose values live on a computer.
    pub(super) fn settings_live_on_computer(section: SettingsSection) -> bool {
        matches!(
            section,
            SettingsSection::Harnesses
                | SettingsSection::Plugins
                | SettingsSection::Agents
                | SettingsSection::Archived
                | SettingsSection::Storage
                | SettingsSection::Diagnostics
        )
    }

    /// Settings open on the computer of the chat in front while it is
    /// connected, else on this computer (an offline one stays pickable).
    pub(super) fn reset_settings_target(&mut self, cx: &App) {
        let front = self
            .computers
            .position(&self.front_key(cx))
            .map(|index| &self.computers.remote()[index])
            .filter(|remote| remote.health(cx) == crate::computers::Health::Connected)
            .map(|remote| remote.key.clone());
        self.settings_target = default_target(front.as_deref());
    }

    /// What `section` shows for the selected scope.
    pub(super) fn settings_scope(&self, section: SettingsSection, cx: &App) -> Scope {
        scope(
            &self.settings_target,
            &self.settings_computers(cx),
            bulk_edits(section),
        )
    }

    /// In place of a computer page that cannot show: its computer is offline,
    /// or "All computers" is picked for a page edited one at a time.
    pub(super) fn render_settings_scope_note(
        &mut self,
        section: SettingsSection,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_settings_surface();
        let (title, body) = match self.settings_scope(section, cx) {
            Scope::Edit { .. } => return None,
            Scope::Offline(label) => (
                format!("{label} is offline"),
                "Its settings show here when it is back. Nothing changes on it meanwhile."
                    .to_owned(),
            ),
            Scope::PickOne => (
                "Pick one computer".to_owned(),
                "These settings are kept on each computer separately. Choose one beside the title."
                    .to_owned(),
            ),
        };
        // The page keeps its title line, selector included, so another
        // computer is one click away.
        let picker = self.render_settings_computer_picker(section, cx);
        Some(
            div()
                .id("settings-scope-note")
                .debug_selector(|| "settings-scope-note".into())
                .size_full()
                .flex()
                .flex_col()
                .child(
                    settings::widgets::settings_page_column(window)
                        .flex_none()
                        .pb(px(0.))
                        .child(settings::widgets::section_title_full(
                            &theme,
                            section.label(),
                            None,
                            "",
                            None,
                            picker,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(crate::typography::text_sm())
                                .text_color(theme.text)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(body),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Every computer, this one first, for the settings picker.
    pub(super) fn settings_computers(&self, cx: &App) -> Vec<SettingsComputer> {
        self.computers
            .iter()
            .filter(|computer| !computer.removed)
            .map(|computer| {
                let state = computer.client.read(cx);
                let label = if computer.key == LOCAL {
                    "This computer".to_owned()
                } else {
                    state
                        .local_device_id
                        .as_deref()
                        .and_then(|device| state.device_name(device))
                        .unwrap_or(&computer.label)
                        .to_owned()
                };
                SettingsComputer {
                    key: computer.key.clone(),
                    label,
                    online: computer.health(cx) == crate::computers::Health::Connected,
                }
            })
            .collect()
    }

    pub(super) fn computer_state(&self, key: &str) -> Option<Entity<AppState>> {
        self.computers
            .iter()
            .find(|computer| computer.key == key)
            .map(|computer| computer.client.clone())
    }

    /// The state a computer settings page reads, and the states its edits
    /// also go to.
    pub(super) fn settings_states(&self, cx: &App) -> (String, Vec<Entity<AppState>>) {
        let computers = self.settings_computers(cx);
        let (shown, also) = edits(&self.settings_target, &computers);
        let also = also
            .iter()
            .filter_map(|key| self.computer_state(key))
            .collect();
        (shown, also)
    }

    /// The Providers page for the picked computer.
    pub(super) fn computer_harnesses_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (shown, also) = self.settings_states(cx);
        let page = if shown == LOCAL {
            if self.harnesses_page.is_none() {
                let state = self.state.clone();
                self.harnesses_page = Some(cx.new(|cx| HarnessesPage::new(state, cx)));
            }
            self.harnesses_page.clone()
        } else {
            match self.computer_harnesses.get(&shown) {
                Some(page) => Some(page.clone()),
                None => self.computer_state(&shown).map(|state| {
                    let page = cx.new(|cx| HarnessesPage::new(state, cx));
                    self.computer_harnesses.insert(shown.clone(), page.clone());
                    page
                }),
            }
        };
        let Some(page) = page else {
            return Empty.into_any_element();
        };
        page.update(cx, |page, cx| page.set_also(also, cx));
        page.into_any_element()
    }

    /// The Accounts page for the picked computer.
    pub(super) fn computer_accounts_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (shown, _) = self.settings_states(cx);
        let page = if shown == LOCAL {
            let state = self.state.clone();
            self.accounts_page
                .get_or_insert_with(|| cx.new(|cx| AccountsPage::new(state, cx)))
                .clone()
        } else {
            let Some(state) = self.computer_state(&shown) else {
                return Empty.into_any_element();
            };
            self.computer_accounts
                .entry(shown)
                .or_insert_with(|| cx.new(|cx| AccountsPage::new(state, cx)))
                .clone()
        };
        page.into_any_element()
    }

    /// The archived chats of the picked computer.
    pub(super) fn computer_archived_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (shown, _) = self.settings_states(cx);
        let page = if shown == LOCAL {
            let state = self.state.clone();
            self.archived_page
                .get_or_insert_with(|| cx.new(|cx| ArchivedPage::new(state, cx)))
                .clone()
        } else {
            let Some(state) = self.computer_state(&shown) else {
                return Empty.into_any_element();
            };
            self.computer_archived
                .entry(shown)
                .or_insert_with(|| cx.new(|cx| ArchivedPage::new(state, cx)))
                .clone()
        };
        page.into_any_element()
    }

    /// The computer picked in "Settings for", by its key and its state.
    fn picked_computer(&self, cx: &App) -> Option<(String, Entity<AppState>)> {
        let (shown, _) = self.settings_states(cx);
        let state = if shown == LOCAL {
            self.state.clone()
        } else {
            self.computer_state(&shown)?
        };
        Some((shown, state))
    }

    /// What Zuse runs on the picked computer.
    pub(super) fn computer_diagnostics_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some((shown, state)) = self.picked_computer(cx) else {
            return Empty.into_any_element();
        };
        // A computer that was removed and added again has a new connection.
        self.diagnostics_pages
            .retain(|key, page| *key != shown || page.read(cx).shows(&state));
        self.diagnostics_pages
            .entry(shown)
            .or_insert_with(|| cx.new(|cx| settings::diagnostics::DiagnosticsPage::new(state, cx)))
            .clone()
            .into_any_element()
    }

    /// What Zuse keeps on the picked computer's disk.
    pub(super) fn computer_storage_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some((shown, state)) = self.picked_computer(cx) else {
            return Empty.into_any_element();
        };
        // A computer that was removed and added again has a new connection.
        self.storage_pages
            .retain(|key, page| *key != shown || page.read(cx).shows(&state));
        self.storage_pages
            .entry(shown)
            .or_insert_with(|| cx.new(|cx| settings::storage::StoragePage::new(state, cx)))
            .clone()
            .into_any_element()
    }

    /// The plugins card for the picked computer ("All computers" shows the
    /// first connected one).
    pub(super) fn computer_plugins_card(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<settings::plugins::PluginsCard> {
        let (shown, _) = self.settings_states(cx);
        match self.computer_state(&shown).filter(|_| shown != LOCAL) {
            Some(state) => self
                .computer_plugins
                .entry(shown)
                .or_insert_with(|| cx.new(|cx| settings::plugins::PluginsCard::new(state, cx)))
                .clone(),
            None => settings::plugins::PluginsCard::shared(self.state.clone(), cx),
        }
    }

    /// The one "Settings for" selector, ending the title line of every page
    /// whose values live on a computer, once there is more than one
    /// computer: a quiet pill (computer glyph, the picked name, a chevron)
    /// named by its tooltip rather than a label.
    pub(super) fn render_settings_computer_picker(
        &mut self,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // App preferences live on this device: no scope shows on them.
        if !Self::settings_live_on_computer(section) {
            return None;
        }
        let options = options(&self.settings_computers(cx), true);
        if options.is_empty() {
            return None;
        }
        let theme = Theme::of(cx).for_settings_surface();
        let selected = options
            .iter()
            .position(|(target, _, _)| *target == self.settings_target)
            .unwrap_or(0);
        let targets: Vec<_> = options
            .iter()
            .map(|(target, _, _)| target.clone())
            .collect();
        let select = settings::widgets::select(
            "settings-computer",
            "Settings for",
            &theme,
            |this: &mut Shell| &mut this.settings_computer_select,
        )
        .quiet()
        .trigger_icon(icons::LAPTOP)
        .menu_width(240.)
        .options(
            options.into_iter().map(|(target, label, online)| {
                let option = settings::widgets::SelectOption::new(label);
                match (target, online) {
                    (SettingsTarget::All, _) => option.note("Offline computers keep their values"),
                    (_, false) => option.detail("Offline"),
                    _ => option,
                }
            }),
            selected,
        )
        .on_select(move |this, index, _, cx| {
            if let Some(target) = targets.get(index) {
                this.settings_target = target.clone();
                let shown = this.settings_states(cx).0;
                if let Some(page) = this.storage_pages.get(&shown) {
                    page.update(cx, |page, cx| page.on_visit(cx));
                }
                if let Some(page) = this.diagnostics_pages.get(&shown) {
                    page.update(cx, |page, cx| page.on_visit(cx));
                }
                cx.notify();
            }
        })
        .render(&self.settings_computer_select, cx)
        .tooltip(settings::widgets::text_tooltip("Settings for"));
        Some(
            div()
                .id("settings-computer-picker")
                .debug_selector(|| "settings-computer-picker".into())
                .flex_none()
                .child(select)
                .into_any_element(),
        )
    }

    /// Publish the selector to the pages that render their own header (see
    /// [`settings::widgets::title_trailing`]). It follows the open section,
    /// so it shows nothing outside Settings or on app preferences.
    pub(super) fn publish_settings_computer_picker(&self, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        settings::widgets::set_title_trailing(
            Some(std::rc::Rc::new(move |cx: &mut App| {
                shell
                    .update(cx, |shell, cx| match shell.route {
                        Route::Settings(section) => {
                            shell.render_settings_computer_picker(section.canonical(), cx)
                        }
                        _ => None,
                    })
                    .ok()
                    .flatten()
            })),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn computer(key: &str, online: bool) -> SettingsComputer {
        SettingsComputer {
            key: key.into(),
            label: key.into(),
            online,
        }
    }

    #[test]
    fn one_computer_shows_no_picker() {
        assert!(options(&[computer(LOCAL, true)], true).is_empty());
    }

    #[test]
    fn all_computers_edits_the_connected_ones_and_offline_ones_keep_their_values() {
        let computers = [
            computer(LOCAL, true),
            computer("desk", true),
            computer("laptop", false),
        ];
        let listed: Vec<_> = options(&computers, true)
            .into_iter()
            .map(|(target, _, online)| (target, online))
            .collect();
        assert_eq!(
            listed,
            [
                (SettingsTarget::This, true),
                (SettingsTarget::One("desk".into()), true),
                (SettingsTarget::One("laptop".into()), false),
                (SettingsTarget::All, true),
            ]
        );
        assert_eq!(
            edits(&SettingsTarget::All, &computers),
            (LOCAL.to_owned(), vec!["desk".to_owned()])
        );
        assert_eq!(
            edits(&SettingsTarget::One("laptop".into()), &computers),
            ("laptop".to_owned(), Vec::new()),
            "one offline computer still names itself; nothing else stands in"
        );
        assert_eq!(
            edits(&SettingsTarget::One("gone".into()), &computers),
            (LOCAL.to_owned(), Vec::new())
        );
        // A page edited one computer at a time offers no "All computers".
        assert!(
            !options(&computers, false)
                .iter()
                .any(|(target, _, _)| *target == SettingsTarget::All)
        );
        // Only one connected: nothing to edit all at once.
        let one_up = [computer(LOCAL, true), computer("laptop", false)];
        assert!(
            !options(&one_up, true)
                .iter()
                .any(|(target, _, _)| *target == SettingsTarget::All)
        );
    }

    #[test]
    fn settings_start_on_the_computer_of_the_chat_in_front() {
        assert_eq!(default_target(None), SettingsTarget::This);
        assert_eq!(default_target(Some(LOCAL)), SettingsTarget::This);
        assert_eq!(
            default_target(Some("desk")),
            SettingsTarget::One("desk".into())
        );
    }

    #[test]
    fn an_offline_computer_says_so_and_nothing_stands_in() {
        let computers = [
            computer(LOCAL, true),
            computer("desk", true),
            computer("laptop", false),
        ];
        assert_eq!(
            scope(&SettingsTarget::One("laptop".into()), &computers, true),
            Scope::Offline("laptop".into())
        );
        assert_eq!(
            scope(&SettingsTarget::One("desk".into()), &computers, false),
            Scope::Edit {
                shown: "desk".into(),
                also: vec![]
            }
        );
        // "All computers" edits the connected ones; offline ones keep theirs.
        assert_eq!(
            scope(&SettingsTarget::All, &computers, true),
            Scope::Edit {
                shown: LOCAL.into(),
                also: vec!["desk".into()]
            }
        );
        // A page kept per computer asks for one instead of guessing.
        assert_eq!(
            scope(&SettingsTarget::All, &computers, false),
            Scope::PickOne
        );
        assert!(bulk_edits(SettingsSection::Harnesses));
        assert!(!bulk_edits(SettingsSection::Plugins));
    }

    #[test]
    fn app_preferences_show_no_scope() {
        for section in [
            SettingsSection::General,
            SettingsSection::Appearance,
            SettingsSection::Shortcuts,
            SettingsSection::Notifications,
            SettingsSection::Voice,
            SettingsSection::Files,
        ] {
            assert!(!Shell::settings_live_on_computer(section), "{section:?}");
        }
        for section in [
            SettingsSection::Harnesses,
            SettingsSection::Plugins,
            SettingsSection::Agents,
            SettingsSection::Archived,
            SettingsSection::Storage,
            SettingsSection::Diagnostics,
        ] {
            assert!(Shell::settings_live_on_computer(section), "{section:?}");
        }
    }
}
