//! "Copy diagnostics": the app's own recent log, reduced by
//! [`zuse_message_trace::bundle`] to what is safe to hand over, on the
//! clipboard. Nothing is sent anywhere.
use chrono::{DateTime, Duration, Utc};
use gpui::{App, ClipboardItem};
use std::path::Path;
use zuse_message_trace::bundle::{About, bundle};

/// How far back it goes; the bundle's own size limit usually ends it sooner.
const BACK: Duration = Duration::hours(24);

fn text(logs: &Path, about: &About<'_>, now: DateTime<Utc>) -> String {
    let read = |name: &str| {
        let bytes = std::fs::read(logs.join(name)).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    // A second app on this device logs to a file of its own.
    let own = read(&format!("zuse-headed.{}.log", std::process::id()));
    let files = own.map_or_else(
        || {
            let files = ["zuse-headed.log.old", "zuse-headed.log"];
            files.iter().filter_map(|name| read(name)).collect()
        },
        |own| vec![own],
    );
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let at = |time: DateTime<Utc>| time.format("%Y-%m-%dT%H:%M:%S").to_string();
    bundle(about, &files, &at(now - BACK), &at(now))
}

/// Copy the diagnostics; `about` is the failed message, as its workspace and
/// its id.
pub(crate) fn copy(about: Option<(String, String)>, cx: &mut App) {
    let Some(logs) = crate::settings::data_dir(cx).map(|dir| dir.join("logs")) else {
        return;
    };
    let made = cx.background_executor().spawn(async move {
        let about = about.as_ref();
        let workspaces: Vec<&str> = about
            .iter()
            .map(|(workspace, _)| workspace.as_str())
            .collect();
        let messages: Vec<&str> = about.iter().map(|(_, message)| message.as_str()).collect();
        let about = About {
            app: "desktop",
            version: env!("CARGO_PKG_VERSION"),
            os: std::env::consts::OS,
            workspaces: &workspaces,
            messages: &messages,
        };
        text(&logs, &about, Utc::now())
    });
    cx.spawn(async move |cx| {
        let made = made.await;
        cx.update(|cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(made));
            crate::toast::success(cx, "Diagnostics copied");
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both launches' lines of the last day are in it, about the message it
    /// was asked for, and none of what a line says in words.
    #[test]
    fn the_copy_has_the_recent_lines_and_no_text() {
        let logs = tempfile::tempdir().unwrap();
        let now: DateTime<Utc> = "2026-12-23T12:00:00Z".parse().unwrap();
        std::fs::write(
            logs.path().join("zuse-headed.log.old"),
            "2026-12-21T11:00:00.000000Z  INFO zuse_ui: too old code=old\n\
             2026-12-23T10:00:00.000000Z  WARN zuse_ui::a: my secret plan code=earlier\n",
        )
        .unwrap();
        std::fs::write(
            logs.path().join("zuse-headed.log"),
            "2026-12-23T11:00:00.000000Z  WARN zuse_ui::b: refused code=latest\n",
        )
        .unwrap();
        let about = About {
            app: "desktop",
            version: "1.0.0",
            os: "linux",
            workspaces: &["ws-1"],
            messages: &["m-1"],
        };
        let made = text(logs.path(), &about, now);
        assert!(
            made.contains("workspace: ws-1") && made.contains("message: m-1"),
            "{made}"
        );
        assert!(
            made.find("code=earlier") < made.find("code=latest"),
            "{made}"
        );
        assert!(made.contains("code=earlier"), "{made}");
        assert!(
            !made.contains("code=old") && !made.contains("secret"),
            "{made}"
        );
    }
}
