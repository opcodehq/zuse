//! Native visual evidence for Intern avatars and the shared issue surfaces,
//! drawn from offline data. Usage: `intern-fixture <capture directory>`.
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Bounds, Context, Entity, IntoElement, ParentElement,
    Render, Styled, Window, WindowBounds, WindowOptions, div, px, rgb, size,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use zuse_protocol::interns::*;
use zuse_protocol::presentation::intern_mascots::{self, Mood};
use zuse_ui::*;
use zuse_viewport::intern_avatar::{
    InternFace, intern_avatar, intern_face, person_avatar, prepare_image, unassigned_avatar,
};
use zuse_viewport::intern_issues::{IssuePanel, ThreadState};

async fn pause(cx: &mut AsyncApp) {
    cx.background_executor()
        .timer(Duration::from_millis(450))
        .await;
}

async fn capture(window: AnyWindowHandle, cx: &mut AsyncApp, path: &Path) -> anyhow::Result<()> {
    window.update(cx, |_, w, cx| {
        w.refresh();
        w.draw(cx).clear();
        w.present_if_needed();
    })?;
    pause(cx).await;
    let status = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/private-secrets-fixture/capture.py"
        ))
        .arg(std::process::id().to_string())
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "fixture window capture failed");
    Ok(())
}

fn issue(
    number: u32,
    title: &str,
    status: InternIssueStatus,
    assigned: bool,
    pr: bool,
) -> InternIssue {
    let now = chrono::Utc::now().timestamp_millis();
    InternIssue {
        id: format!("issue-{number}"),
        number,
        details: InternIssueDetails {
            title: title.into(),
            description: "Make the flow work end to end and verify it on staging.".into(),
            status,
            priority: if number % 3 == 0 {
                InternIssuePriority::High
            } else {
                InternIssuePriority::Normal
            },
            assigned,
            owner: Some(match status {
                InternIssueStatus::NeedsYou => InternIssueOwner::User,
                InternIssueStatus::InProgress | InternIssueStatus::InReview => {
                    InternIssueOwner::Thread {
                        chat_id: format!("intern-worker-{number}"),
                    }
                }
                _ => InternIssueOwner::Intern,
            }),
            done_criteria: "Works end to end on staging with a passing smoke test.".into(),
            ..Default::default()
        },
        created_at: now - 54_000_000,
        updated_at: now - i64::from(number) * 3_600_000,
        threads: vec![format!("intern-worker-{number}")],
        pull_requests: if pr {
            vec![InternIssuePullRequest {
                url: format!("https://github.com/acme/app/pull/{}", 120 + number),
                title: title.into(),
            }]
        } else {
            vec![]
        },
        activity: vec![],
    }
}

fn sample_intern(issues: Vec<InternIssue>, workers: usize) -> Intern {
    Intern {
        id: "release".into(),
        revision: 4,
        activity_revision: 0,
        config: InternConfig {
            name: "Release".into(),
            purpose: "Keep staging healthy and ship the cloud chat work.".into(),
            home_device_id: "local".into(),
            repositories: vec![],
            coordinator_model: InternModel {
                harness: "claude-code".into(),
                model: None,
                model_options: Default::default(),
            },
            worker_device_id: "local".into(),
            max_concurrent_workers: 3,
            max_followups: 3,
            avatar: Some(InternAvatar {
                mascot: "bolt".into(),
                color: "violet".into(),
            }),
            weekly_review: false,
            auto_memory: true,
            collaborators: vec![],
            avatar_image: None,
        },
        status: InternStatus::Active,
        coordinator_chat_id: "intern-release-0".into(),
        previous_coordinator_chats: vec![],
        workers: (1..=workers as u32)
            .map(|n| InternWorker {
                chat_id: format!("intern-worker-{n}"),
                device_id: "local".into(),
                space_id: "project".into(),
                objective: [
                    "Test access mode and queued files on a new image",
                    "Send cloud chat files straight to the computer",
                    "Queue edits in the history window",
                ][(n as usize - 1) % 3]
                    .into(),
                followups: 0,
                queue_position: None,
            })
            .collect(),
        decisions: vec![],
        issues,
        folders: vec![],
        folder_ids: None,
        lead: None,
    }
}

/// A stand-in for a user's uploaded photo: a sunset with a sun and hills,
/// big and wide so the crop and downscale both run.
fn sample_photo() -> String {
    let (w, h) = (1200u32, 800u32);
    let image = image::RgbaImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let sun = ((fx - 0.5).powi(2) + (fy - 0.55).powi(2)).sqrt() < 0.16;
        let hill = fy > 0.72 + 0.06 * (fx * 9.0).sin();
        let px = if hill {
            [40, 70 + (fy * 40.) as u8, 60, 255]
        } else if sun {
            [255, 214, 120, 255]
        } else {
            [
                (250. - fy * 120.) as u8,
                (120. + fy * 40.) as u8,
                (110. + fy * 110.) as u8,
                255,
            ]
        };
        image::Rgba(px)
    });
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    prepare_image(&bytes).expect("sample photo prepares")
}

