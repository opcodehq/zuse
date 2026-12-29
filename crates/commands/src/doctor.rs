//! `zuse doctor`: the engine's own checks, one line each, on the terminal.
use crate::serve::{identify_engine, recorded_ipc_port};
use futures::FutureExt as _;
use std::io::IsTerminal as _;
use std::path::PathBuf;
use std::time::Duration;
use unicode_width::UnicodeWidthStr as _;
use zuse_engine::InstanceLock;
use zuse_engine::doctor::{Engine, Subject, examine};
use zuse_i18n::{Localizer, messages::doctor as m};
use zuse_protocol::doctor::{Report, Status};

/// Prints the report and ends the process: 1 when it holds a problem, 0 when
/// all is fine or there are only warnings.
pub(crate) fn main(ipc_port: Option<u16>, json: bool, l10n: &Localizer) -> anyhow::Result<()> {
    let data_dir = crate::paths::data_dir();
    let subject = Subject {
        engine: find_engine(data_dir.clone(), ipc_port).boxed(),
        edge_url: crate::config::edge_url_from_env(),
        data_dir,
    };
    let runtime = tokio::runtime::Runtime::new()?;
    let report = runtime.block_on(examine(subject, l10n));
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        let columns = terminal_size::terminal_size().map(|(width, _)| usize::from(width.0));
        print!("{}", text(&report, columns, color, l10n));
    }
    // Ends here: a check that ran out of time may still wait on a thread.
    std::process::exit(i32::from(report.count(Status::Problem) > 0))
}

async fn find_engine(data_dir: PathBuf, requested: Option<u16>) -> Engine {
    let port = requested
        .or_else(|| recorded_ipc_port(&data_dir))
        .unwrap_or_else(crate::default_ipc_port);
    if InstanceLock::holder(&data_dir).is_none() {
        let connection = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port));
        return Engine::Stopped {
            port,
            port_taken: matches!(
                tokio::time::timeout(Duration::from_secs(1), connection).await,
                Ok(Ok(_))
            ),
        };
    }
    match identify_engine(&data_dir, port).await {
        Ok(client) => Engine::Answers(client.into()),
        Err(_) => Engine::Silent { port },
    }
}

/// `text` from `column` on, with what doesn't fit into `columns` on lines that
/// start at `indent`.
fn fold(text: &str, column: &mut usize, indent: usize, columns: usize) -> String {
    let mut folded = String::new();
    for (index, word) in text.split(' ').enumerate() {
        if index > 0 && *column + 1 + word.width() > columns {
            folded.push('\n');
            folded.push_str(&" ".repeat(indent));
            *column = indent;
        } else if index > 0 {
            folded.push(' ');
            *column += 1;
        }
        folded.push_str(word);
        *column += word.width();
    }
    folded
}

/// One line for each check. In a terminal with `columns`, a long one goes on
/// under its own text.
fn text(report: &Report, columns: Option<usize>, color: bool, l10n: &Localizer) -> String {
    let paint = |code: &str, text: &str| match color {
        true => format!("\x1b[{code}m{text}\x1b[0m"),
        false => text.to_owned(),
    };
    let widest = report.checks.iter().map(|check| check.title.width()).max();
    let indent = widest.unwrap_or_default() + 4;
    // Too narrow for two columns: the terminal breaks the lines itself.
    let columns = columns
        .filter(|columns| *columns >= indent + 24)
        .unwrap_or(usize::MAX);
    let mut lines = vec![format!(
        "zuse {} ({} {})\n",
        report.version, report.os, report.arch
    )];
    for check in &report.checks {
        let mark = match check.status {
            Status::Fine => paint("32", "✓"),
            Status::Warning => paint("33", "!"),
            Status::Problem => paint("31", "✗"),
        };
        let gap = " ".repeat(widest.unwrap_or_default() - check.title.width());
        let title = paint("1", &check.title);
        let mut detail = check.detail.clone();
        if check.fix.is_some() && !detail.ends_with(['.', '。']) {
            detail.push('.');
        }
        let mut column = indent;
        let detail = fold(&detail, &mut column, indent, columns);
        let mut line = format!("{mark} {title}{gap}  {detail}");
        if let Some(fix) = &check.fix {
            let fix = fold(&format!(" {fix}"), &mut column, indent, columns);
            line.push_str(&paint("36", &fix));
        }
        lines.push(line);
    }
    let (problems, warnings) = (report.count(Status::Problem), report.count(Status::Warning));
    lines.push(match problems + warnings {
        0 => format!("\n{}", m::summary_fine(l10n)),
        _ => format!(
            "\n{}",
            crate::remote::plain(m::summary_problems(
                l10n,
                problems.to_string(),
                warnings.to_string()
            ))
        ),
    });
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::doctor::Check;

    fn check(status: Status, title: &str, detail: &str, fix: Option<&str>) -> Check {
        Check {
            id: title.to_lowercase(),
            status,
            title: title.into(),
            detail: detail.into(),
            fix: fix.map(str::to_owned),
        }
    }

    #[test]
    fn each_check_is_one_line_and_says_the_fix() {
        let report = Report {
            version: "1.0.0".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            checks: vec![
                check(Status::Fine, "Git", "2.43.0", None),
                check(
                    Status::Warning,
                    "引擎",
                    "2.1.0, not signed in",
                    Some("Run `x`."),
                ),
                check(Status::Problem, "Engine", "It is silent.", Some("Restart.")),
            ],
        };
        assert_eq!(
            text(&report, None, false, &Localizer::default()),
            "zuse 1.0.0 (linux x86_64)\n\n\
             ✓ Git     2.43.0\n\
             ! 引擎    2.1.0, not signed in. Run `x`.\n\
             ✗ Engine  It is silent. Restart.\n\n\
             Problems: 1. Warnings: 1.\n"
        );
        assert!(
            text(&report, Some(35), false, &Localizer::default()).contains(
                "! 引擎    2.1.0, not signed in. Run\n          `x`.\n\
                 ✗ Engine  It is silent. Restart.\n"
            )
        );
    }
}
