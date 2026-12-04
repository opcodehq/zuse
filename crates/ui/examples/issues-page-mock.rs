//! Throwaway ZAP-24 design preview; no engine, network, or persisted changes.
//! Run: issues-page-mock <capture-directory>. Four client-window captures,
//! resolved by PID to an X11 window id; never activates the window.
//! Reuses viewport status/threads/avatars. Row and section layout follows
//! zapper_issues.rs (private renderers), extended with workspace codes/chips.
use gpui::{prelude::*, *};
use std::{collections::HashSet, path::PathBuf, time::Duration};
use zuse_protocol::{
    presentation::zapper_threads::ThreadMark,
    zappers::{ZapperAvatar, ZapperIssueStatus as Status},
};
use zuse_ui::*;
use zuse_viewport::{
    zapper_avatar::{person_avatar, zapper_avatar},
    zapper_issues::{status_icon, thread_mark_icon},
};

const ZAPPERS: [&str; 3] = ["zappers stuff", "Desktop polish", "Developer tools"];
fn icon(name: &str) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg")))
}
fn row() -> Div {
    div().flex().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn ink(n: u32) -> Hsla {
    gpui::rgb(n).into()
}
fn chip(label: impl Into<SharedString>) -> Div {
    row()
        .h(px(23.))
        .px(px(8.))
        .gap(px(5.))
        .rounded(px(5.))
        .bg(ink(0x242424))
        .text_size(px(11.))
        .text_color(ink(0xa4a8a3))
        .child(label.into())
}
fn face(z: usize, size: f32) -> Div {
    zapper_avatar(
        &ZapperAvatar {
            mascot: ["brawler", "ace", "sage"][z].into(),
            color: ["violet", "green", "amber"][z].into(),
        },
        size,
    )
}
struct Issue {
    n: u32,
    title: &'static str,
    status: Status,
    z: usize,
    person: bool,
    age: &'static str,
    relation: &'static str,
    priority: usize,
}
fn issues() -> Vec<Issue> {
    use Status::*;
    [
        (
            12,
            "Approve the new Issues page",
            NeedsYou,
            0,
            true,
            "2h",
            "Blocking 2",
            3,
        ),
        (
            18,
            "Choose the default project overview",
            NeedsYou,
            1,
            true,
            "1d",
            "Blocking 1",
            2,
        ),
        (
            3,
            "Keep issue changes available offline",
            InProgress,
            0,
            false,
            "3d",
            "Blocking 3",
            3,
        ),
        (
            9,
            "Restore window layout after reconnect",
            InProgress,
            1,
            false,
            "2d",
            "",
            2,
        ),
        (
            21,
            "Show useful errors when a tool fails",
            InProgress,
            2,
            false,
            "6h",
            "",
            3,
        ),
        (
            14,
            "Keep finished threads in their Zapper",
            InReview,
            0,
            false,
            "1d",
            "",
            2,
        ),
        (
            16,
            "Make keyboard shortcuts discoverable",
            InReview,
            1,
            true,
            "3d",
            "",
            1,
        ),
        (
            22,
            "Sync issue activity across devices",
            Blocked,
            0,
            false,
            "2d",
            "Blocked by ZUS-3",
            3,
        ),
        (
            25,
            "Show pending changes while offline",
            Blocked,
            2,
            false,
            "1d",
            "Blocked by ZUS-3",
            2,
        ),
        (
            27,
            "Add workspace-wide issue search",
            Todo,
            0,
            false,
            "4h",
            "",
            2,
        ),
        (
            28,
            "Remember filters for each view",
            Todo,
            1,
            true,
            "2h",
            "",
            1,
        ),
        (
            30,
            "Link branches to their issues",
            Backlog,
            2,
            false,
            "1w",
            "",
            1,
        ),
        (
            31,
            "Add labels to the issue picker",
            Backlog,
            0,
            false,
            "5d",
            "",
            1,
        ),
        (
            7,
            "Use one thread status mark everywhere",
            Done,
            0,
            false,
            "2w",
            "",
            2,
        ),
        (
            11,
            "Polish empty project states",
            Done,
            1,
            false,
            "1w",
            "",
            1,
        ),
    ]
    .into_iter()
    .map(
        |(n, title, status, z, person, age, relation, priority)| Issue {
            n,
            title,
            status,
            z,
            person,
            age,
            relation,
            priority,
        },
    )
    .collect()
}
struct Fixture {
    scene: usize,
    collapsed: HashSet<String>,
}
impl Fixture {
    fn issue_row(&self, i: &Issue, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut bars = row().items_end().gap(px(2.)).w(px(16.));
        for b in 0..3 {
            bars = bars.child(
                div()
                    .w(px(3.))
                    .h(px(4. + b as f32 * 3.))
                    .rounded(px(1.))
                    .bg(ink(if b < i.priority { 0x929292 } else { 0x343434 })),
            );
        }
        row()
            .id(SharedString::from(format!("issue-{}", i.n)))
            .h(px(35.))
            .w_full()
            .px(px(12.))
            .gap(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(ink(0x1f211f)))
            .child(status_icon(i.status))
            .child(
                div()
                    .w(px(56.))
                    .text_color(ink(0x777777))
                    .child(format!("ZUS-{}", i.n)),
            )
            .child(div().child(i.title))
            .when(!i.relation.is_empty(), |d| {
                d.child(
                    chip(i.relation).text_color(ink(if i.relation.starts_with("Blocked") {
                        0xe58179
                    } else {
                        0xc9b774
                    })),
                )
            })
            .child(div().flex_1())
            .child(bars)
            .child(if i.person {
                person_avatar("Swaraj Bachu", 22.)
            } else {
                face(i.z, 22.)
            })
            .child(
                div()
                    .w(px(24.))
                    .text_color(ink(0x777777))
                    .text_size(px(11.))
                    .child(i.age),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.scene = 2;
                cx.notify();
            }))
    }
    fn list(&self, cx: &mut Context<Self>) -> Div {
        let all = self.scene == 1;
        let t = theme::Theme::of(cx).clone();
        let mut tabs = row().gap(px(6.));
        for (n, label) in [
            "For you",
            "Assigned to me  4",
            "Created by me",
            "Mentioned",
            "All",
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                row()
                    .id(SharedString::from(format!("tab-{n}")))
                    .px(px(12.))
                    .h(px(29.))
                    .rounded(px(6.))
                    .bg(if (all && n == 4) || (!all && n == 0) {
                        t.surface_raised
                    } else {
                        t.surface
                    })
                    .text_color(if (all && n == 4) || (!all && n == 0) {
                        t.text
                    } else {
                        t.text_muted
                    })
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.scene = if n == 4 { 1 } else { 0 };
                        cx.notify();
                    })),
            );
        }
        let filters = if all {
            row()
                .gap(px(8.))
                .child(chip("Zapper"))
                .child(chip("zappers stuff  ×"))
                .child(chip("＋ Add filter"))
        } else {
            row()
                .gap(px(8.))
                .child(chip("Match  Any filter"))
                .child(chip("Assignee  ·  Me / My Zappers"))
                .child(chip("Creator  ·  Me / My Zappers"))
        };
        let mut body = col().gap(px(3.));
        let data = issues();
        for status in [
            Status::NeedsYou,
            Status::InProgress,
            Status::InReview,
            Status::Blocked,
            Status::Todo,
            Status::Backlog,
            Status::Done,
        ] {
            let group: Vec<_> = data
                .iter()
                .filter(|i| i.status == status && (!all || i.z == 0))
                .collect();
            if group.is_empty() {
                continue;
            }
            let key = status.label().to_owned();
            let closed = self.collapsed.contains(&key);
            body = body.child(
                row()
                    .id(SharedString::from(format!("group-{key}")))
                    .h(px(30.))
                    .mt(px(6.))
                    .px(px(10.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .bg(ink(0x151515))
                    .cursor_pointer()
                    .child(status_icon(status))
                    .child(div().text_color(ink(0xa4a8a3)).child(key.clone()))
                    .child(
                        div()
                            .text_color(ink(0x5c5c5c))
                            .child(group.len().to_string()),
                    )
                    .child(div().flex_1())
                    .child(
                        icon(if closed {
                            "alt-arrow-right"
                        } else {
                            "alt-arrow-down"
                        })
                        .size(px(11.))
                        .text_color(ink(0x5c5c5c)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&key) {
                            this.collapsed.insert(key.clone());
                        }
                        cx.notify();
                    })),
            );
            if !closed {
                for issue in group {
                    body = body.child(self.issue_row(issue, cx));
                }
            }
        }
        col()
            .size_full()
            .gap(px(12.))
            .child(
                row()
                    .h(px(42.))
                    .gap(px(12.))
                    .child(div().flex_1().text_size(px(19.)).child("Issues"))
                    .child(chip("⌕  Search issues…").w(px(210.)).h(px(30.)))
                    .child(
                        row()
                            .id("new-issue")
                            .h(px(30.))
                            .px(px(12.))
                            .rounded(px(6.))
                            .bg(t.accent)
                            .text_color(t.surface)
                            .cursor_pointer()
                            .child("＋  New issue")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.scene = 3;
                                cx.notify();
                            })),
                    ),
            )
            .child(tabs)
            .child(
                row()
                    .child(filters)
                    .child(div().flex_1())
                    .child(div().text_color(t.text_muted).child("Clear")),
            )
            .child(body)
            .child(div().flex_1())
            .child(
                div()
                    .text_color(t.text_faint)
                    .text_size(px(11.))
                    .child(if all {
                        "7 issues · zappers stuff"
                    } else {
                        "15 issues across 3 Zappers"
                    }),
            )
    }
    fn detail(&self, cx: &Context<Self>) -> Div {
        let t = theme::Theme::of(cx);
        let mut props = col()
            .gap(px(20.))
            .w(px(235.))
            .flex_none()
            .p(px(24.))
            .border_l_1()
            .border_color(t.border);
        for (label, value) in [
            ("Status", "Needs you"),
            ("Priority", "High"),
            ("Owner", "Swaraj Bachu"),
            ("Zapper", "zappers stuff"),
            ("Created", "Today, 10:24 AM"),
            ("Previous code", "ZAP-24"),
        ] {
            props = props.child(
                col()
                    .gap(px(7.))
                    .child(div().text_color(t.text_muted).child(label))
                    .child(
                        row()
                            .gap(px(8.))
                            .when(label == "Status", |d| {
                                d.child(status_icon(Status::NeedsYou))
                            })
                            .when(label == "Owner", |d| {
                                d.child(person_avatar("Swaraj Bachu", 24.))
                            })
                            .when(label == "Zapper", |d| d.child(face(0, 24.)))
                            .child(value),
                    ),
            );
        }
        let content=col().flex_1().min_w_0().whitespace_normal().p(px(34.)).gap(px(24.))
            .child(div().text_size(px(26.)).child("Approve the new Issues page"))
            .child(div().text_size(px(14.)).child("Bring issues from every Zapper into one place. Review the proposed layout, issue detail, and new-issue flow before implementation starts."))
            .child(col().gap(px(10.)).child(div().text_size(px(15.)).child("What needs your decision")).child("• Is the For you view useful as the default?").child("• Do the status groups and blocking chips read clearly?").child("• Is this enough information to approve the first build?"))
            .child(row().gap(px(8.)).child(chip("Blocking 2")).child(chip("ZUS-22  Sync issue activity")).child(chip("ZUS-27  Workspace search")))
            .child(div().h(px(1.)).bg(t.border))
            .child(div().text_size(px(15.)).child("Threads & pull requests"))
            .child(row().gap(px(10.)).child(thread_mark_icon("mock-review-thread".into(),ThreadMark::NeedsYou)).child("Issues page mockups").child(div().flex_1()).child(chip("Needs you")))
            .child(chip("↗  opcodehq/zuse #313 · Design: top-level Issues page"))
            .child(div().h(px(1.)).bg(t.border)).child(div().text_size(px(15.)).child("Activity"))
            .child(row().gap(px(10.)).child(face(0,28.)).child(col().gap(px(6.)).child("zappers stuff  ·  24 minutes ago").child(div().text_color(t.text_muted).child("The four views are ready. Please review the layout before we build it."))))
            .child(row().gap(px(10.)).child(person_avatar("Swaraj Bachu",28.)).child(chip("Write a comment or @mention…").h(px(65.)).flex_1()));
        col()
            .size_full()
            .child(
                row()
                    .h(px(45.))
                    .gap(px(10.))
                    .child(
                        div()
                            .text_color(t.text_muted)
                            .child("Issues  /  zappers stuff  /"),
                    )
                    .child("ZUS-12")
                    .child(div().flex_1())
                    .child(chip("•••")),
            )
            .child(
                row()
                    .flex_1()
                    .items_start()
                    .border_t_1()
                    .border_color(t.border)
                    .child(content)
                    .child(props),
            )
    }
    fn form(&self, cx: &Context<Self>) -> Div {
        let t = theme::Theme::of(cx);
        col()
            .size_full()
            .child(div().text_color(t.text_muted).child("Issues  /  New issue"))
            .child(
                col()
                    .w(px(740.))
                    .mt(px(60.))
                    .mx_auto()
                    .p(px(30.))
                    .gap(px(22.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_card)
                    .child(
                        row()
                            .child(div().flex_1().text_size(px(21.)).child("New issue"))
                            .child(div().text_color(t.text_muted).child("×")),
                    )
                    .child(
                        row()
                            .gap(px(9.))
                            .child(face(0, 25.))
                            .child(chip("zappers stuff  ▾")),
                    )
                    .child(
                        div()
                            .text_size(px(24.))
                            .child("Add workspace-wide issue search"),
                    )
                    .child(
                        col()
                            .h(px(180.))
                            .p(px(16.))
                            .gap(px(12.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(t.border)
                            .child("Search titles, codes, and descriptions across every Zapper.")
                            .child("Keep the last search available when this device is offline.")
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_color(t.text_muted)
                                    .child("Description · Markdown supported"),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .child(chip("◯  Todo  ▾"))
                            .child(chip("▥  Normal  ▾"))
                            .child(person_avatar("Swaraj Bachu", 23.))
                            .child(chip("Swaraj Bachu  ▾"))
                            .child(chip("＋ Label")),
                    )
                    .child(
                        row()
                            .gap(px(10.))
                            .child(div().text_color(t.text_muted).child("Relations"))
                            .child(chip("Blocked by  ZUS-3  ×"))
                            .child(chip("＋ Add relation")),
                    )
                    .child(div().h(px(1.)).bg(t.border))
                    .child(div().text_color(t.text_muted).text_size(px(12.)).child(
                        "A ZUS number is assigned when synced. You can create issues offline.",
                    ))
                    .child(
                        row()
                            .gap(px(12.))
                            .child(div().flex_1())
                            .child(chip("Cancel").h(px(32.)))
                            .child(
                                chip("Create issue")
                                    .h(px(32.))
                                    .bg(t.accent)
                                    .text_color(t.surface),
                            ),
                    ),
            )
    }
}
impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::Theme::of(cx).clone();
        let mut sidebar = col()
            .w(px(200.))
            .flex_none()
            .h_full()
            .p(px(16.))
            .gap(px(20.))
            .bg(t.surface_raised)
            .child(
                row()
                    .gap(px(10.))
                    .child(person_avatar("Swaraj Bachu", 28.))
                    .child("Swaraj's workspace"),
            )
            .child(
                col()
                    .gap(px(12.))
                    .child(div().text_color(t.text_muted).child("Workspace"))
                    .child(chip("◉  Issues").bg(t.accent_wash).text_color(t.accent))
                    .child(div().text_color(t.text_muted).child("⑂  Pull requests")),
            )
            .child(div().text_color(t.text_muted).child("Zappers"));
        for (n, name) in ZAPPERS.iter().enumerate() {
            sidebar = sidebar.child(row().gap(px(8.)).child(face(n, 27.)).child(*name));
        }
        sidebar = sidebar.child(div().flex_1()).child(
            div()
                .text_size(px(11.))
                .text_color(t.text_muted)
                .child("●  All changes synced"),
        );
        let content = match self.scene {
            2 => self.detail(cx),
            3 => self.form(cx),
            _ => self.list(cx),
        };
        row()
            .size_full()
            .items_start()
            .font_family(t.font_sans.clone())
            .text_size(px(12.))
            .text_color(t.text)
            .bg(t.surface)
            .child(sidebar)
            .child(col().flex_1().min_w_0().h_full().p(px(20.)).child(content))
    }
}
fn main() -> anyhow::Result<()> {
    let output = PathBuf::from(std::env::args().nth(1).expect("capture directory"));
    std::fs::create_dir_all(&output)?;
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_owned();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_base::init(cx);
            let prefs = settings::UiSettings::default();
            settings::init(prefs.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                prefs.ui_font_family.clone(),
                prefs.ui_font_size,
                prefs.terminal_font_family.clone(),
                prefs.terminal_font_size,
                prefs.code_font_family.clone(),
                prefs.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data, cx);
            appearance::init(
                appearance::AppearanceMode::Dark,
                prefs.theme_selection,
                prefs.accent,
                prefs.surface,
                cx,
            );
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(1280.), px(980.)),
                        ))),
                        focus: false,
                        ..Default::default()
                    },
                    |_, cx| {
                        cx.new(|_| Fixture {
                            scene: 0,
                            collapsed: HashSet::from(["Done".into()]),
                        })
                    },
                )
                .unwrap();
            cx.spawn(async move |cx| {
                let result: anyhow::Result<()> = async {
                    for (scene, name) in ["for-you", "all-zapper", "issue-detail", "new-issue"]
                        .iter()
                        .enumerate()
                    {
                        window.update(cx, |view, _, cx| {
                            view.scene = scene;
                            cx.notify();
                        })?;
                        cx.background_executor()
                            .timer(Duration::from_millis(1200))
                            .await;
                        cx.background_executor()
                            .timer(Duration::from_millis(400))
                            .await;
                        let status = std::process::Command::new("python3")
                            .arg(concat!(
                                env!("CARGO_MANIFEST_DIR"),
                                "/examples/private-secrets-fixture/capture.py"
                            ))
                            .arg(std::process::id().to_string())
                            .arg(output.join(format!("{name}.png")))
                            .status()?;
                        anyhow::ensure!(status.success(), "window-only capture failed");
                    }
                    Ok(())
                }
                .await;
                std::fs::write(
                    output.join("result.txt"),
                    match result {
                        Ok(()) => "ok".into(),
                        Err(e) => format!("{e:#}"),
                    },
                )
                .unwrap();
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}
