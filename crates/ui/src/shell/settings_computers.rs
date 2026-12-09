//! Settings that live on a computer (its agents and plugins) name the
//! computer they edit. With more than one computer, a picker above the page
//! chooses one, or "All computers": an explicit edit of every connected
//! computer, while offline ones keep their values. App preferences stay on
//! this device and show no picker.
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
            SettingsSection::Harnesses | SettingsSection::Plugins
        )
    }

    /// Every computer, this one first, for the settings picker.
    fn settings_computers(&self, cx: &App) -> Vec<SettingsComputer> {
        self.computers
            .iter()
            .filter(|computer| !computer.removed)
            .map(|computer| {
                let state = computer.state.read(cx);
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

    fn computer_state(&self, key: &str) -> Option<Entity<AppState>> {
        self.computers
            .iter()
            .find(|computer| computer.key == key)
            .map(|computer| computer.state.clone())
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
        page.update(cx, |page, _| page.set_also(also));
        page.into_any_element()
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

    /// "Applies to" above a computer's settings page, with more than one
    /// computer.
    pub(super) fn render_settings_computer_picker(
        &mut self,
        section: SettingsSection,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !Self::settings_live_on_computer(section) {
            return None;
        }
        // Providers switches go to every connected computer; plugins are
        // edited one computer at a time.
        let all = section == SettingsSection::Harnesses;
        if !all && self.settings_target == SettingsTarget::All {
            self.settings_target = SettingsTarget::This;
        }
        let options = options(&self.settings_computers(cx), all);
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
            "Applies to",
            &theme,
            |this: &mut Shell| &mut this.settings_computer_select,
        )
        .options(
            options.into_iter().map(|(target, label, online)| {
                let option = settings::widgets::SelectOption::new(label);
                match (target, online) {
                    (SettingsTarget::All, _) => {
                        option.detail("Offline computers keep their values")
                    }
                    (_, false) => option.detail("Offline"),
                    _ => option,
                }
            }),
            selected,
        )
        .width(220.)
        .on_select(move |this, index, _, cx| {
            if let Some(target) = targets.get(index) {
                this.settings_target = target.clone();
                cx.notify();
            }
        })
        .render(&self.settings_computer_select, cx);
        Some(
            div()
                .id("settings-computer-picker")
                .debug_selector(|| "settings-computer-picker".into())
                .flex_none()
                .flex()
                .justify_end()
                .px(px(24.))
                .pt(px(Theme::TITLEBAR_HEIGHT))
                .child(select)
                .into_any_element(),
        )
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
}
