//! Native visual evidence for the Zapper panel inside the production shell,
//! with an isolated engine and seeded offline data. No agent messages are
//! sent. Usage: `zapper-panel-fixture <capture directory> chat working question approval experimental`.
use gpui::{AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use std::{path::PathBuf, sync::Arc, time::Duration};
use zuse_protocol::zappers::*;
use zuse_ui::*;

async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn capture(
    window: gpui::AnyWindowHandle,
    cx: &mut AsyncApp,
    directory: &std::path::Path,
    name: &str,
) -> anyhow::Result<()> {
    window.update(cx, |_, w, cx| {
        w.refresh();
        w.draw(cx).clear();
    })?;
    pause(cx, 400).await;
    if cfg!(target_os = "macos") {
        return window.update(cx, |_, w, cx| {
            w.draw(cx).clear();
            w.render_to_image()?
                .save(directory.join(format!("{name}.png")))?;
            Ok(())
        })?;
    }
    let status = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/private-secrets-fixture/capture.py"
        ))
        .arg(std::process::id().to_string())
        .arg(directory.join(format!("{name}.png")))
        .status()?;
    anyhow::ensure!(status.success(), "fixture window capture failed");
    Ok(())
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

const COORDINATOR: &str = "zapper-release-0";
const WORKER: &str = "zapper-worker-deploy";
/// `ZAPPER_FIXTURE_SHOTS=1` threads besides `WORKER` (working): queued,
/// failed and finished, with the chat titles they show.
const SHOT_THREADS: [(&str, &str); 3] = [
    ("zapper-worker-queued", "Rebuild the base image"),
    ("zapper-worker-failed", "Run the staging smoke test"),
    ("zapper-worker-done", "Tidy the release notes"),
];

fn shots() -> bool {
    std::env::var_os("ZAPPER_FIXTURE_SHOTS").is_some()
}

/// The Overview's seeded work for `ZAPPER_FIXTURE_SHOTS`: two issues and a
/// decision waiting on the owner, live and finished threads, open and done
/// issues.
fn shot_issues() -> Vec<ZapperIssue> {
    let mut asked = issue(
        26,
        "Zapper Overview: Needs you section",
        ZapperIssueStatus::NeedsYou,
    );
    asked.details.priority = ZapperIssuePriority::Urgent;
    let mut review = issue(
        28,
        "Cleaner PR tab and feedback actions",
        ZapperIssueStatus::NeedsYou,
    );
    review.updated_at -= 4 * 86_400_000;
    review.details.priority = ZapperIssuePriority::Normal;
    let mut deploy = issue(
        21,
        "Deploy the Solid web client",
        ZapperIssueStatus::InProgress,
    );
    deploy.details.owner = Some(ZapperIssueOwner::Thread {
        chat_id: WORKER.into(),
    });
    deploy.threads = vec![WORKER.into()];
    let mut image = issue(22, "Rebuild the base image", ZapperIssueStatus::Todo);
    image.details.owner = Some(ZapperIssueOwner::Zapper);
    image.threads = vec![SHOT_THREADS[0].0.into()];
    let mut smoke = issue(23, "Staging smoke test", ZapperIssueStatus::Blocked);
    smoke.details.owner = Some(ZapperIssueOwner::Zapper);
    smoke.threads = vec![SHOT_THREADS[1].0.into()];
    let mut notes = issue(19, "Tidy the release notes", ZapperIssueStatus::Done);
    notes.threads = vec![SHOT_THREADS[2].0.into()];
    vec![asked, review, deploy, image, smoke, notes]
}

