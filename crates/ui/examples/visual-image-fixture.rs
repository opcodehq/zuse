//! Native visual QA for `ui.image`: a visual showing image assets, captured
//! from the production renderer.
//!
//!   cargo run -p zuse-ui --example visual-image-fixture --features browser-fixture -- \
//!     <output.png> <script.luau> name=path [name=path ...]
//!
//! Set ZUSE_VISUAL_ASLEEP to show a cloud visual whose computer is asleep.
//!
//! On Linux, run it on its own X display (`Xvfb :99` with a window manager);
//! ImageMagick's `import` captures the window.
use gpui::{
    AppContext, AsyncApp, Bounds, Context, Entity, Render, Window, WindowBounds, WindowOptions,
    div, prelude::*, px, size,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
use zuse_ui::*;

struct Fixture {
    visual: Entity<visuals::VisualFrame>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx).clone();
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .p(px(24.0))
            .child(self.visual.clone())
    }
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    let mut args = std::env::args().skip(1);
    let output = PathBuf::from(args.next().expect("output png"));
    let script = std::fs::read_to_string(args.next().expect("script"))?;
    let mut files = HashMap::new();
    for pair in args {
        let (name, path) = pair.split_once('=').expect("name=path");
        files.insert(name.to_owned(), Arc::<[u8]>::from(std::fs::read(path)?));
    }
    let assets = zuse_visual::Assets::new(files);
    zuse_visual::check_with_assets(&script, 1, assets.clone())
        .map_err(|e| anyhow::anyhow!("visual check failed: {}", e.message))?;
    let temp = tempfile::tempdir()?;
    // The capture's outcome, read once the app has quit.
    let failure: std::rc::Rc<std::cell::RefCell<Option<anyhow::Error>>> = Default::default();
    let failed = failure.clone();
    let data = temp.path().to_path_buf();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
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
            let state = cx.new(|_| state::AppState::new());
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(0.), px(0.)),
                            size(px(820.), px(1000.)),
                        ))),
                        focus: false,
                        show: true,
                        ..Default::default()
                    },
                    |_, cx| {
                        // ZUSE_VISUAL_ASLEEP: a cloud chat's visual while its
                        // computer sleeps.
                        let visual = if std::env::var_os("ZUSE_VISUAL_ASLEEP").is_some() {
                            cx.new(|cx| visuals::VisualFrame::fixture_asleep(state, cx))
                        } else {
                            cx.new(|cx| visuals::VisualFrame::fixture(&script, assets, state, cx))
                        };
                        cx.new(|_| Fixture { visual })
                    },
                )
                .unwrap();
            cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                // The untyped handle: drawing renders the root view, which
                // a typed update would already hold.
                let any: gpui::AnyWindowHandle = window.into();
                let result = any.update(cx, |_, window, cx| -> anyhow::Result<()> {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    window.present_if_needed();
                    match window.render_to_image() {
                        Ok(image) => image.save(&output)?,
                        Err(_) => {
                            let windows = std::process::Command::new("xdotool")
                                .args(["search", "--onlyvisible", "--pid"])
                                .arg(std::process::id().to_string())
                                .output()?;
                            let id = String::from_utf8(windows.stdout)?
                                .lines()
                                .next()
                                .map(str::to_owned)
                                .ok_or_else(|| anyhow::anyhow!("fixture window not visible"))?;
                            let status = std::process::Command::new("import")
                                .args(["-window", &id])
                                .arg(&output)
                                .status()?;
                            anyhow::ensure!(status.success(), "X11 capture failed");
                        }
                    }
                    Ok(())
                });
                if let Err(error) = result.and_then(|r| r) {
                    eprintln!("visual image fixture failed: {error:#}");
                    *failed.borrow_mut() = Some(error);
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    match failure.borrow_mut().take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
