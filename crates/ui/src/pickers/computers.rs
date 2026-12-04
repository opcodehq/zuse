//! New-chat destinations backed by independent authenticated engines.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComputerChoice {
    pub key: String,
    pub device_id: String,
    pub label: String,
    pub online: bool,
}

pub(crate) struct ComputerPicked(pub String);
impl gpui::EventEmitter<ComputerPicked> for Pickers {}

impl Pickers {
    pub(crate) fn set_computers(&mut self, computers: Vec<ComputerChoice>, cx: &mut Context<Self>) {
        if self.computers != computers {
            self.computers = computers;
            cx.notify();
        }
    }

    pub(super) fn computer_label(&self, device: &str, fallback: &str, cx: &App) -> String {
        if let Some(computer) = self.computers.iter().find(|c| c.device_id == device) {
            computer.label.clone()
        } else if self.state.read(cx).local_device_id.as_deref() == Some(device) {
            "This computer".into()
        } else {
            fallback.into()
        }
    }

    /// A computer selection is explicit, so Cloud defaults cannot take over.
    pub(crate) fn select_computer_canvas(&mut self, space: Option<String>, cx: &mut Context<Self>) {
        match space {
            Some(space) => self.pick_space(space, cx),
            None => self.pick_no_project(cx),
        }
        let device = self.state.read(cx).local_device_id.clone();
        if let Some(device) = device {
            self.state
                .update(cx, |state, cx| state.select_device(device, cx));
            self.remember_target(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ComputerMenu(Entity<Pickers>);
    impl Render for ComputerMenu {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let menu = self
                .0
                .update(cx, |picker, cx| picker.render_device_popover(cx));
            div().w(px(320.)).child(menu)
        }
    }

    #[gpui::test]
    fn connected_computer_menu_renders_and_routes_a_click(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
        });
        let picker = cx.new(|cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.local_device_id = Some("local".into());
                state
            });
            let mut picker = Pickers::new(state, cx);
            picker.set_computers(
                vec![
                    ComputerChoice {
                        key: "local".into(),
                        device_id: "local".into(),
                        label: "This computer".into(),
                        online: true,
                    },
                    ComputerChoice {
                        key: "paired-studio".into(),
                        device_id: "studio".into(),
                        label: "Studio".into(),
                        online: true,
                    },
                ],
                cx,
            );
            picker
        });
        let events = cx.new(|cx| {
            cx.subscribe(
                &picker,
                |events: &mut Vec<String>, _, event: &ComputerPicked, _| {
                    events.push(event.0.clone());
                },
            )
            .detach();
            Vec::new()
        });
        let (_, cx) = cx.add_window_view(|_, _| ComputerMenu(picker.clone()));
        assert!(cx.debug_bounds("creation-computer-local").is_some());
        let remote = cx.debug_bounds("creation-computer-studio").unwrap();
        cx.simulate_click(remote.center(), gpui::Modifiers::default());
        events.read_with(cx, |events, _| assert_eq!(events, &["paired-studio"]));
    }

    #[gpui::test]
    fn computers_without_project_checkouts_remain_selectable(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.local_device_id = Some("local".into());
            state.devices = ["local", "remote"].into_iter().map(|id| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "name": id, "platform": "macos", "lastSeenAt": null
                })).unwrap()
            }).collect();
            state.spaces = vec![serde_json::from_value(serde_json::json!({
                "id":"project", "deviceId":"local", "path":"/local/project", "createdAt":"2026-01-01T00:00:00Z"
            })).unwrap()];
            state.selected_space = Some("project".into());
            state
        });
        let picker = cx.new(|cx| Pickers::new(state.clone(), cx));
        picker.update(cx, |picker, cx| {
            assert_eq!(picker.device_rows(cx).len(), 2);
            let remote = picker.device_rows(cx).remove(1);
            picker.pick_device_row(remote, cx);
            assert_eq!(
                state.read(cx).effective_device_id().as_deref(),
                Some("remote")
            );
            assert!(state.read(cx).selected_space.is_none());
        });
    }

    #[gpui::test]
    fn independent_connections_override_metadata_and_emit_their_owner(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.local_device_id = Some("local".into());
            state.devices = ["local", "remote"]
                .into_iter()
                .map(|id| {
                    serde_json::from_value(serde_json::json!({
                        "id":id, "name":id, "platform":"macos", "lastSeenAt":null
                    }))
                    .unwrap()
                })
                .collect();
            state
        });
        let picker = cx.new(|cx| Pickers::new(state.clone(), cx));
        let events = cx.new(|cx| {
            cx.subscribe(
                &picker,
                |events: &mut Vec<String>, _, event: &ComputerPicked, _| {
                    events.push(event.0.clone());
                },
            )
            .detach();
            Vec::new()
        });
        picker.update(cx, |picker, cx| {
            picker.set_computers(
                vec![
                    ComputerChoice {
                        key: "local".into(),
                        device_id: "local".into(),
                        label: "This computer".into(),
                        online: true,
                    },
                    ComputerChoice {
                        key: "paired-remote".into(),
                        device_id: "remote".into(),
                        label: "Studio".into(),
                        online: false,
                    },
                    ComputerChoice {
                        key: "paired-empty".into(),
                        device_id: "empty".into(),
                        label: "Empty computer".into(),
                        online: true,
                    },
                ],
                cx,
            );
            let rows = picker.device_rows(cx);
            assert_eq!(
                rows.len(),
                3,
                "synced metadata must not duplicate a connection"
            );
            assert_eq!(rows[1].name, "Studio");
            assert_eq!(picker.computer_label("remote", "remote", cx), "Studio");
            picker.pick_device_row(rows[1].clone(), cx);
            assert_eq!(
                state.read(cx).effective_device_id().as_deref(),
                Some("local"),
                "execution switches engine rather than forwarding through the current one"
            );
        });
        events.read_with(cx, |events, _| assert_eq!(events, &["paired-remote"]));
        picker.update(cx, |picker, cx| picker.set_computers(Vec::new(), cx));
        picker.read_with(cx, |picker, cx| assert_eq!(picker.device_rows(cx).len(), 2));
    }
}
