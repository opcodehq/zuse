//! "Copy diagnostics": the app's own recent log, reduced by
//! [`zuse_message_trace::bundle`] to what is safe to hand over, on the
//! clipboard. Nothing is sent anywhere.
use chrono::{DateTime, Duration, Utc};
use gpui::{App, ClipboardItem};
use std::path::Path;
use zuse_message_trace::bundle::{About, MAX_BYTES, bundle_within};

/// How far back it goes; the bundle's own size limit usually ends it sooner.
const BACK: Duration = Duration::hours(24);

fn text(logs: &Path, about: &About<'_>, now: DateTime<Utc>, max: usize) -> String {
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
    bundle_within(about, &files, &at(now - BACK), &at(now), max)
}

/// The app's recent log as a bug report carries it: the same reduced text,
/// with at most `max` bytes of lines.
pub(crate) fn recent(max: usize, cx: &App) -> gpui::Task<Option<String>> {
    let Some(logs) = crate::settings::data_dir(cx).map(|dir| dir.join("logs")) else {
        return gpui::Task::ready(None);
    };
    cx.background_executor().spawn(async move {
        let about = About {
            app: "desktop",
            version: env!("CARGO_PKG_VERSION"),
            os: std::env::consts::OS,
            ..Default::default()
        };
        Some(text(&logs, &about, Utc::now(), max))
    })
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
        text(&logs, &about, Utc::now(), MAX_BYTES)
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

/// What both "Copy diagnostics" buttons are clicked over in tests.
#[cfg(test)]
pub(crate) mod click {
    use gpui::{Modifiers, VisualTestContext};

    /// A log of the last minutes in which everything private a line could
    /// hold is there: what a person wrote, files, tokens, links with secrets.
    pub(crate) fn private_log(data: &std::path::Path) {
        let at = (chrono::Utc::now() - chrono::Duration::minutes(5)).format("%Y-%m-%dT%H:%M:%S");
        let lines = [
            "WARN zuse_ui::send: message refused text=\"launch the penguin\" code=settings-kept",
            "WARN zuse_ui::send: the penguin draft says code: launch message_id=m-logged",
            "INFO zuse_ui::files: uploaded /home/ada/payroll.xlsx name=payroll.xlsx path=/home/ada/payroll.xlsx bytes=1234",
            "WARN zuse_ui::files: gone file=\"payroll final.xlsx\" status=404",
            "WARN zuse_rpc: denied authorization=\"Bearer sk-live-tokenvalue\" token=tokenvalue status=401",
            "WARN zuse_rpc: denied Authorization: Bearer tokenvalue api_key=tokenvalue status=403",
            "INFO zuse_ui::login: opened https://auth.example.com/back?code=linksecret&state=linksecret",
            "INFO zuse_ui::login: opened url=https://auth.example.com/back?token=linksecret method=GET",
            "WARN zuse_ui::files: put failed error=https://store.example.com/a?signature=linksecret attempt=2",
            "WARN zuse_ui::login: odd code=https://auth.example.com/?token=linksecret status=500",
        ];
        let text = lines.map(|line| format!("{at}.000000Z  {line}\n")).concat();
        std::fs::create_dir_all(data.join("logs")).unwrap();
        for name in ["zuse-headed.log.old", "zuse-headed.log"] {
            std::fs::write(data.join("logs").join(name), &text).unwrap();
        }
    }

    /// Click `button` and read the clipboard: codes, ids and numbers are on
    /// it, nothing private is.
    pub(crate) fn copied(button: &'static str, cx: &mut VisualTestContext) -> String {
        cx.run_until_parked();
        let bounds = cx.debug_bounds(button).expect("the button is on screen");
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        let copied = copied.expect("the click copied something");
        for kept in [
            "code=settings-kept",
            "message_id=m-logged",
            "bytes=1234",
            "status=404",
            "status=401",
            "status=500",
        ] {
            assert!(copied.contains(kept), "{kept} is missing: {copied}");
        }
        for private in [
            "penguin",
            "payroll",
            "ada",
            ".xlsx",
            "tokenvalue",
            "Bearer",
            "linksecret",
            "http",
            "example.com",
        ] {
            assert!(!copied.contains(private), "{private} was copied: {copied}");
        }
        copied
    }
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
        let made = text(logs.path(), &about, now, MAX_BYTES);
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
