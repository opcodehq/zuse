#[cfg(windows)]
#[path = "website-fixture/capture.rs"]
mod capture;
#[path = "website-fixture/coordinator.rs"]
mod coordinator;
#[path = "website-fixture/merchant.rs"]
mod merchant;

use gpui::{
    AnyWindowHandle, AsyncApp, Bounds, Context, Entity, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use merchant::Merchant;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::task::JoinHandle;
use zuse_engine::{EngineCore, profile::EngineProfile, website::watch_requests};
use zuse_ui::*;

struct Fixture(Entity<composer::Composer>);

enum ReviewEnd {
    Expire,
    PauseAndResume,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx);
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .p(px(16.))
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

struct Scenario {
    core: Arc<EngineCore>,
    coordinator: Arc<coordinator::Coordinator>,
    chat: String,
    merchant: Merchant,
    profile: PathBuf,
    output: PathBuf,
    frames: Option<(String, std::cell::Cell<usize>)>,
    window: AnyWindowHandle,
    runtime: tokio::runtime::Handle,
    state: Entity<state::AppState>,
    port: u16,
}

impl Scenario {
    async fn wait_frame(&self, cx: &mut AsyncApp) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.window
            .update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
                window.present_if_needed();
                window.on_next_frame(move |_, _| {
                    let _ = tx.send(());
                });
                window.refresh();
            })
            .unwrap();
        let timeout = cx.background_executor().timer(Duration::from_secs(12));
        match futures::future::select(rx, Box::pin(timeout)).await {
            futures::future::Either::Left((result, _)) => {
                result.expect("Window closed before the next frame")
            }
            futures::future::Either::Right(_) => {
                panic!("No native website fixture frame arrived within 12 seconds")
            }
        }
    }

    async fn frame(&self, cx: &mut AsyncApp) {
        self.wait_frame(cx).await;
        if let Some((folder, index)) = &self.frames {
            self.snapshot(&format!("{folder}/{:04}.png", index.get()), cx)
                .await;
            index.set(index.get() + 1);
        }
    }

    async fn ready(&self, name: &str, cx: &mut AsyncApp) {
        let visible = Box::pin(composer::website_ready(name));
        let timeout = Box::pin(cx.background_executor().timer(Duration::from_secs(12)));
        if let futures::future::Either::Right(_) = futures::future::select(visible, timeout).await {
            panic!("Control did not appear: {name}");
        }
    }

    /// This window holds the composer alone; the shell opens saved items from
    /// the Intern's More menu through the same calls.
    fn offers_vault(&self, cx: &mut AsyncApp) -> bool {
        self.window
            .update(cx, |root, _, cx| {
                let composer = root.downcast::<Fixture>().unwrap().read(cx).0.clone();
                composer.read(cx).offers_saved_items(cx)
            })
            .unwrap()
    }

    async fn vault_ready(&self, cx: &mut AsyncApp) {
        for _ in 0..120 {
            if self.offers_vault(cx) {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
        panic!("Saved items did not become available");
    }

    async fn open_vault(&self, cx: &mut AsyncApp) {
        self.vault_ready(cx).await;
        self.window
            .update(cx, |root, window, cx| {
                let composer = root.downcast::<Fixture>().unwrap().read(cx).0.clone();
                composer.update(cx, |composer, cx| composer.open_saved_items(window, cx));
            })
            .unwrap();
        self.frame(cx).await;
    }

    async fn wait_for_request(&self, present: bool) {
        let mut changes = watch_requests();
        drop(
            tokio::time::timeout(
                Duration::from_secs(12),
                changes.wait_for(|requests| requests.is_empty() != present),
            )
            .await
            .unwrap()
            .unwrap(),
        );
    }

    async fn wait_for_prompt<T>(&self, task: &mut JoinHandle<T>) {
        tokio::select! {
            result = task => {
                result.unwrap();
                panic!("Website call ended before the prompt appeared");
            }
            () = self.wait_for_request(true) => {}
        }
    }

    fn args(host: &str, port: u16, path: &str) -> serde_json::Value {
        let url = format!("https://{host}:{port}/{path}");
        let kind = match path {
            "missing" | "unclear" => "checkout",
            "contact" | "oversize" => "fields",
            "verify" | "sms" | "described" | "continue" | "history" | "records" | "statements"
            | "activity" => "login",
            _ => path,
        };
        let fields = match kind {
            "login" if path != "login" => serde_json::json!([]),
            "login" => serde_json::json!([
                {"name":"account","type":"username","label":"Account"},
                {"name":"password","type":"current-password","label":"Password"},
                {"name":"otp","type":"one-time-code","label":"Verification code"}
            ]),
            "checkout" => {
                serde_json::json!([{"name":"card_number","type":"cc-number","label":"Card number"}])
            }
            _ if matches!(path, "contact" | "oversize") => {
                serde_json::json!([{"name":"phone","type":"tel","label":"Phone"}])
            }
            _ => serde_json::json!([{"name":"member","type":"textarea","label":"Member number"}]),
        };
        let mut args = serde_json::json!({
            "internId":"orchard","purpose":"Prepare my order","url":url,"kind":kind,"fields":fields
        });
        if path == "oversize" {
            args["purpose"] = concat!(
                "注文した園芸用品を配達する際に、配送担当者が届け先や",
                "受け取り時間を確認できるよう、日中に連絡の取れる",
                "電話番号をお知らせください。"
            )
            .into();
            args["fields"][0]["label"] =
                "配達当日に配送担当者からの連絡を受け取れる電話番号".into();
        }
        args
    }

    async fn open(&self, host: &str, path: &str, cx: &mut AsyncApp) -> JoinHandle<String> {
        let args = Self::args(host, self.port, path);
        let mut task = self.call(self.coordinator.tools.clone(), args);
        if path != "missing" {
            self.wait_for_prompt(&mut task).await;
            self.frame(cx).await;
            self.ready("website-decline", cx).await;
        }
        task
    }

    fn call(&self, tools: Arc<zuse_mcp::Tools>, args: serde_json::Value) -> JoinHandle<String> {
        self.runtime.spawn(async move {
            let result =
                tokio::time::timeout(Duration::from_secs(90), tools.call("intern_website", args))
                    .await
                    .unwrap()
                    .unwrap();
            let outcome = result["outcome"].as_str().unwrap();
            assert!(result == serde_json::json!({"outcome":outcome}));
            outcome.to_owned()
        })
    }

    fn request(&self, path: &str, kind: &str) -> serde_json::Value {
        serde_json::json!({"internId":"orchard","purpose":"Prepare my order",
            "url":format!("https://shop.test:{}/{path}", self.port), "kind":kind})
    }

    async fn press(&self, name: &str, cx: &mut AsyncApp) {
        self.ready(name, cx).await;
        let position = composer::website_target(name).expect(name);
        self.window
            .update(cx, |_, w, cx| {
                w.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                for click_count in 1..=if name == "website-confirm" { 2 } else { 1 } {
                    w.dispatch_event(
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            position,
                            button: gpui::MouseButton::Left,
                            click_count,
                            ..Default::default()
                        }),
                        cx,
                    );
                    w.dispatch_event(
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                            position,
                            button: gpui::MouseButton::Left,
                            click_count,
                            ..Default::default()
                        }),
                        cx,
                    );
                }
            })
            .unwrap();
    }

    async fn click(&self, name: &str, cx: &mut AsyncApp) {
        self.press(name, cx).await;
        self.frame(cx).await;
    }

    async fn type_in(&self, name: &str, text: &str, cx: &mut AsyncApp) {
        self.click(name, cx).await;
        self.window
            .update(cx, |_, w, cx| {
                for ch in text.chars() {
                    assert!(
                        w.dispatch_keystroke(
                            gpui::Keystroke::parse_with_os(&ch.to_string(), cx.platform_info().os)
                                .unwrap(),
                            cx
                        )
                    );
                }
            })
            .unwrap();
        self.frame(cx).await;
    }

    async fn capture(&self, name: &str, cx: &mut AsyncApp) {
        self.frame(cx).await;
        self.snapshot(name, cx).await;
    }

    #[cfg(windows)]
    async fn snapshot(&self, name: &str, cx: &mut AsyncApp) {
        let hwnd = self
            .window
            .update(cx, |_, window, cx| {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                let RawWindowHandle::Win32(handle) =
                    HasWindowHandle::window_handle(&*window).unwrap().as_raw()
                else {
                    panic!("The website fixture requires its native Windows handle");
                };
                window.draw(cx).clear(cx);
                window.present_if_needed();
                unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }
                    .expect("Could not present the website fixture");
                handle.hwnd.get()
            })
            .unwrap();
        let path = self.output.join(name);
        self.runtime
            .spawn_blocking(move || capture::save(hwnd, &path))
            .await
            .unwrap()
            .unwrap_or_else(|error| panic!("Could not capture {name}: {error:#}"));
    }

    #[cfg(not(windows))]
    async fn snapshot(&self, name: &str, cx: &mut AsyncApp) {
        let path = self.output.join(name);
        let captured = self
            .window
            .update(cx, |_, w, cx| {
                w.draw(cx).clear(cx);
                w.present_if_needed();
                if let Ok(image) = w.render_to_image() {
                    image.save(&path).unwrap();
                    true
                } else {
                    false
                }
            })
            .unwrap();
        if captured {
            return;
        }
        assert!(cfg!(target_os = "linux"));
        let mut helper = tokio::process::Command::new("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/examples/private-secrets-fixture/capture.py"
            ))
            .arg(std::process::id().to_string())
            .arg(path)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        match tokio::time::timeout(Duration::from_secs(12), helper.wait()).await {
            Ok(status) => assert!(status.unwrap().success(), "Could not capture {name}"),
            Err(_) => {
                helper.kill().await.unwrap();
                panic!("Timed out capturing {name}");
            }
        }
    }

    async fn review(&self, path: &str, cx: &mut AsyncApp) -> JoinHandle<String> {
        let task = self.open("shop.test", path, cx).await;
        self.review_card(cx).await;
        task
    }

    async fn review_card(&self, cx: &mut AsyncApp) {
        self.type_in("website-field-0", "4242424242424242", cx)
            .await;
        self.type_in("website-field-1", "777", cx).await;
        self.review_form(cx).await;
    }

    async fn review_form(&self, cx: &mut AsyncApp) {
        let before = self.merchant.posts.lock().unwrap().len();
        self.click("website-review", cx).await;
        self.ready("website-confirm", cx).await;
        self.key("enter", cx).await;
        assert!(composer::website_target("website-confirm").is_some());
        assert_eq!(self.merchant.posts.lock().unwrap().len(), before);
    }

    async fn key(&self, key: &str, cx: &mut AsyncApp) {
        self.window
            .update(cx, |_, w, cx| {
                let keystroke = gpui::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap();
                w.dispatch_keystroke(keystroke.clone(), cx);
                w.dispatch_event(
                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                    cx,
                );
            })
            .unwrap();
        self.frame(cx).await;
    }

    async fn send(&self, cx: &mut AsyncApp) {
        self.review_form(cx).await;
        self.click("website-confirm", cx).await;
    }

    async fn interrupt(&self) {
        let sessions = self.core.sessions.clone();
        let chat = self.chat.clone();
        self.runtime
            .spawn(async move { sessions.interrupt(&chat).await.unwrap() })
            .await
            .unwrap();
    }

    async fn other_prompt(&self, cx: &mut AsyncApp) -> (String, JoinHandle<String>) {
        let core = self.core.clone();
        let coordinator = self.coordinator.clone();
        let (intern, tools) = self
            .runtime
            .spawn(async move { coordinator.other_shop(&core).await.unwrap() })
            .await
            .unwrap();
        let chat = intern.coordinator_chat_id.clone();
        let mut args = Self::args("shop.test", self.port, "login");
        args["internId"] = intern.id.clone().into();
        self.state.update(cx, |state, cx| {
            state.chats = self.core.workspace.read_chats().unwrap();
            state.interns.push(intern);
            cx.notify();
        });
        let task = self.call(tools, args);
        let mut pending = watch_requests();
        drop(
            tokio::time::timeout(
                Duration::from_secs(12),
                pending.wait_for(|rows| rows.iter().any(|r| r.site.chat == chat)),
            )
            .await
            .unwrap()
            .unwrap(),
        );
        (chat, task)
    }

    async fn leave_during_post(&self, task: JoinHandle<String>, expected: &str, cx: &mut AsyncApp) {
        let other = if expected == "completed" {
            Some(self.other_prompt(cx).await)
        } else {
            None
        };
        let before = self.merchant.posts.lock().unwrap().len();
        let (received, release) = Merchant::hold_response(&self.merchant.after_send);
        self.press("website-confirm", cx).await;
        tokio::time::timeout(Duration::from_secs(12), received)
            .await
            .unwrap()
            .unwrap();
        let draw = |cx: &mut AsyncApp| {
            self.window
                .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        };
        draw(cx);
        assert!(composer::website_target("website-waiting").is_some());
        self.state.update(cx, |state, cx| {
            state.selected_chat = other.as_ref().map(|(chat, _)| chat.clone());
            cx.notify();
        });
        draw(cx);
        assert!(composer::website_target("website-waiting").is_none());
        if other.is_some() {
            assert!(composer::website_target("website-decline").is_some());
            coordinator::pause_and_resume(&self.core, "posted");
            self.interrupt().await;
        }
        release.send(()).unwrap();
        assert_eq!(task.await.unwrap(), expected);
        assert_eq!(self.merchant.posts.lock().unwrap().len(), before + 1);
        if let Some((chat, prompt)) = other {
            self.click("website-decline", cx).await;
            assert_eq!(prompt.await.unwrap(), "cancelled");
            self.frame(cx).await;
            assert!(composer::website_target("website-completed").is_none());
            let sessions = self.core.sessions.clone();
            self.runtime
                .spawn(async move { sessions.interrupt(&chat).await.unwrap() })
                .await
                .unwrap();
            self.next_turn().await;
        }
        self.state.update(cx, |state, cx| {
            state.selected_chat = Some(self.chat.clone());
            cx.notify();
        });
        self.frame(cx).await;
        self.ready(&format!("website-{expected}"), cx).await;
    }

    fn check_storage(&self) {
        let root = self.profile.join("website-vault");
        let database = root.join("items.sqlite");
        assert!(database.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &std::path::Path| {
                path.symlink_metadata().unwrap().permissions().mode() & 0o7777
            };
            assert_eq!(mode(&root), 0o700);
            for entry in std::fs::read_dir(root).unwrap() {
                let file = entry.unwrap();
                assert!(file.file_type().unwrap().is_file());
                assert_eq!(mode(&file.path()), 0o600);
            }
        }
        Self::assert_no_entries(&std::fs::read(database).unwrap());
    }

    fn assert_no_entries(data: &[u8]) {
        for secret in [
            "syntheticpass",
            "freshpassword",
            "花花花花gardenphrase",
            "gardener",
            "localcardphrase",
            "4242424242424242",
            "localphonephrase",
            "447700900123",
            "localverifyphrase",
            "123456789012",
            "2222-2222-2222-2224",
            "privatecustomer",
            "signed&state",
            "\"777\"",
            "\"989\"",
            "cvv=777",
            "cvv=989",
            "\"cvv\":777",
            "\"cvv\":989",
            "\\\"777\\\"",
            "\\\"989\\\"",
        ] {
            assert!(!data.windows(secret.len()).any(|w| w == secret.as_bytes()));
        }
        for word in data.split(|b| !b.is_ascii_alphanumeric() && *b != b'-') {
            assert!(!matches!(
                word,
                b"846253" | b"634239" | b"357813" | b"752301" | b"975215" | b"87292"
            ));
        }
    }

    async fn account_frame(&self, cx: &mut AsyncApp) {
        let status = serde_json::to_value(self.core.account.status()).unwrap();
        self.state.update(cx, |state, cx| {
            state.apply_cloud_account(status);
            assert!(state.interns_enabled(cx));
            cx.notify();
        });
        self.frame(cx).await;
    }

    async fn next_turn(&self) {
        let core = self.core.clone();
        let chat = self.chat.clone();
        let coordinator = self.coordinator.clone();
        self.runtime
            .spawn(async move { coordinator.dispatch(&core, &chat).await })
            .await
            .unwrap()
            .unwrap();
    }

    async fn end_review(&self, end: ReviewEnd, cx: &mut AsyncApp) {
        let core = self.core.clone();
        let merchant = self.merchant.clone();
        let chat = self.chat.clone();
        let args = self.request("checkout", "checkout");
        let (finish, ready) = tokio::sync::oneshot::channel();
        let mut task = self.runtime.spawn_blocking(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let client = coordinator::client(&core, &chat, &merchant, true);
                    let result =
                        tokio::spawn(
                            async move { client.call("intern_website", args).await.unwrap() },
                        );
                    match ready.await.unwrap() {
                        ReviewEnd::Expire => {
                            tokio::time::pause();
                            tokio::time::advance(Duration::from_secs(601)).await;
                        }
                        ReviewEnd::PauseAndResume => {
                            coordinator::pause_and_resume(&core, "recheck")
                        }
                    }
                    result.await.unwrap()
                })
        });
        self.wait_for_prompt(&mut task).await;
        self.frame(cx).await;
        self.review_card(cx).await;
        let before = self.merchant.posts.lock().unwrap().len();
        let (expected, release) = match end {
            ReviewEnd::Expire => ("expired", None),
            ReviewEnd::PauseAndResume => {
                let (received, release) = Merchant::hold_response(&self.merchant.before_send);
                self.press("website-confirm", cx).await;
                tokio::time::timeout(Duration::from_secs(12), received)
                    .await
                    .unwrap()
                    .unwrap();
                ("cancelled", Some(release))
            }
        };
        assert!(finish.send(end).is_ok());
        self.wait_for_request(false).await;
        assert_eq!(
            task.await.unwrap(),
            serde_json::json!({"outcome": expected})
        );
        if let Some(release) = release {
            release.send(()).unwrap();
        }
        assert_eq!(self.merchant.posts.lock().unwrap().len(), before);
        self.frame(cx).await;
        assert!(composer::website_target("website-confirm").is_none());
    }

    fn assert_private(&self) {
        let doc = self.core.doc_host.open(&self.chat).unwrap();
        let transcript = serde_json::to_string(&doc.doc().read_entries().unwrap()).unwrap();
        Self::assert_no_entries(transcript.as_bytes());
        for value in [
            "By continuing",
            "view your past charges",
            "Terms of Service",
            "View past charges",
            "See previous orders",
            "View orders, invoices and charges",
        ] {
            assert!(!transcript.contains(value));
        }
    }

    async fn run(&self, save: bool, boot: state::EngineBootConfig, cx: &mut AsyncApp) {
        let posts = &self.merchant.posts;
        assert!(!self.offers_vault(cx));
        self.account_frame(cx).await;
        self.vault_ready(cx).await;
        drop(
            tokio::net::TcpStream::connect(("127.0.0.1", self.port))
                .await
                .unwrap(),
        );
        if save {
            let large = self.open("shop.test", "oversize", cx).await;
            self.key("shift-tab", cx).await;
            self.key("enter", cx).await;
            self.ready("website-passphrase", cx).await;
            self.key("space", cx).await;
            assert!(composer::website_target("website-passphrase").is_none());
            self.key("enter", cx).await;
            self.type_in("website-passphrase", "localphonephrase", cx)
                .await;
            self.type_in("website-field-0", "+447700900123", cx).await;
            self.click("website-review", cx).await;
            self.ready("website-error", cx).await;
            assert!(composer::website_target("website-confirm").is_none());
            self.click("website-save", cx).await;
            self.review_form(cx).await;
            self.click("website-decline", cx).await;
            assert_eq!(large.await.unwrap(), "cancelled");
            let mut too_long = Self::args("shop.test", self.port, "oversize");
            too_long["purpose"] = "花".repeat(161).into();
            let result = self.call(self.coordinator.tools.clone(), too_long);
            assert_eq!(result.await.unwrap(), "unavailable");
            let mut too_long = Self::args("shop.test", self.port, "oversize");
            too_long["fields"][0]["label"] = "花".repeat(65).into();
            let result = self.call(self.coordinator.tools.clone(), too_long);
            assert_eq!(result.await.unwrap(), "unsupported");
        }
        let login = self.open("shop.test", "login", cx).await;
        if save {
            self.click("website-save", cx).await;
            self.type_in("website-passphrase", "花花花花", cx).await;
            self.type_in("website-field-0", "gardener", cx).await;
            self.type_in("website-field-1", "syntheticpass", cx).await;
            self.type_in("website-field-2", "846253", cx).await;
            self.click("website-review", cx).await;
            self.ready("website-error", cx).await;
            assert!(!login.is_finished());
            self.click("website-save", cx).await;
            self.click("website-save", cx).await;
            self.type_in("website-passphrase", "花花花花gardenphrase", cx)
                .await;
            self.capture("entry.png", cx).await;
            assert!(posts.lock().unwrap().is_empty());
            self.send(cx).await;
            assert_eq!(login.await.unwrap(), "submitted");
            assert!(
                posts.lock().unwrap().as_slice()
                    == ["account=gardener&password=syntheticpass&otp=846253&csrf=signed%26state"]
            );
            self.check_storage();
            let lost = self.open("shop.test", "unclear", cx).await;
            self.click("website-save", cx).await;
            self.type_in("website-passphrase", "localcardphrase", cx)
                .await;
            self.type_in("website-field-0", "4242424242424242", cx)
                .await;
            self.type_in("website-field-1", "777", cx).await;
            self.click("website-review", cx).await;
            assert_eq!(posts.lock().unwrap().len(), 1);
            self.click("website-confirm", cx).await;
            assert_eq!(lost.await.unwrap(), "uncertain");
            self.ready("website-uncertain", cx).await;
            self.capture("uncertain.png", cx).await;
            self.check_storage();
            assert_eq!(posts.lock().unwrap().len(), 2);
            assert!(
                posts.lock().unwrap()[1]
                    == "card_number=4242424242424242&cvv=777&merchant=Orchard+Supply&order_id=order43&item_name=One+garden+apron&amount=24.95&currency=USD"
            );
            let contact = self.open("shop.test", "contact", cx).await;
            self.click("website-save", cx).await;
            self.type_in("website-passphrase", "localphonephrase", cx)
                .await;
            self.type_in("website-field-0", "+447700900123", cx).await;
            self.type_in("website-field-1", "87292", cx).await;
            self.type_in("website-field-2", "357813", cx).await;
            self.send(cx).await;
            assert_eq!(contact.await.unwrap(), "submitted");
            assert!(
                posts.lock().unwrap()[2] == "phone=%2B447700900123&ship_zip=87292&alternate=357813"
            );
            self.check_storage();
            self.assert_private();
            return;
        }
        self.type_in("website-passphrase", "incorrectphrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        self.ready("website-unlock", cx).await;
        assert!(composer::website_target("website-field-0").is_some());
        self.type_in("website-passphrase", "花花花花gardenphrase", cx)
            .await;
        self.key("tab", cx).await;
        self.key("space", cx).await;
        self.ready("website-saved-0", cx).await;
        assert!(composer::website_target("website-field-0").is_none());
        self.capture("reuse.png", cx).await;
        self.click("website-review", cx).await;
        assert!(posts.lock().unwrap().is_empty());
        self.type_in("website-field-2", "752301", cx).await;
        self.send(cx).await;
        assert_eq!(login.await.unwrap(), "submitted");
        self.check_storage();
        assert!(
            posts.lock().unwrap().as_slice()
                == ["password=syntheticpass&account=gardener&otp=752301&csrf=signed%26state"]
        );
        let description = r#"aria-description="Enter the code from your phone""#;
        self.merchant.set_notice(description);
        let described = self.open("shop.test", "described", cx).await;
        self.type_in("website-passphrase", "花花花花gardenphrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        self.ready("website-saved-1", cx).await;
        self.ready("website-field-0", cx).await;
        self.click("website-decline", cx).await;
        assert_eq!(described.await.unwrap(), "cancelled");
        self.merchant.set_notice("");
        let changed = self.open("shop.test", "described", cx).await;
        self.type_in("website-passphrase", "花花花花gardenphrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        self.ready("website-saved-0", cx).await;
        self.review_form(cx).await;
        self.merchant.set_notice(description);
        self.click("website-confirm", cx).await;
        assert_eq!(changed.await.unwrap(), "changed");
        assert_eq!(posts.lock().unwrap().len(), 1);
        self.merchant.set_notice("");
        for path in ["verify", "sms"] {
            let changed_login = self.open("shop.test", path, cx).await;
            if path == "verify" {
                let pending = watch_requests();
                let requests = pending.borrow();
                let field = &requests[0].fields()[1];
                assert_eq!(field.label, "Password (password)");
                assert!(field.reusable.is_none());
                assert!(
                    requests[0]
                        .merchant_text()
                        .ends_with("Password Current One-time password")
                );
            }
            self.type_in("website-passphrase", "花花花花gardenphrase", cx)
                .await;
            self.click("website-unlock", cx).await;
            self.ready("website-saved-0", cx).await;
            self.ready("website-field-1", cx).await;
            self.ready("website-field-2", cx).await;
            self.click("website-decline", cx).await;
            assert_eq!(changed_login.await.unwrap(), "cancelled");
        }
        let other = self.open("other.test", "login", cx).await;
        assert!(composer::website_target("website-unlock").is_none());
        self.click("website-decline", cx).await;
        assert_eq!(other.await.unwrap(), "cancelled");
        self.frame(cx).await;
        let request_count = || self.merchant.request_count();
        let requests = request_count();
        self.open_vault(cx).await;
        self.ready("website-forget-checkout", cx).await;
        self.ready("website-forget-fields", cx).await;
        self.capture("vault.png", cx).await;
        self.click("website-forget-login", cx).await;
        self.ready("website-permanent-login", cx).await;
        self.click("website-close", cx).await;
        self.open_vault(cx).await;
        self.ready("website-forget-login", cx).await;
        for _ in 0..3 {
            self.key("tab", cx).await;
        }
        self.key("enter", cx).await;
        self.ready("website-permanent-login", cx).await;
        self.window
            .update(cx, |_, window, cx| {
                let keystroke = gpui::Keystroke::parse("enter").unwrap();
                window.dispatch_event(
                    gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                        keystroke: keystroke.clone(),
                        is_held: true,
                        prefer_character_input: false,
                    }),
                    cx,
                );
                window.dispatch_event(
                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                    cx,
                );
            })
            .unwrap();
        self.frame(cx).await;
        assert!(composer::website_target("website-permanent-login").is_some());
        self.key("space", cx).await;
        self.ready("website-forget-checkout", cx).await;
        assert!(composer::website_target("website-forget-login").is_none());
        self.check_storage();
        self.key("enter", cx).await;
        self.vault_ready(cx).await;
        assert_eq!(request_count(), requests);
        let reopen = self.open("shop.test", "login", cx).await;
        assert!(composer::website_target("website-unlock").is_none());
        self.click("website-decline", cx).await;
        assert_eq!(reopen.await.unwrap(), "cancelled");
        assert_eq!(
            self.open("shop.test", "missing", cx).await.await.unwrap(),
            "unsupported"
        );
        for path in [
            "register",
            "details",
            "submit",
            "referenced",
            "shared-label",
            "saved",
            "checkout",
            "schedule",
        ] {
            for kind in ["fields", "login"] {
                let result = self
                    .call(self.coordinator.tools.clone(), self.request(path, kind))
                    .await
                    .unwrap();
                assert_eq!(result, "unsupported");
                assert_eq!(posts.lock().unwrap().len(), 1);
            }
        }
        let (received, release) = Merchant::hold_response(&self.merchant.before_send);
        let loading = self.call(
            self.coordinator.tools.clone(),
            self.request("checkout", "checkout"),
        );
        tokio::time::timeout(Duration::from_secs(12), received)
            .await
            .unwrap()
            .unwrap();
        let shell = cx.new(|cx| shell::Shell::new(self.state.clone(), boot.clone(), cx));
        shell.update(cx, |shell, cx| shell.fixture_appshots_settings(true, cx));
        tokio::select! {
            result = loading => assert_eq!(result.unwrap(), "cancelled"),
            () = self.wait_for_request(true) => panic!("A review appeared after leaving during the first GET"),
        }
        release.send(()).unwrap();
        shell.update(cx, |shell, cx| shell.fixture_appshots_settings(false, cx));
        drop(shell);
        self.frame(cx).await;
        assert!(composer::website_target("website-decline").is_none());
        assert_eq!(posts.lock().unwrap().len(), 1);
        let fresh = self.open("shop.test", "checkout", cx).await;
        self.click("website-decline", cx).await;
        assert_eq!(fresh.await.unwrap(), "cancelled");
        assert_eq!(posts.lock().unwrap().len(), 1);
        let payment_terms = "<p>By continuing, you authorize a one-time payment of NZD 24.95 on your saved card.</p>";
        let recurring = "<p>By continuing, you authorize Acme Inc. to take monthly payments from your saved card.</p>";
        let withdrawal = "<p>View past orders and charges and authorize recurring withdrawals.</p>";
        let linked_terms =
            "<footer>By continuing, you consent to <a href='/terms'>monthly payments</a>.</footer>";
        let split_terms = "<footer>By continuing, you consent to<br><a href='/terms'>monthly payments</a>.</footer>";
        let nested_terms = concat!(
            "<footer><nav><div role=navigation>By continuing, you consent to<br>",
            "<a href='/terms'>monthly payments</a>.</div></nav></footer>"
        );
        let required = "<input type=checkbox required>";
        let checked = "<input type=checkbox checked>";
        let image = "<input type=image>";
        let file = "<input type=FiLe>";
        let fixed = "<button type=text name=choice value=standard>Standard</button>";
        self.merchant.set_notice(fixed);
        let mut choice = self.request("continue", "fields");
        choice["fields"] = serde_json::json!([{"name":"choice","type":"text","label":"Choice"}]);
        let result = self.call(self.coordinator.tools.clone(), choice);
        assert_eq!(result.await.unwrap(), "unsupported");
        assert_eq!(posts.lock().unwrap().len(), 1);
        for notice in [
            required,
            checked,
            image,
            "<input type=image name=send>",
            file,
            "<input type=file name=''>",
            "<input type=file name=upload>",
            "<p>NZD 24</p>",
            "<p>24.95 eur</p>",
            payment_terms,
            recurring,
            withdrawal,
            linked_terms,
            split_terms,
            nested_terms,
            "<p>View past charges. You authorize <strong>Acme Inc.</strong> to collect monthly payments.</p>",
            "<p>By continuing, you authorize monthly purchases on your saved card.</p>",
            "<p>You consent to a recurring <strong>purchase</strong> each week.</p>",
            "<p>You approve automatic debits from your account.</p>",
            "<p>Monthly payments will be authorised when you continue.</p>",
            "<p>By continuing, you authorize a one-time payment on your saved card.</p>",
            "<p>Garden apron <strong>24.95 EUR</strong></p>",
            "<p>Continuing authorises a payment on the card on file.</p>",
            "<p>We will bill your stored card when you sign in.</p>",
        ] {
            self.merchant.set_notice(notice);
            let result = self.call(
                self.coordinator.tools.clone(),
                self.request("continue", "login"),
            );
            assert_eq!(result.await.unwrap(), "unsupported");
            assert_eq!(posts.lock().unwrap().len(), 1);
        }
        let history = "<p>Sign in to view your order history</p>";
        let with_file = format!("{history}{file}");
        for (notice, outcome) in [
            (required, "unavailable"),
            (checked, "unavailable"),
            (image, "unavailable"),
            (with_file.as_str(), "unavailable"),
            (fixed, "unavailable"),
            (payment_terms, "unavailable"),
            (recurring, "unavailable"),
            (withdrawal, "unavailable"),
            (linked_terms, "unavailable"),
            (split_terms, "unavailable"),
            (nested_terms, "unavailable"),
            (
                "<p>Your saved card will be charged $24.95.</p>",
                "unavailable",
            ),
            ("<p>Sign in to change your address.</p>", "changed"),
        ] {
            self.merchant.set_notice(history);
            let changed = self.open("shop.test", "continue", cx).await;
            self.type_in("website-field-0", "gardener", cx).await;
            self.type_in("website-field-1", "syntheticpass", cx).await;
            self.review_form(cx).await;
            self.merchant.set_notice(notice);
            let requests = request_count();
            self.click("website-confirm", cx).await;
            assert_eq!(changed.await.unwrap(), outcome);
            assert_eq!(request_count(), requests + 1);
            assert_eq!(posts.lock().unwrap().len(), 1);
        }
        for parts in [
            &["4242424242424242"][..],
            &["2222-2222-2222-2224"],
            &["4242", "4242", "4242", "4242"],
        ] {
            let ambiguous = self.open("shop.test", "fields", cx).await;
            for (index, part) in parts.iter().enumerate() {
                self.type_in(&format!("website-field-{index}"), part, cx)
                    .await;
            }
            self.click("website-review", cx).await;
            self.ready("website-error", cx).await;
            assert!(!ambiguous.is_finished());
            assert_eq!(posts.lock().unwrap().len(), 1);
            self.click("website-decline", cx).await;
            assert_eq!(ambiguous.await.unwrap(), "cancelled");
        }
        self.end_review(ReviewEnd::Expire, cx).await;
        let mut unpainted = self.call(
            self.coordinator.tools.clone(),
            self.request("checkout", "checkout"),
        );
        self.runtime.block_on(self.wait_for_prompt(&mut unpainted));
        assert!(composer::website_target("website-decline").is_none());
        self.state.update(cx, |state, cx| {
            state.selected_chat = None;
            cx.notify();
        });
        assert_eq!(unpainted.await.unwrap(), "cancelled");
        self.frame(cx).await;
        for new_thread in [true, false] {
            let mut waiting = self.call(
                self.coordinator.tools.clone(),
                self.request("checkout", "checkout"),
            );
            self.wait_for_prompt(&mut waiting).await;
            cx.update(|cx| {
                assert!(self.state.read(cx).selected_chat.is_none());
                let shell = cx.new(|cx| shell::Shell::new(self.state.clone(), boot.clone(), cx));
                self.state.update(cx, |state, cx| {
                    state.select_chat(Some(self.chat.clone()), cx);
                });
                let request = watch_requests().borrow()[0].clone();
                let active = |cx: &gpui::App| {
                    let engine = self.state.read(cx).engine().unwrap();
                    request.matches(
                        engine.profile_id().unwrap(),
                        &self.chat,
                        request.site.owner.as_deref(),
                        &self.core.device_id,
                    )
                };
                assert!(active(cx));
                assert!(composer::website_target("website-decline").is_none());
                if new_thread {
                    shell.update(cx, |shell, cx| shell.fixture_review_route("new-thread", cx));
                    assert!(self.state.read(cx).selected_chat.is_none());
                } else {
                    shell.update(cx, |shell, cx| shell.fixture_appshots_settings(true, cx));
                }
                assert!(!active(cx));
            });
            assert_eq!(waiting.await.unwrap(), "cancelled");
            assert_eq!(posts.lock().unwrap().len(), 1);
            self.frame(cx).await;
        }
        let declined = self.review("checkout", cx).await;
        let client = Arc::new(coordinator::client(
            &self.core,
            &self.chat,
            &self.merchant,
            true,
        ));
        assert_eq!(
            self.call(client, self.request("checkout", "checkout"))
                .await
                .unwrap(),
            "busy"
        );
        self.click("website-back", cx).await;
        self.click("website-decline", cx).await;
        assert_eq!(declined.await.unwrap(), "cancelled");
        let dropped = self.review("checkout", cx).await;
        dropped.abort();
        assert!(dropped.await.unwrap_err().is_cancelled());
        self.wait_for_request(false).await;
        self.frame(cx).await;
        assert!(composer::website_target("website-confirm").is_none());
        assert_eq!(posts.lock().unwrap().len(), 1);
        let away = self.review("checkout", cx).await;
        let (received, release) = Merchant::hold_response(&self.merchant.before_send);
        self.press("website-confirm", cx).await;
        self.wait_frame(cx).await;
        tokio::time::timeout(Duration::from_secs(12), received)
            .await
            .unwrap()
            .unwrap();
        self.state.update(cx, |state, cx| {
            state.selected_chat = None;
            cx.notify();
        });
        self.wait_frame(cx).await;
        assert_eq!(away.await.unwrap(), "cancelled");
        release.send(()).unwrap();
        assert_eq!(posts.lock().unwrap().len(), 1);
        self.state.update(cx, |state, cx| {
            state.selected_chat = Some(self.chat.clone());
            cx.notify();
        });
        self.frame(cx).await;
        self.ready("website-not-sent", cx).await;
        let switched = self.review("checkout", cx).await;
        self.state.update(cx, |state, cx| {
            state.apply_cloud_account(serde_json::json!({"user":{"id":"other-gardener"}}));
            cx.notify();
        });
        self.frame(cx).await;
        assert_eq!(switched.await.unwrap(), "cancelled");
        assert!(composer::website_target("website-confirm").is_none());
        assert!(!self.offers_vault(cx));
        self.account_frame(cx).await;
        let signing_in = self.review("checkout", cx).await;
        self.state.update(cx, |state, cx| {
            state.apply_cloud_account(serde_json::json!({"user":null,"login":{"pending":true}}));
            cx.notify();
        });
        self.frame(cx).await;
        assert_eq!(signing_in.await.unwrap(), "cancelled");
        assert!(!self.offers_vault(cx));
        self.core.account.fixture_install("other-gardener");
        self.next_turn().await;
        self.account_frame(cx).await;
        assert!(composer::website_target("website-dismiss").is_none());
        self.open_vault(cx).await;
        self.ready("website-empty", cx).await;
        assert!(composer::website_target("website-forget-checkout").is_none());
        self.click("website-close", cx).await;
        let isolated = self.open("shop.test", "checkout", cx).await;
        assert!(composer::website_target("website-unlock").is_none());
        self.core.account.sign_out().unwrap();
        assert_eq!(isolated.await.unwrap(), "cancelled");
        self.next_turn().await;
        self.account_frame(cx).await;
        assert!(composer::website_target("website-dismiss").is_none());
        self.open_vault(cx).await;
        self.ready("website-forget-checkout", cx).await;
        self.click("website-close", cx).await;
        let changed = self.review("checkout", cx).await;
        *self.merchant.total.lock().unwrap() = "35.95".into();
        self.click("website-confirm", cx).await;
        assert_eq!(changed.await.unwrap(), "changed");
        self.ready("website-not-sent", cx).await;
        self.end_review(ReviewEnd::PauseAndResume, cx).await;
        let payment = self.review("checkout", cx).await;
        self.capture("checkout.png", cx).await;
        assert_eq!(posts.lock().unwrap().len(), 1);
        self.leave_during_post(payment, "completed", cx).await;
        self.capture("completed.png", cx).await;
        self.state.update(cx, |state, cx| {
            state.apply_cloud_account(serde_json::json!({"user":null,"login":{"pending":true}}));
            cx.notify();
        });
        self.frame(cx).await;
        assert!(composer::website_target("website-completed").is_none());
        self.account_frame(cx).await;
        self.ready("website-completed", cx).await;
        let later = self.open("shop.test", "login", cx).await;
        self.click("website-decline", cx).await;
        assert_eq!(later.await.unwrap(), "cancelled");
        self.ready("website-completed", cx).await;
        self.click("website-dismiss", cx).await;
        assert!(composer::website_target("website-completed").is_none());
        self.ready("website-not-sent", cx).await;
        self.check_storage();
        assert!(
            posts.lock().unwrap()[1]
                == concat!(
                    "card_number=4242424242424242&cvv=777&merchant=Orchard+Supply&order_id=Order42",
                    "&item_name=One+garden+apron&amount=35.95&currency=USD"
                )
        );
        let repeat = self.review("checkout", cx).await;
        self.click("website-confirm", cx).await;
        assert_eq!(repeat.await.unwrap(), "blocked");
        assert_eq!(posts.lock().unwrap().len(), 2);
        let rejected = self.open("shop.test", "fields", cx).await;
        self.type_in("website-field-0", "privatecustomer", cx).await;
        self.send(cx).await;
        assert_eq!(rejected.await.unwrap(), "unconfirmed");
        self.ready("website-unconfirmed", cx).await;
        assert!(posts.lock().unwrap()[2] == "member=privatecustomer");
        let lost = self.open("shop.test", "unclear", cx).await;
        self.type_in("website-passphrase", "localcardphrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        self.ready("website-saved-0", cx).await;
        assert!(composer::website_target("website-field-0").is_none());
        self.click("website-review", cx).await;
        assert!(composer::website_target("website-confirm").is_none());
        self.type_in("website-field-1", "989", cx).await;
        self.click("website-review", cx).await;
        self.click("website-confirm", cx).await;
        assert_eq!(lost.await.unwrap(), "blocked");
        self.check_storage();
        assert_eq!(posts.lock().unwrap().len(), 3);
        let contact = self.open("shop.test", "contact", cx).await;
        self.type_in("website-passphrase", "localphonephrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        self.ready("website-saved-1", cx).await;
        self.ready("website-saved-2", cx).await;
        self.ready("website-field-0", cx).await;
        self.ready("website-field-3", cx).await;
        self.send(cx).await;
        assert_eq!(contact.await.unwrap(), "submitted");
        assert!(posts.lock().unwrap()[3] == "ship_zip=87292&phone=%2B447700900123");
        for (path, expected) in [
            (
                "verify",
                "account=123456789012&password=634239&loginPin=357813",
            ),
            (
                "sms",
                "account=123456789012&password=634239&accountPassword=357813",
            ),
        ] {
            let verify = self.open("shop.test", path, cx).await;
            self.click("website-save", cx).await;
            self.type_in("website-passphrase", "localverifyphrase", cx)
                .await;
            self.type_in("website-field-0", "123456789012", cx).await;
            self.type_in("website-field-1", "634239", cx).await;
            self.type_in("website-field-2", "357813", cx).await;
            self.send(cx).await;
            assert_eq!(verify.await.unwrap(), "submitted");
            self.check_storage();
            assert!(posts.lock().unwrap().last().unwrap() == expected);
            let fresh = self.open("shop.test", path, cx).await;
            self.type_in("website-passphrase", "localverifyphrase", cx)
                .await;
            self.click("website-unlock", cx).await;
            self.ready("website-saved-0", cx).await;
            self.ready("website-field-1", cx).await;
            self.ready("website-field-2", cx).await;
            self.click("website-review", cx).await;
            self.ready("website-error", cx).await;
            if path == "verify" {
                self.click("website-forget", cx).await;
                self.click("website-permanent", cx).await;
                self.ready("website-save", cx).await;
            }
            self.click("website-decline", cx).await;
            assert_eq!(fresh.await.unwrap(), "cancelled");
        }
        let login = self.open("shop.test", "login", cx).await;
        self.type_in("website-passphrase", "localverifyphrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        self.ready("website-saved-1", cx).await;
        self.type_in("website-field-0", "freshpassword", cx).await;
        self.type_in("website-field-2", "975215", cx).await;
        self.send(cx).await;
        assert_eq!(login.await.unwrap(), "submitted");
        assert!(
            posts.lock().unwrap()[6]
                == "password=freshpassword&account=123456789012&otp=975215&csrf=signed%26state"
        );
        let nested_menu = concat!(
            "<header><nav><h2>My account</h2><div role=navigation><a href='/orders'>My orders</a><br>",
            "<a href='/gifts'>Gift cards</a></div></nav></header><a href='/options'>Use another sign-in method</a>"
        );
        self.merchant.set_notice(nested_menu);
        let menu = self.open("shop.test", "continue", cx).await;
        assert!(
            watch_requests().borrow()[0]
                .merchant_text()
                .contains("My orders Gift cards")
        );
        self.type_in("website-field-0", "gardener", cx).await;
        self.type_in("website-field-1", "syntheticpass", cx).await;
        self.review_form(cx).await;
        self.merchant.set_notice(&"<span></span>".repeat(2_049));
        self.click("website-confirm", cx).await;
        assert_eq!(menu.await.unwrap(), "unavailable");
        let large = self.call(
            self.coordinator.tools.clone(),
            self.request("continue", "login"),
        );
        assert_eq!(large.await.unwrap(), "unsupported");
        assert_eq!(posts.lock().unwrap().len(), 7);
        let history_notice = "<p>Sign in to view your past charges.</p>";
        self.merchant.set_notice(history_notice);
        let history = self.open("shop.test", "continue", cx).await;
        self.type_in("website-field-0", "gardener", cx).await;
        self.type_in("website-field-1", "syntheticpass", cx).await;
        self.key("tab", cx).await;
        self.key("tab", cx).await;
        self.key("enter", cx).await;
        self.ready("website-confirm", cx).await;
        self.key("enter", cx).await;
        assert!(composer::website_target("website-confirm").is_some());
        self.click("website-back", cx).await;
        self.review_form(cx).await;
        self.ready("website-merchant-text", cx).await;
        self.capture("review.png", cx).await;
        assert_eq!(posts.lock().unwrap().len(), 7);
        self.leave_during_post(history, "submitted", cx).await;
        assert!(posts.lock().unwrap()[7] == "account=gardener&password=syntheticpass");
        for (path, notice) in [
            ("history", history_notice),
            ("records", "<p>ZIP 87292</p><input type=checkbox>"),
            ("statements", ""),
            (
                "continue",
                "<p>Sign in to track your order.</p><input type=file disabled><input type=file name=upload disabled>",
            ),
            (
                "continue",
                "<p>Sign in to view your past orders and charges.</p>",
            ),
            ("activity", ""),
            ("continue", nested_menu),
            (
                "continue",
                "<nav><a href='/orders'>My orders</a> <a href='/gifts'>Gift cards</a></nav><a href='/options'>Use another sign-in method</a>",
            ),
        ] {
            self.merchant.set_notice(notice);
            let before = posts.lock().unwrap().len();
            let history = self.open("shop.test", path, cx).await;
            self.type_in("website-field-0", "gardener", cx).await;
            self.type_in("website-field-1", "syntheticpass", cx).await;
            self.send(cx).await;
            assert_eq!(history.await.unwrap(), "submitted");
            let received = posts.lock().unwrap();
            assert_eq!(received.len(), before + 1);
            assert!(received[before] == "account=gardener&password=syntheticpass");
        }
        let stopped = self.review("checkout", cx).await;
        self.interrupt().await;
        assert_eq!(stopped.await.unwrap(), "cancelled");
        self.frame(cx).await;
        assert!(composer::website_target("website-confirm").is_none());
        self.ready("website-submitted", cx).await;
        let intern = coordinator::fresh_conversation(&self.core).unwrap();
        self.state.update(cx, |state, cx| {
            state.chats = self.core.workspace.read_chats().unwrap();
            state.selected_chat = Some(intern.coordinator_chat_id.clone());
            state.interns = vec![intern];
            cx.notify();
        });
        self.frame(cx).await;
        self.vault_ready(cx).await;
        assert!(composer::website_target("website-dismiss").is_none());
        self.state.update(cx, |state, cx| {
            state.selected_chat = Some(self.chat.clone());
            cx.notify();
        });
        self.frame(cx).await;
        self.ready("website-submitted", cx).await;
        assert!(!self.offers_vault(cx));
        self.click("website-dismiss", cx).await;
        self.ready("website-submitted", cx).await;
        assert_eq!(posts.lock().unwrap().len(), 16);
        self.check_storage();
        self.assert_private();
    }
}

fn frame_folder(output: &std::path::Path) -> std::io::Result<String> {
    let mut folder = "frames".to_owned();
    let mut next = 2;
    loop {
        match std::fs::create_dir(output.join(&folder)) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                folder = format!("frames-{next}");
                next += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let output = PathBuf::from(args.next().expect("capture directory"));
    std::fs::create_dir_all(&output)?;
    let Some(root) = args.next() else {
        for (mode, width) in [("narrow", "440"), ("desktop", "920")] {
            let temp = tempfile::tempdir()?;
            let root = temp.path();
            #[cfg(unix)]
            let alias = root.join("profile");
            #[cfg(unix)]
            let root = if mode == "desktop" {
                std::fs::create_dir(root.join("data"))?;
                std::os::unix::fs::symlink("data", &alias)?;
                alias.as_path()
            } else {
                root
            };
            for stage in ["save", "reopen"] {
                #[cfg(unix)]
                if stage == "reopen" {
                    use std::os::unix::fs::PermissionsExt;
                    let vault = EngineProfile::local(root)?
                        .store_root()
                        .join("website-vault");
                    std::fs::set_permissions(&vault, std::fs::Permissions::from_mode(0o750))?;
                    std::fs::set_permissions(
                        vault.join("items.sqlite"),
                        std::fs::Permissions::from_mode(0o640),
                    )?;
                }
                let result = std::process::Command::new(std::env::current_exe()?)
                    .env("ZUSE_DATA_DIR", root)
                    .env("ZUSE_CLOUD_HISTORY_CACHE_ROOT", root.join("history"))
                    .env_remove("ZUSE_EDGE_TOKEN")
                    .env_remove("ZUSE_OPEN_ROUTE")
                    .arg(output.join(mode))
                    .arg(root)
                    .arg(stage)
                    .arg(width)
                    .status()?;
                anyhow::ensure!(result.success(), "Website scenario failed at {stage}");
            }
        }
        return Ok(());
    };
    let data = PathBuf::from(root);
    let save = args.next().unwrap() == "save";
    let width: f32 = args.next().unwrap().to_str().unwrap().parse()?;
    let frames = if !save && std::env::var_os("ZUSE_WEBSITE_FRAMES").is_some() {
        Some((frame_folder(&output)?, std::cell::Cell::new(0)))
    } else {
        None
    };
    let runtime = zuse_engine::runtime()?;
    let port_file = data.join("merchant-port");
    let port = if save {
        0
    } else {
        std::fs::read_to_string(&port_file)?.parse()?
    };
    let merchant = runtime.block_on(Merchant::start(port, !save));
    let site_port = merchant.port();
    if save {
        std::fs::write(port_file, site_port.to_string())?;
    }
    let store = EngineProfile::local(&data)?.store_root().to_owned();
    let (core, intern, coordinator) =
        runtime.block_on(runtime.spawn(coordinator::start(data.clone(), merchant.clone())))??;
    let chat = intern.coordinator_chat_id.clone();
    let chats = core.workspace.read_chats()?;
    let listener = runtime.block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))?;
    let ipc_port = listener.local_addr()?.port();
    let _ipc = runtime.spawn(zuse_rpc::serve_ws_listener(listener, core.rpc_service()));
    let boot = state::EngineBootConfig {
        target: None,
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: zuse_protocol::HarnessId::ClaudeCode,
    };
    let engine = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let device = core.device_id.clone();
    let handle = runtime.handle().clone();
    let complete = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let success = complete.clone();
    let _guard = runtime.enter();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init_from_handle(cx, handle.clone());
            gpui_base::init(cx);
            let auth = core.auth().state();
            let mut prefs = settings::UiSettings::default();
            prefs.onboarding_completed = true;
            prefs
                .experimental_interns
                .insert(format!("user:{}", auth.user().unwrap().id));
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
            history::init(
                prefs.git_history_columns,
                prefs.git_history_column_widths,
                prefs.git_history_column_order,
                prefs.git_history_author_display,
                cx,
            );
            composer::init(cx, prefs.composer_send_behavior);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.fixture_attachment_engine(engine);
                state.apply_auth(auth.to_proto());
                assert!(state.auth_user().is_some());
                state.connection = zuse_protocol::view::ConnectionStatus::Ready;
                state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
                state.local_device_id = Some(device.clone());
                state.selected_chat = Some(chat.clone());
                state.chats = chats;
                state.interns = vec![intern];
                state
            });
            let view = cx.new(|cx| composer::Composer::new(state.clone(), cx));
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(0.), px(0.)),
                            size(px(width), px(960.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| Fixture(view)),
                )
                .unwrap();
            let scenario = Scenario {
                core,
                chat,
                coordinator,
                merchant,
                profile: store,
                output,
                frames,
                window: window.into(),
                runtime: handle,
                state,
                port: site_port,
            };
            cx.activate(true);
            cx.spawn(async move |cx| {
                scenario.frame(cx).await;
                scenario.run(save, boot, cx).await;
                let core = scenario.core.clone();
                scenario
                    .runtime
                    .spawn(async move { core.shutdown().await })
                    .await
                    .unwrap();
                assert!(!scenario.core.sessions.has_run(&scenario.chat));
                success.store(true, std::sync::atomic::Ordering::Release);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    anyhow::ensure!(
        complete.load(std::sync::atomic::Ordering::Acquire),
        "Scenario did not finish"
    );
    Ok(())
}