/// `ZAPPER_FIXTURE_CONVERSATION=1`: an issue shared by the Zapper and one
/// thread, answered by the person, with replies, quiet events and delivery
/// states, shaped like what the engine stores. `=error` adds a held reply,
/// `=queued` one waiting for the thread's turn to end.
fn conversation(now: i64, mode: &str) -> ZapperIssue {
    let at = |minutes: i64| now - minutes * 60_000;
    let change = |field: &str, before: Option<&str>, after: Option<&str>| ZapperIssueChange {
        field: field.into(),
        before: before.map(Into::into),
        after: after.map(Into::into),
    };
    let entry =
        |id: &str, actor: Option<&str>, minutes: i64, kind: &str, text: &str| ZapperIssueActivity {
            actor: actor.map(Into::into),
            id: id.into(),
            created_at: at(minutes),
            kind: kind.into(),
            text: text.into(),
            ..Default::default()
        };
    let delivered = |reply: &str| ZapperIssueDelivery {
        chat_id: WORKER.into(),
        state: ZapperIssueDeliveryState::Answered,
        detail: None,
        reply: Some(reply.into()),
    };
    let mut activity = vec![
        entry(
            "created",
            Some(COORDINATOR),
            50,
            "created",
            "Created the issue",
        ),
        ZapperIssueActivity {
            changes: vec![
                change("thread", None, Some(WORKER)),
                change("owner", Some("zapper"), Some(WORKER)),
                change("status", Some("todo"), Some("inProgress")),
            ],
            ..entry(
                "delegate",
                Some(COORDINATOR),
                49,
                "thread",
                &format!("Started thread {WORKER} · In progress"),
            )
        },
        ZapperIssueActivity {
            changes: vec![change("priority", Some("normal"), Some("high"))],
            ..entry(
                "priority",
                Some(COORDINATOR),
                48,
                "updated",
                "Priority changed to High",
            )
        },
        ZapperIssueActivity {
            thread: Some(WORKER.into()),
            changes: vec![
                change("owner", Some(WORKER), Some("user")),
                change("status", Some("inProgress"), Some("needsYou")),
            ],
            ..entry(
                "ask",
                Some(COORDINATOR),
                30,
                "question",
                "Should code.zuse.sh connect to engines through the same-origin proxy (A) or with T3-style tokens (B)?\n\nRecommendation: B, so the app needs no proxy.",
            )
        },
        ZapperIssueActivity {
            delivery: Some(delivered("report-1")),
            ..entry(
                "comment-1",
                None,
                9,
                "comment",
                "btw both solid and main landing will be different dude, solid js will be code.zuse.sh and landing will be zuse.sh",
            )
        },
        ZapperIssueActivity {
            reply_to: Some("comment-1".into()),
            ..entry(
                "report-1",
                Some(WORKER),
                8,
                "workerReport",
                "Worker update\nGot it: code.zuse.sh for the Solid app, zuse.sh for the landing page. I'll build the Cloudflare deploy for code.zuse.sh now: a Worker with static assets, SPA fallback, caching, the current security headers, and a deploy workflow from main.",
            )
        },
        ZapperIssueActivity {
            delivery: Some(delivered("report-2")),
            ..entry("comment-2", None, 4, "comment", "yeah basically b")
        },
        ZapperIssueActivity {
            reply_to: Some("comment-2".into()),
            ..entry(
                "report-2",
                Some(WORKER),
                3,
                "workerReport",
                "Worker update\nB it is. I'll split it in two:\n1. The Cloudflare deploy for code.zuse.sh, one PR with no app changes.\n2. A short scope for the token-based connection before anything gets built.\nBoth will be posted here.",
            )
        },
        ZapperIssueActivity {
            changes: vec![change("status", Some("needsYou"), Some("inProgress"))],
            ..entry(
                "moved",
                Some(COORDINATOR),
                2,
                "updated",
                "Status changed to In progress",
            )
        },
        ZapperIssueActivity {
            changes: vec![change("owner", Some("user"), Some(WORKER))],
            ..entry(
                "assigned",
                Some(COORDINATOR),
                2,
                "updated",
                &format!("Owner: {WORKER}"),
            )
        },
        entry(
            "summary",
            Some(COORDINATOR),
            1,
            "comment",
            &format!(
                "Swaraj picked B: a standalone app on code.zuse.sh that connects to engines with tokens. {WORKER} is building the Cloudflare deploy PR first, and will write the scope for the cross-origin connection work before building any of it."
            ),
        ),
    ];
    if mode == "error" || mode == "queued" {
        let (state, detail) = if mode == "error" {
            (
                ZapperIssueDeliveryState::Held,
                Some("You stopped this thread. Continue it from its conversation first".into()),
            )
        } else {
            (ZapperIssueDeliveryState::Queued, None)
        };
        activity.push(ZapperIssueActivity {
            delivery: Some(ZapperIssueDelivery {
                chat_id: WORKER.into(),
                state,
                detail,
                reply: None,
            }),
            reply_to: Some("report-2".into()),
            ..entry(
                "comment-3",
                None,
                0,
                "comment",
                "Also add a preview deploy for pull requests",
            )
        });
    }
    ZapperIssue {
        id: "issue-21".into(),
        number: 21,
        details: ZapperIssueDetails {
            title: "Deploy the Solid web client on Cloudflare".into(),
            description: "Serve apps/web-solid at code.zuse.sh, separate from the zuse.sh landing page.".into(),
            status: ZapperIssueStatus::InProgress,
            priority: ZapperIssuePriority::High,
            assigned: true,
            owner: Some(ZapperIssueOwner::Thread { chat_id: WORKER.into() }),
            done_criteria: "code.zuse.sh serves the Solid app from main with SPA fallback and security headers.".into(),
            ..Default::default()
        },
        created_at: at(50),
        updated_at: at(1),
        threads: vec![WORKER.into()],
        pull_requests: vec![],
        activity,
    }
}