struct Board {
    picture: InternFace,
    issues: Entity<IssuePanel>,
    overview: Entity<IssuePanel>,
    empty: Entity<IssuePanel>,
}

impl Render for Board {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let label = |text: &str| {
            div()
                .text_size(px(11.))
                .text_color(rgb(0x9a9a9a))
                .child(text.to_owned())
        };
        let mut faces = div().flex().flex_wrap().gap(px(18.)).items_end();
        let mut sidebar = div().flex().flex_col().gap(px(6.)).w(px(190.));
        for (index, mascot) in intern_mascots::MASCOTS.iter().enumerate() {
            let color = &intern_mascots::COLORS[(index * 3 + 4) % intern_mascots::COLORS.len()];
            let avatar = InternAvatar {
                mascot: mascot.id.into(),
                color: color.id.into(),
            };
            faces = faces.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(intern_avatar(&avatar, 64.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(6.))
                            .child(intern_avatar(&avatar, 40.))
                            .child(intern_avatar(&avatar, 16.)),
                    )
                    .child(label(mascot.name)),
            );
            sidebar = sidebar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .text_color(rgb(0xd8d8d8))
                    .child(intern_avatar(&avatar, 16.))
                    .child(format!("{} Intern", mascot.name)),
            );
        }
        let picture = &self.picture;
        faces = faces.child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .child(intern_face(picture, 64.))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(6.))
                        .child(intern_face(picture, 40.))
                        .child(intern_face(picture, 16.)),
                )
                .child(label("Own image")),
        );
        sidebar = sidebar.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .text_color(rgb(0xd8d8d8))
                .child(intern_face(picture, 16.))
                .child("Photo Intern"),
        );
        let header = |face: InternFace, name: &str| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .p(px(12.))
                .w(px(300.))
                .bg(rgb(0x141414))
                .border_1()
                .border_color(rgb(0x262626))
                .rounded(px(8.))
                .child(intern_face(&face, 40.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(15.))
                                .text_color(rgb(0xf0f0f0))
                                .child(name.to_owned()),
                        )
                        .child(label("Active · 2 threads")),
                )
        };
        let headers = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(header(
                InternFace::mascot(InternAvatar {
                    mascot: "hex".into(),
                    color: "teal".into(),
                }),
                "Release",
            ))
            .child(header(picture.clone(), "Photo Intern"))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(person_avatar("Sam", 24.))
                    .child(unassigned_avatar(16.)),
            );
        // Every mood on one mascot, at header and sidebar size.
        let mut moods = div().flex().gap(px(22.)).items_end();
        for (mood, name) in [
            Mood::Awake,
            Mood::Working,
            Mood::Delegating,
            Mood::NeedsYou,
            Mood::Blocked,
            Mood::Done,
            Mood::Resting,
            Mood::Offline,
        ]
        .map(|mood| (mood, mood.label()))
        {
            let face = InternFace::mascot(InternAvatar {
                mascot: "bolt".into(),
                color: "violet".into(),
            })
            .with_mood(mood);
            moods = moods.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(6.))
                            .child(intern_face(&face, 64.))
                            .child(intern_face(&face, 16.)),
                    )
                    .child(label(name)),
            );
        }
        let faces = div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .gap(px(28.))
                    .items_start()
                    .child(faces)
                    .child(sidebar)
                    .child(headers),
            )
            .child(moods);
        let panel = |child: Entity<IssuePanel>| {
            div()
                .w(px(520.))
                .p(px(16.))
                .bg(rgb(0x101010))
                .border_1()
                .border_color(rgb(0x262626))
                .child(child)
        };
        div()
            .size_full()
            .bg(rgb(0x0b0b0b))
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(faces)
            .child(
                div()
                    .flex()
                    .gap(px(20.))
                    .items_start()
                    .child(panel(self.issues.clone()))
                    .child(panel(self.overview.clone()))
                    .child(panel(self.empty.clone())),
            )
    }
}

struct Discussion(Entity<IssuePanel>);
impl Render for Discussion {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x101010))
            .p(px(16.))
            .child(self.0.clone())
    }
}

fn discussion() -> Intern {
    let mut task = issue(
        1,
        "Check queued uploads after reconnect",
        InternIssueStatus::InProgress,
        true,
        false,
    );
    task.details.description =
        "Verify that a dropped connection never sends the same file twice.".into();
    let now = chrono::Utc::now().timestamp_millis();
    let message = |id: &str, text: &str, worker: bool, age: i64| InternIssueActivity {
        id: id.into(),
        actor: worker.then(|| "intern-worker-1".into()),
        kind: if worker { "workerReport" } else { "comment" }.into(),
        text: text.into(),
        created_at: now - age * 60_000,
        reply_to: (id != "first").then(|| "first".into()),
        delivery: None,
        thread: None,
        changes: vec![],
    };
    task.activity = vec![
        message(
            "first",
            "The upload resumed once after reconnecting. The checksum matched.",
            true,
            9,
        ),
        message(
            "question",
            "What happens if I restart the app offline?",
            false,
            5,
        ),
        message(
            "update",
            "The file stays queued. I’m checking whether the retry count survives a restart.",
            true,
            2,
        ),
    ];
    sample_intern(vec![task], 1)
}

