//! Native visual evidence for the Intern panel inside the production shell,
//! with an isolated engine and seeded offline data. No agent messages are
//! sent. Usage: `intern-panel-fixture <capture directory> chat working question approval experimental`.
use gpui::{AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use std::{path::PathBuf, sync::Arc, time::Duration};
use zuse_protocol::interns::*;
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

const COORDINATOR: &str = "intern-release-0";
const WORKER: &str = "intern-worker-deploy";
/// `INTERN_FIXTURE_SHOTS=1` threads besides `WORKER` (working): queued,
/// failed and finished, with the chat titles they show.
const SHOT_THREADS: [(&str, &str); 3] = [
    ("intern-worker-queued", "Rebuild the base image"),
    ("intern-worker-failed", "Run the staging smoke test"),
    ("intern-worker-done", "Tidy the release notes"),
];

fn shots() -> bool {
    std::env::var_os("INTERN_FIXTURE_SHOTS").is_some()
}

/// The Overview's seeded work for `INTERN_FIXTURE_SHOTS`: two issues and a
/// decision waiting on the owner, live and finished threads, open and done
/// issues.
fn shot_issues() -> Vec<InternIssue> {
    let mut asked = issue(
        26,
        "Intern Overview: Needs you section",
        InternIssueStatus::NeedsYou,
    );
    asked.details.priority = InternIssuePriority::Urgent;
    let mut review = issue(
        28,
        "Cleaner PR tab and feedback actions",
        InternIssueStatus::NeedsYou,
    );
    review.updated_at -= 4 * 86_400_000;
    review.details.priority = InternIssuePriority::Normal;
    let mut deploy = issue(
        21,
        "Deploy the Solid web client",
        InternIssueStatus::InProgress,
    );
    deploy.details.owner = Some(InternIssueOwner::Thread {
        chat_id: WORKER.into(),
    });
    deploy.threads = vec![WORKER.into()];
    let mut image = issue(22, "Rebuild the base image", InternIssueStatus::Todo);
    image.details.owner = Some(InternIssueOwner::Intern);
    image.threads = vec![SHOT_THREADS[0].0.into()];
    let mut smoke = issue(23, "Staging smoke test", InternIssueStatus::Blocked);
    smoke.details.owner = Some(InternIssueOwner::Intern);
    smoke.threads = vec![SHOT_THREADS[1].0.into()];
    let mut notes = issue(19, "Tidy the release notes", InternIssueStatus::Done);
    notes.threads = vec![SHOT_THREADS[2].0.into()];
    vec![asked, review, deploy, image, smoke, notes]
}

/// `INTERN_FIXTURE_CONVERSATION=1`: an issue shared by the Intern and one
/// thread, answered by the person, with replies, quiet events and delivery
/// states, shaped like what the engine stores. `=error` adds a held reply,
/// `=queued` one waiting for the thread's turn to end.
fn conversation(now: i64, mode: &str) -> InternIssue {
    let at = |minutes: i64| now - minutes * 60_000;
    let change = |field: &str, before: Option<&str>, after: Option<&str>| InternIssueChange {
        field: field.into(),
        before: before.map(Into::into),
        after: after.map(Into::into),
    };
    let entry =
        |id: &str, actor: Option<&str>, minutes: i64, kind: &str, text: &str| InternIssueActivity {
            actor: actor.map(Into::into),
            id: id.into(),
            created_at: at(minutes),
            kind: kind.into(),
            text: text.into(),
            ..Default::default()
        };
    let delivered = |reply: &str| InternIssueDelivery {
        chat_id: WORKER.into(),
        state: InternIssueDeliveryState::Answered,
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
        InternIssueActivity {
            changes: vec![
                change("thread", None, Some(WORKER)),
                change("owner", Some("intern"), Some(WORKER)),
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
        InternIssueActivity {
            changes: vec![change("priority", Some("normal"), Some("high"))],
            ..entry(
                "priority",
                Some(COORDINATOR),
                48,
                "updated",
                "Priority changed to High",
            )
        },
        InternIssueActivity {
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
        InternIssueActivity {
            delivery: Some(delivered("report-1")),
            ..entry(
                "comment-1",
                None,
                9,
                "comment",
                "btw both solid and main landing will be different dude, solid js will be code.zuse.sh and landing will be zuse.sh",
            )
        },
        InternIssueActivity {
            reply_to: Some("comment-1".into()),
            ..entry(
                "report-1",
                Some(WORKER),
                8,
                "workerReport",
                "Worker update\nGot it: code.zuse.sh for the Solid app, zuse.sh for the landing page. I'll build the Cloudflare deploy for code.zuse.sh now: a Worker with static assets, SPA fallback, caching, the current security headers, and a deploy workflow from main.",
            )
        },
        InternIssueActivity {
            delivery: Some(delivered("report-2")),
            ..entry("comment-2", None, 4, "comment", "yeah basically b")
        },
        InternIssueActivity {
            reply_to: Some("comment-2".into()),
            ..entry(
                "report-2",
                Some(WORKER),
                3,
                "workerReport",
                "Worker update\nB it is. I'll split it in two:\n1. The Cloudflare deploy for code.zuse.sh, one PR with no app changes.\n2. A short scope for the token-based connection before anything gets built.\nBoth will be posted here.",
            )
        },
        InternIssueActivity {
            changes: vec![change("status", Some("needsYou"), Some("inProgress"))],
            ..entry(
                "moved",
                Some(COORDINATOR),
                2,
                "updated",
                "Status changed to In progress",
            )
        },
        InternIssueActivity {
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
                InternIssueDeliveryState::Held,
                Some("You stopped this thread. Continue it from its conversation first".into()),
            )
        } else {
            (InternIssueDeliveryState::Queued, None)
        };
        activity.push(InternIssueActivity {
            delivery: Some(InternIssueDelivery {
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
    InternIssue {
        id: "issue-21".into(),
        number: 21,
        details: InternIssueDetails {
            title: "Deploy the Solid web client on Cloudflare".into(),
            description: "Serve apps/web-solid at code.zuse.sh, separate from the zuse.sh landing page.".into(),
            status: InternIssueStatus::InProgress,
            priority: InternIssuePriority::High,
            assigned: true,
            owner: Some(InternIssueOwner::Thread { chat_id: WORKER.into() }),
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

fn issue(number: u32, title: &str, status: InternIssueStatus) -> InternIssue {
    let now = chrono::Utc::now().timestamp_millis();
    InternIssue {
        id: format!("issue-{number}"),
        number,
        details: InternIssueDetails {
            title: title.into(),
            description: "Make the flow work end to end and verify it on staging.".into(),
            status,
            priority: InternIssuePriority::High,
            assigned: true,
            owner: Some(InternIssueOwner::User),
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

fn sample_intern(device: &str) -> Intern {
    Intern {
        id: "release".into(),
        revision: 4,
        activity_revision: 0,
        config: InternConfig {
            name: "Release".into(),
            purpose: "Keep staging healthy and ship the cloud chat work.".into(),
            home_device_id: device.into(),
            repositories: vec![],
            coordinator_model: InternModel {
                harness: "claude-code".into(),
                model: None,
                model_options: Default::default(),
            },
            worker_device_id: device.into(),
            max_concurrent_workers: 3,
            max_followups: 3,
            avatar: Some(InternAvatar {
                mascot: "bolt".into(),
                // INTERN_FIXTURE_COLOR shows another one behind the Overview.
                color: std::env::var("INTERN_FIXTURE_COLOR").unwrap_or_else(|_| "violet".into()),
            }),
            weekly_review: false,
            auto_memory: true,
            collaborators: vec![],
            // INTERN_FIXTURE_PICTURE is a small PNG it wears instead.
            avatar_image: std::env::var("INTERN_FIXTURE_PICTURE").ok().map(|path| {
                use base64::Engine as _;
                let png = std::fs::read(path).unwrap();
                format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(png)
                )
            }),
        },
        status: InternStatus::Active,
        coordinator_chat_id: COORDINATOR.into(),
        previous_coordinator_chats: vec![],
        workers: match std::env::var("INTERN_FIXTURE_CONVERSATION") {
            Err(_) if shots() => std::iter::once(WORKER)
                .chain(SHOT_THREADS.iter().map(|(id, _)| *id))
                .map(|id| InternWorker {
                    chat_id: id.into(),
                    device_id: device.into(),
                    space_id: "web".into(),
                    objective: id.into(),
                    followups: 0,
                    queue_position: (id == SHOT_THREADS[0].0).then_some(1),
                })
                .collect(),
            Ok(_) => vec![InternWorker {
                chat_id: WORKER.into(),
                device_id: device.into(),
                space_id: "web".into(),
                objective: "Deploy the Solid web client on Cloudflare".into(),
                followups: 0,
                queue_position: None,
            }],
            Err(_) => vec![],
        },
        decisions: vec![InternDecision {
            id: "decision-1".into(),
            worker_chat_id: None,
            question: "Rebuild the base image before the release?".into(),
            answer: None,
        }],
        issues: if let Ok(mode) = std::env::var("INTERN_FIXTURE_CONVERSATION") {
            vec![conversation(chrono::Utc::now().timestamp_millis(), &mode)]
        } else if shots() {
            shot_issues()
        } else {
            vec![
                {
                    let mut asked = issue(6, "Improve Interns", InternIssueStatus::NeedsYou);
                    asked.activity.push(InternIssueActivity {
                        actor: Some("Release".into()),
                        id: "question-1".into(),
                        created_at: asked.created_at,
                        kind: "question".into(),
                        text: "Should the Overview list only what waits on you?".into(),
                        ..Default::default()
                    });
                    asked
                },
                issue(7, "Intern panel: closable tabs", InternIssueStatus::Todo),
            ]
        },
        folder_ids: None,
        lead: None,
        folders: vec![
            "handoffs".into(),
            "handoffs/design-references".into(),
            "reports".into(),
        ],
    }
}

/// `INTERN_FIXTURE_LIST=1` fills the sidebar like an account with several
/// Interns: a blank one, one that is paused and one with long replies.
fn list() -> bool {
    std::env::var_os("INTERN_FIXTURE_LIST").is_some()
}

fn seed_list(interns: &mut Vec<Intern>, chats: &mut Vec<zuse_protocol::Chat>) {
    let base = interns[0].clone();
    for (id, name, message, status, ago) in [
        (
            "seo",
            "seo agent",
            Some("**Set up.** I'll watch [signups](https://example.com) each morning"),
            InternStatus::Active,
            12,
        ),
        (
            "cmo",
            "CMO · Chief Marketing Officer",
            Some("Here are today's 4 feature ideas, sorted by reach"),
            InternStatus::Active,
            60 * 5,
        ),
        (
            "intel",
            "Market research",
            Some("Three new pricing pages changed"),
            InternStatus::Paused,
            60 * 26,
        ),
        ("luffy", "luffy", None, InternStatus::Active, 60 * 24 * 12),
    ] {
        let mut intern = base.clone();
        intern.id = id.into();
        intern.config.name = name.into();
        intern.config.purpose.clear();
        intern.config.avatar = None;
        intern.status = status;
        intern.coordinator_chat_id = format!("intern-{id}-0");
        intern.workers.clear();
        intern.decisions.clear();
        intern.issues.clear();
        let mut chat = chats[0].clone();
        chat.id = intern.coordinator_chat_id.clone();
        chat.last_message_preview = message.map(str::to_owned);
        chat.last_message_at = message.map(|_| chrono::Utc::now() - chrono::Duration::minutes(ago));
        chats.push(chat);
        interns.push(intern);
    }
}

fn files() -> Vec<InternFile> {
    let now = chrono::Utc::now().timestamp_millis();
    // The Intern's own documents, newest first below them what was added.
    let file = |path: &str, version, content: &str| InternFile {
        path: path.into(),
        version,
        content: content.into(),
        ..Default::default()
    };
    let mut added = Vec::new();
    let mut add = |path: &str, title: &str, hours: i64| {
        added.push(InternFile {
            path: path.into(),
            version: 1,
            content: format!("# {title}\n\nWhat was found, and what to do about it."),
            updated_at: Some(now - hours * 3_600_000),
            ..Default::default()
        })
    };
    add("reports/2026-11-26.md", "Weekly report, 26 November", 2);
    add(
        "handoffs/conversational-pr-research.md",
        "Conversational review study",
        5,
    );
    add(
        "decisions/base-image.md",
        "Rebuild the base image weekly",
        26,
    );
    add(
        "handoffs/design-references/composer.md",
        "Composer references",
        30,
    );
    add(
        "handoffs/design-references/sidebar.md",
        "Sidebar references",
        52,
    );
    add("handoffs/release-checklist.md", "Release checklist", 3);
    add(
        "handoffs/panel-tabs.md",
        "Panel tabs, picked up from the last thread",
        75,
    );
    add(
        "handoffs/old-smoke-tests.md",
        "Smoke tests we stopped running",
        400,
    );
    add("runbooks/rollback.md", "Rolling back a release", 90);
    add("runbooks/hotfix.md", "Shipping a hotfix", 91);
    add("customers/interviews.md", "Customer interviews", 200);
    for week in 0..11 {
        add(
            &format!("reports/older/week-{:02}.md", 46 - week),
            &format!("Weekly report, week {}", 46 - week),
            170 + week * 168,
        );
    }
    let mut files = vec![
        file(
            "SOUL.md",
            3,
            "Calm and exact. Leads with the answer, then the evidence.\n\n- Says plainly when something is unverified.\n- Never pads an update. No news is one line.\n- Dry humour is fine, except when a release is on fire.",
        ),
        file(
            "MEMORY.md",
            2,
            "# Memory\n\nReleases go out on Tuesdays, after the smoke test.",
        ),
        file(
            "AGENTS.md",
            2,
            "# Rules\n\n- Ask before opening pull requests that touch billing.\n- Keep threads to one issue each.",
        ),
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
    ];
    files.extend(added);
    files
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
                settings.experimental_interns.insert(format!("device:{device}"));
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
                // INTERN_FIXTURE_LIGHT captures the light theme.
                if std::env::var_os("INTERN_FIXTURE_LIGHT").is_some() {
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
            let intern = sample_intern(&device);
            let state = cx.new(|_| {
                let mut s = state::AppState::new();
                s.fixture_attachment_engine(handle);
                s.auth = Some(zuse_protocol::AuthState::SignedOut);
                s.connection = zuse_protocol::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(zuse_protocol::WorkspaceScope::Development);
                s.local_device_id = Some(device.clone());
                s.devices = vec![serde_json::from_value(serde_json::json!({"id":device,"name":"This device","platform":std::env::consts::OS,"lastSeenAt":null})).unwrap()];
                s.chats = chats;
                s.interns = vec![intern];
                if list() {
                    seed_list(&mut s.interns, &mut s.chats);
                }
                // The worker reports a fresh running turn, as a live session would.
                if std::env::var("INTERN_FIXTURE_CONVERSATION").is_ok() || shots() {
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
                            // INTERN_FIXTURE_WIDTH captures a narrower window.
                            size(
                                px(std::env::var("INTERN_FIXTURE_WIDTH")
                                    .ok()
                                    .and_then(|w| w.parse().ok())
                                    .unwrap_or(1180.)),
                                px(std::env::var("INTERN_FIXTURE_HEIGHT")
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
            // The attached engine reports its own empty lists once the window
            // is up, so each step puts the seeded ones back.
            let seeded = {
                let s = state.read(cx);
                (s.interns.clone(), s.chats.clone(), s.sessions.clone())
            };
            state.update(cx, |_, cx| cx.notify());
            // No activation: the capture reads this window only, and the
            // fixture must not take keyboard focus from the desktop.
            cx.spawn(async move |cx| {
                let run: anyhow::Result<()> = async {
                    pause(cx, 1500).await;
                    for step in &steps {
                        // Time to use the window by hand on a display of its own.
                        if let Some(seconds) = step.strip_prefix("hold-") {
                            pause(cx, seconds.parse::<u64>()? * 1000).await;
                            continue;
                        }
                        state.update(cx, |s, cx| {
                            (s.interns, s.chats, s.sessions) = seeded.clone();
                            s.selected_chat = Some(COORDINATOR.into());
                            cx.notify();
                        });
                        if matches!(step.as_str(), "chat" | "working" | "question" | "approval") {
                            let working = step == "working";
                            let frame = conversation_frame(&device, step)?;
                            state.update(cx, |s, cx| {
                                s.interns = vec![sample_intern(&device)];
                                s.sessions.retain(|session| session.chat_id != COORDINATOR);
                                if working {
                                    s.interns[0].decisions.clear();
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
                        window.update(cx, |s, _, cx| s.fixture_intern_panel(files(), step, cx))?;
                        pause(cx, 900).await;
                        window.update(cx, |s, _, cx| s.fixture_intern_settle(step, cx))?;
                        if step == "drive-search" {
                            window.update(cx, |s, window, cx| s.fixture_intern_search("research", window, cx))?;
                        }
                        pause(cx, 300).await;
                        capture(window.into(), cx, &output, step).await?;
                    }
                    Ok(())
                }
                .await;
                if let Err(error) = run {
                    eprintln!("Intern panel fixture failed: {error:#}");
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
