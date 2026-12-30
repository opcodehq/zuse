//! An app asking for this computer over Zuse Relay. Unlike a device it gets
//! only the projects the owner picks on the card.
use super::*;
use gpui::prelude::FluentBuilder as _;
use std::collections::BTreeSet;

pub(super) const MANAGE: &str = "ManageMcpConnections";

/// What the owner picked so far. An app starts with nothing.
#[derive(Clone, Default)]
pub(super) struct Pick {
    /// Computers and their projects; `None` until they are read.
    computers: Option<Vec<Value>>,
    projects: BTreeSet<String>,
    run: bool,
}

pub(super) fn is_app(request: &Value) -> bool {
    request["kind"] == "app"
}
pub(super) fn detail(request: &Value) -> String {
    let code = request["code"].as_str().unwrap_or_default();
    match request["returnsTo"].as_str() {
        Some("localhost" | "127.0.0.1" | "[::1]") => {
            format!("From an app on a computer · Code {code}")
        }
        Some(host) => format!("From {host} · Code {code}"),
        None => format!("Code {code}"),
    }
}
pub(super) fn load(engine: &crate::state::EngineHandle, id: String, cx: &mut AsyncApp) {
    let engine = engine.clone();
    cx.spawn(async move |cx| {
        let computers = engine
            .client()
            .call(MANAGE, json!({"action": "choices"}))
            .await;
        cx.update(|cx| {
            let computers = match computers {
                Ok(Value::Array(computers)) => computers,
                _ => vec![],
            };
            cx.global_mut::<PairAlerts>()
                .picks
                .entry(id)
                .or_default()
                .computers = Some(computers);
            cx.refresh_windows();
        });
    })
    .detach();
}
fn change(id: &str, cx: &mut App, change: impl FnOnce(&mut Pick)) {
    if let Some(pick) = cx.global_mut::<PairAlerts>().picks.get_mut(id) {
        change(pick);
    }
    cx.refresh_windows();
}

/// The projects to pick from, and whether the app may start work.
pub(super) fn choices(theme: &Theme, request: &Value, pick: &Pick) -> Div {
    let id = request["id"].as_str().unwrap_or_default().to_owned();
    let app = request["name"].as_str().unwrap_or("The app");
    let Some(computers) = &pick.computers else {
        return note(theme, "Loading projects…");
    };
    let total: usize = computers
        .iter()
        .map(|computer| computer["projects"].as_array().map_or(0, Vec::len))
        .sum();
    if total == 0 {
        return note(theme, "Add a project in Zuse first.");
    }
    let mut list = div()
        .id(SharedString::from(format!("app-projects-{id}")))
        .max_h(px(208.))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    for computer in computers {
        if computers.len() > 1 {
            let name = if computer["local"] == true {
                "This computer"
            } else {
                computer["name"].as_str().unwrap_or("Another computer")
            };
            list = list.child(
                div()
                    .px(px(10.))
                    .pt(px(8.))
                    .pb(px(2.))
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(name.to_owned()),
            );
        }
        for project in computer["projects"].as_array().into_iter().flatten() {
            let Some(project_id) = project["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let folder = project["path"]
                .as_str()
                .and_then(|path| path.rsplit(['/', '\\']).find(|part| !part.is_empty()));
            let label = project["name"]
                .as_str()
                .or(folder)
                .unwrap_or(&project_id)
                .to_owned();
            let picked = pick.projects.contains(&project_id);
            let id = id.clone();
            list = list.child(
                widgets::select_row(theme, false, false, format!("app-{id}-{project_id}"))
                    .id(SharedString::from(format!("app-{id}-{project_id}")))
                    .role(Role::CheckBox)
                    .aria_label(SharedString::from(label.clone()))
                    .aria_toggled(if picked {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .child(zuse_viewport::onboarding::look::checkbox(picked, false))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .on_click(move |_, _, cx| {
                        change(&id, cx, |pick| {
                            if !pick.projects.remove(&project_id) {
                                pick.projects.insert(project_id.clone());
                            }
                        })
                    }),
            );
        }
    }
    let run = pick.run;
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child(format!("{app} can read the projects you pick:")),
        )
        .child(
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .p(px(4.))
                .child(list),
        )
        .when(request["canRun"] == true, |v| {
            v.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child("Also start and message chats"),
                    )
                    .child(
                        widgets::toggle_switch(theme, run, format!("app-run-{id}"))
                            .id(SharedString::from(format!("app-run-{id}")))
                            .cursor_pointer()
                            .role(Role::Switch)
                            .aria_label("Also start and message chats")
                            .aria_toggled(if run { Toggled::True } else { Toggled::False })
                            .on_click(move |_, _, cx| change(&id, cx, |pick| pick.run = !run)),
                    ),
            )
        })
}
fn note(theme: &Theme, text: &'static str) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme.text_muted)
        .child(text)
}
impl Pick {
    pub(super) fn ready(&self) -> bool {
        !self.projects.is_empty()
    }
    pub(super) fn answer(&self, id: &str, allow: bool) -> Value {
        json!({"action": "answer", "id": id, "allow": allow, "projects": self.projects, "execute": self.run})
    }
}