fn issue(number: u32, title: &str, status: ZapperIssueStatus) -> ZapperIssue {
    let now = chrono::Utc::now().timestamp_millis();
    ZapperIssue {
        id: format!("issue-{number}"),
        number,
        details: ZapperIssueDetails {
            title: title.into(),
            description: "Make the flow work end to end and verify it on staging.".into(),
            status,
            priority: ZapperIssuePriority::High,
            assigned: true,
            owner: Some(ZapperIssueOwner::User),
            done_criteria: "Works end to end on staging with a passing smoke test.".into(),
            ..Default::default()
        },
        created_at: now - 54_000_000,
        updated_at: now - i64::from(number) * 3_600_000,
        threads: vec![],
        pull_requests: vec![],
        activity: vec![],
    }
}

fn sample_zapper(device: &str) -> Zapper {
    Zapper {
        id: "release".into(),
        revision: 4,
        activity_revision: 0,
        config: ZapperConfig {
            name: "Release".into(),
            purpose: "Keep staging healthy and ship the cloud chat work.".into(),
            home_device_id: device.into(),
            repositories: vec![],
            coordinator_model: ZapperModel {
                harness: "claude-code".into(),
                model: None,
                model_options: Default::default(),
            },
            worker_device_id: device.into(),
            max_concurrent_workers: 3,
            max_followups: 3,
            avatar: Some(ZapperAvatar {
                mascot: "bolt".into(),
                color: "violet".into(),
            }),
            weekly_review: false,
            auto_memory: true,
            collaborators: vec![],
            avatar_image: None,
        },
        status: ZapperStatus::Active,
        coordinator_chat_id: COORDINATOR.into(),
        previous_coordinator_chats: vec![],
        workers: match std::env::var("ZAPPER_FIXTURE_CONVERSATION") {
            Err(_) if shots() => std::iter::once(WORKER)
                .chain(SHOT_THREADS.iter().map(|(id, _)| *id))
                .map(|id| ZapperWorker {
                    chat_id: id.into(),
                    device_id: device.into(),
                    space_id: "web".into(),
                    objective: id.into(),
                    followups: 0,
                    queue_position: (id == SHOT_THREADS[0].0).then_some(1),
                })
                .collect(),
            Ok(_) => vec![ZapperWorker {
                chat_id: WORKER.into(),
                device_id: device.into(),
                space_id: "web".into(),
                objective: "Deploy the Solid web client on Cloudflare".into(),
                followups: 0,
                queue_position: None,
            }],
            Err(_) => vec![],
        },
        decisions: vec![ZapperDecision {
            id: "decision-1".into(),
            worker_chat_id: None,
            question: "Rebuild the base image before the release?".into(),
            answer: None,
        }],
        issues: if let Ok(mode) = std::env::var("ZAPPER_FIXTURE_CONVERSATION") {
            vec![conversation(chrono::Utc::now().timestamp_millis(), &mode)]
        } else if shots() {
            shot_issues()
        } else {
            vec![
                {
                    let mut asked = issue(6, "Improve Zappers", ZapperIssueStatus::NeedsYou);
                    asked.activity.push(ZapperIssueActivity {
                        actor: Some("Release".into()),
                        id: "question-1".into(),
                        created_at: asked.created_at,
                        kind: "question".into(),
                        text: "Should the Overview list only what waits on you?".into(),
                        ..Default::default()
                    });
                    asked
                },
                issue(7, "Zapper panel: closable tabs", ZapperIssueStatus::Todo),
            ]
        },
        folder_ids: None,
        folders: vec![
            "handoffs".into(),
            "handoffs/design-references".into(),
            "reports".into(),
        ],
    }
}

/// `ZAPPER_FIXTURE_LIST=1` fills the sidebar like an account with several
/// Zappers: a blank one, one that is paused and one with long replies.
fn list() -> bool {
    std::env::var_os("ZAPPER_FIXTURE_LIST").is_some()
}

