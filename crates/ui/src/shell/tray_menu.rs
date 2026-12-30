//! What the tray's menu lists: the chats and Interns in a window's sidebar, or
//! this computer's own while no window is open. `zuse_tray` decides how the
//! menu shows them.

use gpui::WindowId;
use zuse_protocol::interns::Intern;
use zuse_protocol::{Chat, ChatIndicator};
use zuse_tray::{Face, Item, Snapshot};
use zuse_viewport::privacy;

use super::cloud_sidebar::{awake_cloud_rows, cloud_row_target};
use super::intern_avatar::{InternFace, intern_face_in};
use super::sidebar_model::CloudRow;
use super::*;
use crate::computers::LOCAL;

/// What one computer adds to the menu.
struct Listed<'a> {
    computer: &'a str,
    state: &'a AppState,
    chats: Vec<(ChatIndicator, &'a Chat)>,
    interns: Vec<(&'a Intern, InternFace)>,
}

impl Shell {
    /// The menu for what `window`, this Shell's own, lists. The sidebar's
    /// project filter does not narrow it.
    pub(crate) fn tray_menu(&self, window: WindowId, cx: &App) -> Vec<Item> {
        let now = Utc::now();
        let computers = self.row_computers(cx);
        let listed = computers.iter().map(|on| {
            let state = on.source.read(cx);
            let interns = self.listed_interns(state, cx);
            Listed {
                computer: &on.key,
                state,
                chats: self.computer_sidebar_chats(on, state, now, None, cx),
                interns: interns
                    .map(|intern| (intern, self.listed_intern_face(state, intern, cx)))
                    .collect(),
            }
        });
        let clouds = if self.lists_cloud_catalog(cx) {
            self.listed_cloud_rows(cx)
        } else {
            Vec::new()
        };
        menu(
            Some(window),
            self.state.read(cx),
            &listed.collect::<Vec<_>>(),
            clouds,
            cx,
        )
    }
}

/// The menu while no window is open. Other computers are connected by a window,
/// so it lists this computer's `state` and the account's cloud chats.
pub(crate) fn windowless_tray_menu(state: &AppState, cx: &App) -> Vec<Item> {
    let interns = state.listed_interns(cx);
    let listed = Listed {
        computer: LOCAL,
        state,
        chats: state.sidebar_chats(Utc::now(), None),
        interns: interns
            .map(|intern| (intern, intern_face_in(state, state, intern, cx)))
            .collect(),
    };
    let clouds = awake_cloud_rows(state, cx)
        // A chat moving there from this computer keeps its own row.
        .filter(|row| !state.cloud_chat_shown_here(&row.workspace))
        .collect();
    menu(None, state, &[listed], clouds, cx)
}

/// `state` has the account whose cloud chats and Interns are listed.
fn menu(
    window: Option<WindowId>,
    state: &AppState,
    listed: &[Listed],
    clouds: Vec<CloudRow>,
    cx: &App,
) -> Vec<Item> {
    // The menu can open on a shared screen too.
    let shown = |title: &str| privacy::with_dots(title, cx);
    let local: Vec<_> = listed
        .iter()
        .flat_map(|on| {
            // Interns have a submenu of their own.
            let chats = on
                .chats
                .iter()
                .filter(|(_, chat)| !on.state.is_intern_row(chat));
            chats.map(|row| (on.computer, row, row.1.title.as_deref().map(shown)))
        })
        .collect();
    let chats = local
        .iter()
        .map(|(computer, (status, chat), title)| zuse_tray::Chat {
            computer,
            id: &chat.id,
            title: title.as_deref(),
            status: *status,
            last_active: chat.last_message_at.unwrap_or(chat.created_at),
        });
    let clouds: Vec<_> = clouds
        .into_iter()
        .filter(|row| cloud_row_target(state, row, cx).is_some())
        .map(|row| (row.id.key(), row.title.as_deref().map(shown), row))
        .collect();
    let cloud_chats = clouds.iter().map(|(id, title, row)| zuse_tray::Chat {
        computer: LOCAL,
        id,
        title: title.as_deref(),
        status: row.status(&state.cloud_chat_activity(&row.workspace, cx)),
        last_active: DateTime::from_timestamp_millis(row.updated()).unwrap_or_default(),
    });

    let style = zuse_viewport::intern_avatar::mascot_style(cx);
    let interns = listed.iter().flat_map(|on| {
        on.interns.iter().map(|(intern, face)| zuse_tray::Intern {
            computer: on.computer,
            chat: &intern.coordinator_chat_id,
            name: &intern.config.name,
            face: Face {
                avatar: face.avatar.clone(),
                picture: face.image.clone().map(Into::into),
                mood: face.mood,
                style,
            },
        })
    });

    let snapshot = Snapshot {
        window: window.map(|window| window.as_u64()),
        chats: chats.chain(cloud_chats).collect(),
        interns: if state.interns_enabled(cx) {
            interns.collect()
        } else {
            Vec::new()
        },
        appshots: appshots(),
    };
    zuse_tray::menu(snapshot, &crate::localization::localizer(cx))
}

fn appshots() -> zuse_tray::Appshots {
    use crate::appshots::{CapabilityState, capabilities, current_shortcut, enabled, is_desktop};
    if !is_desktop() {
        return zuse_tray::Appshots::Unavailable;
    }
    let capture = capabilities().window_capture;
    if !enabled() || !(capture.is_ready() || capture == CapabilityState::Checking) {
        return zuse_tray::Appshots::NotSetUp;
    }
    zuse_tray::Appshots::On {
        shortcut: current_shortcut().map(|shortcut| zuse_tray::Shortcut {
            key: shortcut.key,
            control: shortcut.control,
            alt: shortcut.alt,
            shift: shortcut.shift,
            platform: shortcut.platform,
        }),
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use serde_json::json;
    use zuse_tray::Action;

    use super::*;
    use crate::computers::{Recipe, RemoteComputer};
    use crate::state::EngineHandle;

    fn chat(id: &str, device: &str) -> Chat {
        serde_json::from_value(json!({
            "id": id, "title": format!("{id} title"), "deviceId": device,
            "archived": false, "createdAt": "2026-09-20T00:00:00Z",
        }))
        .unwrap()
    }

    fn intern(id: &str, device: &str) -> Intern {
        zuse_protocol::interns::launch_placeholder(&json!({
            "internId": id, "commandId": format!("intern-launch-{id}"),
            "action": {"type": "create", "config": {
                "name": id, "purpose": "", "homeDeviceId": device, "workerDeviceId": device,
                "repositories": [], "coordinatorModel": {"harness": "mock", "model": "mock"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3,
            }},
        }))
        .unwrap()
    }

    /// The state of the computer `device`, as its engine reports it.
    fn computer(device: &str, chats: Vec<Chat>, cx: &mut App) -> Entity<AppState> {
        cx.new(|_| {
            let mut state = AppState::new();
            state.connection = ConnectionStatus::Ready;
            state.workspace_scope = Some(WorkspaceScope::Local);
            state.local_device_id = Some(device.into());
            state.chats = chats;
            state.chats_synced = true;
            state
        })
    }

    /// The chats a menu opens: where in it, on which computer, and which one.
    fn chats(menu: Vec<Item>) -> Vec<(String, String, String)> {
        let mut place = String::new();
        let mut chats = Vec::new();
        for item in menu {
            let rows = match item {
                Item::Heading(heading) => {
                    place = heading;
                    continue;
                }
                Item::Separator => continue,
                Item::Row(row) => vec![row],
                Item::Submenu { label, rows, .. } => {
                    place = label;
                    rows
                }
            };
            chats.extend(rows.into_iter().filter_map(|row| match row.action {
                Action::OpenChat(link) => Some((place.clone(), link.computer, link.chat)),
                _ => None,
            }));
        }
        chats
    }

    #[gpui::test]
    fn lists_what_the_window_does_and_without_one_what_this_computer_knows(
        cx: &mut TestAppContext,
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let state = cx.update(|cx| {
            gpui_base::init(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            settings::init(Default::default(), dir.path(), cx);
            settings::update(settings::SavePolicy::Immediate, cx, |settings| {
                settings.experimental_interns.insert("user:owner".into());
            });

            let (requests, _) = tokio::sync::mpsc::channel(16);
            let (_, replies) = tokio::sync::mpsc::channel(16);
            let engine =
                EngineHandle::from_test_client(zuse_rpc::RpcClient::new(requests, replies))
                    .with_test_capabilities(&[zuse_protocol::interns::CAPABILITY]);
            // Sync tells this computer about the server's chat as well.
            let known = vec![chat("here", "local"), chat("there", "server")];
            let state = computer("local", known, cx);
            crate::computers::claim_this_computer(&state, cx);
            state.update(cx, |state, cx| {
                state.set_test_engine(engine);
                state.apply_cloud_account(json!({"user": {"id": "owner"}}));
                state.interns = vec![intern("intern", "local")];
                assert!(state.apply_cloud_sidebar_catalog(
                    &json!({"accountId": "owner", "ownerId": "owner",
                        "apiOrigin": "https://cloud.test", "projects": []}),
                    &json!({"accountId": "owner", "apiOrigin": "https://cloud.test",
                        "workspaces": [{"workspaceId": "cloud", "projectId": "project",
                            "title": "Cloud", "initialSessionId": "session", "state": "ready",
                            "turn": "waiting-input", "updatedAt": 1}]}),
                    cx,
                ));
            });
            state
        });
        let window = cx.add_window(|_, cx| {
            let boot = EngineBootConfig {
                target: None,
                data_dir: dir.path().into(),
                ipc_port: 0,
                edge_url: "http://127.0.0.1:1".into(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: zuse_protocol::HarnessId::Mock,
            };
            let mut shell = Shell::new(state.clone(), boot, cx);
            let server = computer("server", vec![chat("there", "server")], cx);
            shell.computers.add(RemoteComputer::new(
                "server".into(),
                "http://server:27657".into(),
                Recipe::Unsaved,
                server,
                cx,
            ));
            shell
        });

        let coordinator = intern("intern", "local").coordinator_chat_id;
        let expected = |there: &str| {
            [
                ("Needs you", "local", "cloud:cloud"),
                ("Recent", "local", "here"),
                ("Recent", there, "there"),
                ("Interns", "local", &coordinator),
            ]
            .map(|(place, on, chat)| (place.to_owned(), on.to_owned(), chat.to_owned()))
        };
        let menu = window
            .read_with(cx, |shell, cx| shell.tray_menu(window.window_id(), cx))
            .unwrap();
        assert_eq!(chats(menu), expected("server"));
        let menu = state.read_with(cx, |state, cx| windowless_tray_menu(state, cx));
        assert_eq!(chats(menu), expected("local"));

        state.update(cx, |state, cx| {
            state.chats[0].title = Some("Mail maya@example.com".into());
            privacy::set_hidden(true, cx);
        });
        let menu = state.read_with(cx, |state, cx| windowless_tray_menu(state, cx));
        assert!(
            menu.iter()
                .any(|item| matches!(item, Item::Row(row) if row.label == "Mail •••"))
        );
    }
}
