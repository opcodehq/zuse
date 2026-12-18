//! Add computer over SSH, for screenshots of each state. Nothing connects.
//!
//! Usage: `ssh-computer-fixture <out.png> [link|form|working|hostkey|failed|map] [dark|light]`.
//! Captures only this window (macOS `screencapture -l`), then exits.
use gpui::{
    AppContext, Bounds, Context, IntoElement, ParentElement, Render, Styled, Window, WindowBounds,
    WindowOptions, div, point, px, size,
};
use zuse_ui::*;

struct Stage {
    dialog: gpui::AnyView,
}

impl Render for Stage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.bg)
            .child(self.dialog.clone())
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .expect("usage: ssh-computer-fixture <out.png> [scene] [dark|light]");
    let scene = args.next().unwrap_or_else(|| "form".into());
    let mode = match args.next().as_deref() {
        Some("light") => appearance::AppearanceMode::Light,
        _ => appearance::AppearanceMode::Dark,
    };
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().to_path_buf();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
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
            appearance::init(
                mode,
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            composer::init(cx, settings.composer_send_behavior);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.local_device_id = Some("fixture".into());
                state
            });
            let (dialog, width, height) = if scene == "map" {
                (settings::machine_map_fixture(cx), 920., 420.)
            } else {
                (
                    settings::add_computer_fixture(state, &scene, cx),
                    560.,
                    600.,
                )
            };
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(120.), px(120.)),
                            size(px(width), px(height)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| Stage { dialog }),
                )
                .unwrap();
            cx.activate(true);
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(2500))
                    .await;
                window.update(cx, |_, window, _| window.refresh()).unwrap();
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1500))
                    .await;
                // Capture this process's window by number, never the screen: whatever else
                // is on screen stays out of the image even when it covers the window.
                let found = std::process::Command::new("osascript")
                    .args(["-l", "JavaScript", "-e", WINDOW_NUMBER])
                    .arg(std::process::id().to_string())
                    .output()
                    .expect("osascript");
                let number = String::from_utf8_lossy(&found.stdout).trim().to_owned();
                assert!(
                    number.parse::<u64>().is_ok(),
                    "fixture window not found: {number}"
                );
                let status = std::process::Command::new("screencapture")
                    .args(["-x", "-o", "-l", &number, &out])
                    .status()
                    .expect("screencapture");
                assert!(status.success(), "capture failed");
                std::process::exit(0);
            })
            .detach();
        });
}

/// The window number of the process whose id is the first argument.
const WINDOW_NUMBER: &str = r#"
ObjC.import("CoreGraphics");
function run(argv) {
  const pid = Number(argv[0]);
  const list = $.CGWindowListCopyWindowInfo(0, 0);
  let best = "", area = 0;
  for (let i = 0; i < $.CFArrayGetCount(list); i++) {
    const info = ObjC.deepUnwrap(ObjC.castRefToObject($.CFArrayGetValueAtIndex(list, i)));
    const b = info.kCGWindowBounds;
    if (info.kCGWindowOwnerPID === pid && info.kCGWindowLayer === 0 && b.Width * b.Height > area) {
      area = b.Width * b.Height;
      best = String(info.kCGWindowNumber);
    }
  }
  return best;
}
"#;