fn main() -> anyhow::Result<()> {
    let output = PathBuf::from(std::env::args().nth(1).expect("capture directory"));
    std::fs::create_dir_all(&output)?;
    let failure = std::sync::Arc::new(std::sync::Mutex::new(None));
    let result = failure.clone();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_base::init(cx);
            let issues = vec![
                issue(
                    1,
                    "Staging: test access mode and queued files on a new image",
                    InternIssueStatus::InProgress,
                    true,
                    false,
                ),
                issue(
                    2,
                    "Web app sends cloud chat files straight to the computer",
                    InternIssueStatus::Blocked,
                    true,
                    false,
                ),
                issue(
                    3,
                    "Pick the staging machine image to test",
                    InternIssueStatus::NeedsYou,
                    false,
                    false,
                ),
                issue(
                    4,
                    "Queue edits and the history window send files",
                    InternIssueStatus::InReview,
                    true,
                    true,
                ),
                issue(
                    5,
                    "Keep the private key out of computers and workloads",
                    InternIssueStatus::InReview,
                    true,
                    true,
                ),
                issue(
                    6,
                    "Remove the old upload path",
                    InternIssueStatus::Done,
                    true,
                    false,
                ),
            ];
            let board = sample_intern(issues, 3);
            let states = [
                ("intern-worker-1".to_owned(), ThreadState::Working),
                ("intern-worker-2".to_owned(), ThreadState::NeedsYou),
            ]
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(12.), px(30.)),
                            size(px(1660.), px(900.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        let make = |intern: Intern, overview: bool, cx: &mut gpui::App| {
                            let states = states.clone();
                            cx.new(|cx| {
                                let mut panel = IssuePanel::desktop(intern, overview);
                                panel.thread_states(states, cx);
                                panel
                            })
                        };
                        let issues = make(board.clone(), false, cx);
                        let overview = make(board.clone(), true, cx);
                        let empty = make(sample_intern(vec![], 0), true, cx);
                        cx.new(|_| Board {
                            picture: InternFace {
                                avatar: InternAvatar {
                                    mascot: "bolt".into(),
                                    color: "coral".into(),
                                },
                                image: Some(sample_photo().into()),
                                mood: Default::default(),
                            },
                            issues,
                            overview,
                            empty,
                        })
                    },
                )
                .unwrap();
            cx.activate(true);
            cx.spawn(async move |cx| {
                let run: anyhow::Result<()> = async {
                    pause(cx).await;
                    capture(window.into(), cx, &output.join("interns.png")).await?;
                    // A frame sequence of the idle loop. Each capture redraws,
                    // so frames land wherever the shared clock is.
                    if std::env::var_os("INTERN_FRAMES").is_some() {
                        for frame in 0..24 {
                            // A pointer circling the mascot strip, so the
                            // clip shows heads and eyes following it.
                            let turn = frame as f32 / 24. * std::f32::consts::TAU;
                            let at = gpui::point(
                                px(520. + 480. * turn.cos()),
                                px(110. + 160. * turn.sin()),
                            );
                            cx.update(|cx| {
                                zuse_viewport::intern_avatar::fixture_point_at(Some(at), cx)
                            });
                            capture(
                                window.into(),
                                cx,
                                &output.join(format!("idle-{frame:02}.png")),
                            )
                            .await?;
                        }
                    }
                    let detail = cx.open_window(
                        WindowOptions {
                            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                gpui::point(px(20.), px(30.)),
                                size(px(520.), px(840.)),
                            ))),
                            ..Default::default()
                        },
                        |_, cx| {
                            let issue = cx.new(|cx| {
                                let mut panel = IssuePanel::desktop(discussion(), false);
                                panel.show_issue("issue-1".into(), cx);
                                panel
                            });
                            cx.new(|_| Discussion(issue))
                        },
                    )?;
                    window.update(cx, |_, w, _| w.remove_window())?;
                    pause(cx).await;
                    capture(detail.into(), cx, &output.join("discussion.png")).await?;
                    // Release any focused text input before quitting the fixture.
                    detail.update(cx, |view, _, cx| {
                        view.0.update(cx, |panel, cx| panel.show_list(cx));
                    })?;
                    pause(cx).await;
                    Ok(())
                }
                .await;
                if let Err(error) = run {
                    *failure.lock().unwrap() = Some(format!("{error:#}"));
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    if let Some(error) = result.lock().unwrap().take() {
        anyhow::bail!(error);
    }
    Ok(())
}
