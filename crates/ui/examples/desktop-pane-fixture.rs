//! Desktop pane review fixture: the pane's own state view in a right-pane
//! sized window. `FIXTURE_STATE` picks `waking`, `connecting`, `asleep`,
//! `unavailable` or `failed`; `FIXTURE_THEME=light` the light theme. The
//! capture goes to `FIXTURE_OUT`. No computer or SSH is involved.
use gpui::{
    AppContext, Bounds, Context, IntoElement, ParentElement, Render, Styled, Window, WindowBounds,
    WindowOptions, div, point, px, size,
};
use zuse_ui::*;

struct Pane(String);

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .child(shell::desktop_fixture_state(&self.0, cx))
    }
}

fn main() {
    let state = std::env::var("FIXTURE_STATE").unwrap_or_else(|_| "unavailable".into());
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
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(520.), px(560.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| Pane(state.clone())),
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