fn seed_list(zappers: &mut Vec<Zapper>, chats: &mut Vec<zuse_protocol::Chat>) {
    let base = zappers[0].clone();
    for (id, name, message, status, ago) in [
        (
            "seo",
            "seo agent",
            Some("**Set up.** I'll watch [signups](https://example.com) each morning"),
            ZapperStatus::Active,
            12,
        ),
        (
            "cmo",
            "CMO · Chief Marketing Officer",
            Some("Here are today's 4 feature ideas, sorted by reach"),
            ZapperStatus::Active,
            60 * 5,
        ),
        (
            "intel",
            "Market research",
            Some("Three new pricing pages changed"),
            ZapperStatus::Paused,
            60 * 26,
        ),
        ("luffy", "luffy", None, ZapperStatus::Active, 60 * 24 * 12),
    ] {
        let mut zapper = base.clone();
        zapper.id = id.into();
        zapper.config.name = name.into();
        zapper.config.purpose.clear();
        zapper.config.avatar = None;
        zapper.status = status;
        zapper.coordinator_chat_id = format!("zapper-{id}-0");
        zapper.workers.clear();
        zapper.decisions.clear();
        zapper.issues.clear();
        let mut chat = chats[0].clone();
        chat.id = zapper.coordinator_chat_id.clone();
        chat.last_message_preview = message.map(str::to_owned);
        chat.last_message_at = message.map(|_| chrono::Utc::now() - chrono::Duration::minutes(ago));
        chats.push(chat);
        zappers.push(zapper);
    }
}

fn files() -> Vec<ZapperFile> {
    let file = |path: &str, version, content: &str| ZapperFile {
        item_id: None,
        path: path.into(),
        version,
        content: content.into(),
        deleted: false,
    };
    vec![
        file(
            "AGENTS.md",
            2,
            "# Rules\n\n- Ask before opening pull requests that touch billing.\n- Keep threads to one issue each.",
        ),
        file(
            "handoffs/conversational-pr-research.md",
            1,
            "# Research\n\nNotes from the conversational review study.",
        ),
        file("handoffs/design-references/composer.md", 2, "# Composer"),
        file("handoffs/design-references/sidebar.md", 1, "# Sidebar"),
        file("reports/2026-11-26.md", 1, "# Weekly report"),
        file("INSTRUCTIONS.md", 2, "I keep the release train moving."),
        file(
            "DIGEST.md",
            2,
            "# Digest: Release (2026-11-20)\n\n- Staging is healthy.\n- **Two** issues are open; one needs you.\n\n## Next\n\n1. Ship the panel tabs.\n2. Rebuild the base image.",
        ),
        file("NOTES.md", 1, "# Notes\n\nKeep threads small and verified."),
        file(
            "WORKERS.md",
            3,
            "# Workers / decisions log\n\n- panel-tabs: running",
        ),
    ]
}

