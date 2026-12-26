//! Toast review fixture: one toast in the window's corner. `FIXTURE_STATE`
//! picks `undo`, `success`, `info`, `error` or `error-action`;
//! `FIXTURE_THEME=light` the light theme. The capture goes to `FIXTURE_OUT`.
use gpui::{
    AppContext, Bounds, Context, IntoElement, ParentElement, Render, Styled, Window, WindowBounds,
    WindowOptions, div, point, px, size,
};
use zuse_ui::*;

struct Host;

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .children(toast::render_toaster(window, cx))
    }
}

fn main() {
    let state = std::env::var("FIXTURE_STATE").unwrap_or_else(|_| "undo".into());
    let out = std::env::var("FIXTURE_OUT").expect("FIXTURE_OUT");
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().to_path_buf();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_base::init(cx);
            let settings = settings::UiSettings::default();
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
            let mode = if std::env::var("FIXTURE_THEME").as_deref() == Ok("light") {
                appearance::AppearanceMode::Light
            } else {
                appearance::AppearanceMode::Dark
            };
            appearance::init(
                mode,
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            cx.set_reduce_motion(true);
            match state.as_str() {
                "success" => toast::success(cx, "Link copied"),
                "info" => toast::info(cx, "Reconnecting to your computer…"),
                "error" => toast::error(
                    cx,
                    "Couldn’t reach the engine. Check your connection and try again.",
                ),
                "error-action" => toast::error_with_action(
                    cx,
                    Some("Couldn’t archive session"),
                    "fatal: gitfile does not point to a valid repository: /work/zuse/.git",
                    "session",
                    "Force delete…",
                    |_, _| {},
                ),
                _ => toast::undo_with_action(cx, "Thread archived", |_, _| {}),
            }
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(440.), px(160.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| Host),
                )
                .unwrap();
            cx.activate(true);
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1500))
                    .await;
                let window: gpui::AnyWindowHandle = window.into();
                window
                    .update(cx, |_, window, cx| {
                        window.draw(cx).clear(cx);
                        window.draw(cx).clear(cx);
                        window.present_if_needed();
                        match window.render_to_image() {
                            Ok(image) => image.save(&out).expect("save"),
                            Err(_) => {
                                let status = std::process::Command::new("import")
                                    .args(["-window", "root", &out])
                                    .status()
                                    .expect("import");
                                assert!(status.success(), "X11 capture failed");
                            }
                        }
                    })
                    .unwrap();
                std::process::exit(0);
            })
            .detach();
        });
}