fn conversation_frame(device: &str, step: &str) -> anyhow::Result<zuse_doc::TranscriptFrame> {
    use serde_json::json;
    use zuse_protocol::ToolCall;
    let at = chrono::Utc::now().timestamp_millis();
    let mut entries = vec![
        json!({"id":"question","role":"user","createdAt":at - 180000,"deviceId":device,
            "parts":[{"id":"message","kind":"text","text":"How did the staging checks go?"}]}),
        json!({"id":"report","role":"assistant","createdAt":at - 120000,"deviceId":device,"status":"complete",
        "parts":[
            {"id":"read","kind":"tool","call":ToolCall::ReadFile {path:"release.md".into()},"resolved":true,"isError":false,"output":"Run the staging smoke tests before release."},
            {"id":"test","kind":"tool","call":ToolCall::Exec {command:"bun test staging".into()},"resolved":true,"isError":false,"output":"24 passed, 0 failed"},
            {"id":"text","kind":"text","text":"All 24 checks passed. **Staging is ready** for the next release."},
            {"id":"summary","kind":"uiBlock","spec":r#"root = BarChart("Passing checks", [{label: "API", value: 12}, {label: "Web", value: 8}, {label: "Desktop", value: 4}], "")"#}
        ]}),
    ];
    if step == "approval" {
        entries.push(json!({"id":"approval","role":"assistant","createdAt":at - 5000,"deviceId":device,"status":"streaming",
            "parts":[{"id":"request","kind":"input","requestId":"build","resolved":false,
                "questions":[{"id":"build","header":"Build","question":"Run the release build?",
                    "options":["Allow once","Deny"],"multiSelect":false,"multiline":false,
                    "approvalPrompt":{"action":{"kind":"command","command":"cargo build --release"},"allowLabel":"Allow once","denyLabel":"Deny"}}]}]}));
    }
    if step == "question" {
        entries.push(json!({"id":"release","role":"assistant","createdAt":at - 5000,"deviceId":device,"status":"streaming",
            "parts":[{"id":"rollout","kind":"input","requestId":"release-plan","resolved":false,
                "questions":[{"id":"rollout","header":"Rollout","question":"How should we roll out the release?",
                    "options":["Start with the beta group","Roll out to everyone","Hold until Monday"],"multiSelect":false,"multiline":false}]}]}));
    }
    if step == "working" {
        entries.push(
            json!({"id":"follow-up","role":"user","createdAt":at - 10000,"deviceId":device,
            "parts":[{"id":"message","kind":"text","text":"Please check the release build too."}]}),
        );
        entries.push(json!({"id":"building","role":"assistant","createdAt":at - 5000,"deviceId":device,"status":"streaming",
            "parts":[{"id":"build","kind":"tool","call":ToolCall::Exec {command:"cargo build --release".into()},"resolved":false,"isError":false}]}));
    }
    Ok(zuse_doc::TranscriptFrame::Reset {
        reset: serde_json::from_value(json!(entries))?,
    })
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let output = PathBuf::from(std::env::args().nth(1).expect("output directory"));
    let steps: Vec<String> = std::env::args().skip(2).collect();
    std::fs::create_dir_all(&output)?;
    let temp = tempfile::tempdir()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(16 * 1024 * 1024)
        .build()?;
    let core = runtime.block_on(async {
        zuse_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(zuse_engine::default_registry()),
            zuse_protocol::HarnessId::ClaudeCode,
            None,
        )
    })?;
    core.workspace
        .create_chat(COORDINATOR, None, Some(&core.device_id), None, None)?;
    core.workspace.rename_chat(COORDINATOR, "Release")?;
    core.workspace
        .create_chat(WORKER, None, Some(&core.device_id), None, None)?;
    core.workspace.rename_chat(
        WORKER,
        "Deploy Solid web client (apps/web-solid) on Cloudflare",
    )?;
    if shots() {
        for (id, title) in SHOT_THREADS {
            core.workspace
                .create_chat(id, None, Some(&core.device_id), None, None)?;
            core.workspace.rename_chat(id, title)?;
        }
    }
    let ipc_port = port();
    let _ipc = runtime.block_on(zuse_engine::serve_ipc(ipc_port, core.rpc_service()))?;
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let boot = EngineBootConfig {
        target: None,
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: zuse_protocol::HarnessId::ClaudeCode,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let chats = core.workspace.read_chats()?;
    let device = core.device_id.clone();
    let failure = Arc::new(std::sync::Mutex::new(None));
    let result = failure.clone();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            gpui_base::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.onboarding_completed = true;
            if steps.first().is_none_or(|step| step != "experimental") {
                settings.experimental_zappers.insert(format!("device:{device}"));
            }
            settings::init(settings.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family.clone(),
                settings.ui_font_size,
                settings.terminal_font_family.clone(),
                settings.terminal_font_size,
                settings.code_font_family.clone(),
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data.clone(), cx);
            appearance::init(
                // ZAPPER_FIXTURE_LIGHT captures the light theme.
                if std::env::var_os("ZAPPER_FIXTURE_LIGHT").is_some() {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            history::init(
                settings.git_history_columns,
                settings.git_history_column_widths,
                settings.git_history_column_order,
                settings.git_history_author_display,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            terminal::panel::init(cx);
            app_menus::init(cx);
            let zapper = sample_zapper(&device);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.fixture_attachment_engine(handle);
                s.auth = Some(zuse_protocol::AuthState::SignedOut);
                s.connection = zuse_protocol::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(zuse_protocol::WorkspaceScope::Development);
                s.local_device_id = Some(device.clone());
                s.devices = vec![serde_json::from_value(serde_json::json!({"id":device,"name":"This device","platform":std::env::consts::OS,"lastSeenAt":null})).unwrap()];
                s.chats = chats;
                s.zappers = vec![zapper];
                if list() {
                    seed_list(&mut s.zappers, &mut s.chats);
                }
                // The worker reports a fresh running turn, as a live session would.
                if std::env::var("ZAPPER_FIXTURE_CONVERSATION").is_ok() || shots() {
                    let session = |chat: &str, status: &str| serde_json::from_value(serde_json::json!({
                        "chatId": chat, "deviceId": device, "status": status,
                        "startedAt": chrono::Utc::now().to_rfc3339(), "updatedAt": chrono::Utc::now().to_rfc3339(),
                        "runningSubagents": 0, "backgroundTasks": []
                    })).unwrap();
                    s.sessions = vec![session(WORKER, "working")];
                    if shots() {
                        s.sessions.push(session(SHOT_THREADS[1].0, "errored"));
                    }
                }
                // The failed and finished threads ran a turn before they settled.
                if shots() {
                    let at = chrono::Utc::now() - chrono::Duration::hours(3);
                    for chat in &mut s.chats {
                        if chat.id == SHOT_THREADS[1].0 || chat.id == SHOT_THREADS[2].0 {
                            chat.last_message_at = Some(at);
                        }
                    }
                }
                s.selected_chat = Some(COORDINATOR.into());
                s.auto_selected = true;
                // A settled account, which saved logins and cards wait for.
                s.apply_cloud_account(serde_json::json!({"user":null}));
                s.chats_synced = true;
                s.spaces_synced = true;
                s
            });
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(20.), px(40.)),
                            // ZAPPER_FIXTURE_WIDTH captures a narrower window.
                            size(
                                px(std::env::var("ZAPPER_FIXTURE_WIDTH")
                                    .ok()
                                    .and_then(|w| w.parse().ok())
                                    .unwrap_or(1180.)),
                                px(std::env::var("ZAPPER_FIXTURE_HEIGHT")
                                    .ok()
                                    .and_then(|h| h.parse().ok())
                                    .unwrap_or(820.)),
                            ),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            state.update(cx, |_, cx| cx.notify());
            // No activation: the capture reads this window only, and the
            // fixture must not take keyboard focus from the desktop.
            cx.spawn(async move |cx| {
                let run: anyhow::Result<()> = async {
                    pause(cx, 1500).await;
                    for step in &steps {
                        if matches!(step.as_str(), "chat" | "working" | "question" | "approval") {
                            let working = step == "working";
                            let frame = conversation_frame(&device, step)?;
                            state.update(cx, |s, cx| {
                                s.zappers = vec![sample_zapper(&device)];
                                s.sessions.retain(|session| session.chat_id != COORDINATOR);
                                if working {
                                    s.zappers[0].decisions.clear();
                                    let now = chrono::Utc::now().to_rfc3339();
                                    s.sessions.push(serde_json::from_value(serde_json::json!({
                                        "chatId":COORDINATOR, "deviceId":device, "status":"working",
                                        "startedAt":now, "updatedAt":now, "runningSubagents":0, "backgroundTasks":[]
                                    })).unwrap());
                                }
                                s.receive_transcript_frame(frame, cx).unwrap();
                                cx.notify();
                            });
                        }
                        window.update(cx, |s, _, cx| s.fixture_zapper_panel(files(), step, cx))?;
                        pause(cx, 900).await;
                        window.update(cx, |s, _, cx| s.fixture_zapper_settle(step, cx))?;
                        if step == "drive-keyboard" {
                            // Out of a nested file, close its folder, up to
                            // handoffs, then F2 to rename or move it.
                            window.update(cx, |s, window, cx| s.fixture_zapper_tree_focus(window, cx))?;
                            pause(cx, 200).await;
                            let any: gpui::AnyWindowHandle = window.into();
                            for key in ["left", "left", "up", "f2"] {
                                any.update(cx, |_, window, cx| {
                                    window.dispatch_event(
                                        gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                                            keystroke: gpui::Keystroke::parse(key).unwrap(),
                                            is_held: false,
                                            prefer_character_input: false,
                                        }),
                                        cx,
                                    );
                                })?;
                                pause(cx, 150).await;
                            }
                        }
                        pause(cx, 300).await;
                        capture(window.into(), cx, &output, step).await?;
                    }
                    Ok(())
                }
                .await;
                if let Err(error) = run {
                    eprintln!("Zapper panel fixture failed: {error:#}");
                    *result.lock().unwrap() = Some(format!("{error:#}"));
                }
                let _ = window.update(cx, |_, w, _| w.remove_window());
                pause(cx, 100).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    if let Some(error) = failure.lock().unwrap().take() {
        anyhow::bail!(error);
    }
    Ok(())
}
