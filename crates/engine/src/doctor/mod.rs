//! What is wrong with this installation, and how to fix it.
//!
//! [`examine`] runs every check side by side and gives each its own time, so
//! one that hangs costs one line. It works without a running engine, changes
//! nothing, and its report holds only versions, sizes, counts and names of
//! programs: no paths, computer names, accounts or keys, and no error text
//! from elsewhere that could hold them. It is safe to paste anywhere.
mod agents;
mod computer;
mod zuse;

use futures::future::BoxFuture;
use futures::{FutureExt as _, StreamExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use zuse_i18n::{Localizer, messages::doctor as m};
use zuse_protocol::doctor::{Check, Report, Status};
use zuse_rpc::RpcClient;

/// What one check may take. Agents written in Python or Node need a second or
/// two on a busy computer.
const LIMIT: Duration = Duration::from_secs(10);

/// The installation to examine.
pub struct Subject {
    pub data_dir: PathBuf,
    /// Where releases come from, as [`zuse_update`] takes it.
    pub edge_url: String,
    /// Looked up beside the other checks, because it can take a while.
    pub engine: BoxFuture<'static, Engine>,
}

/// The engine that owns the data folder.
#[derive(Clone)]
pub enum Engine {
    Answers(Arc<RpcClient>),
    /// It holds the folder, but nothing of it answers on this port.
    Silent {
        port: u16,
    },
    Stopped {
        port: u16,
        /// Another program listens where this engine would.
        port_taken: bool,
    },
}

/// Run every check. Texts are in the language of `l10n`.
pub async fn examine(subject: Subject, l10n: &Localizer) -> Report {
    let Subject {
        data_dir,
        edge_url,
        engine,
    } = subject;
    let data_dir = data_dir.as_path();
    let engine = engine.shared();
    // Many tools are only on the PATH the login shell sets up. Ask it once.
    let path = async {
        let _ = tokio::task::spawn_blocking(zuse_providers::shell_env::login_shell_path).await;
    }
    .boxed()
    .shared();

    let checks: Vec<BoxFuture<'_, Vec<Check>>> = vec![
        one(
            "zuse",
            "Zuse".into(),
            l10n,
            zuse::version(data_dir, &edge_url, l10n),
        ),
        one(
            "engine",
            m::title_engine(l10n),
            l10n,
            zuse::engine(engine.clone(), l10n),
        ),
        one(
            "account",
            m::title_account(l10n),
            l10n,
            zuse::account(data_dir, l10n),
        ),
        one(
            "data-folder",
            m::title_data_folder(l10n),
            l10n,
            computer::data_folder(data_dir, l10n),
        ),
        one(
            "disk-space",
            m::title_disk_space(l10n),
            l10n,
            computer::disk_space(data_dir, l10n),
        ),
        agents::installed(data_dir, path.clone(), l10n).boxed(),
        one("git", "Git".into(), l10n, computer::git(path.clone(), l10n)),
        one(
            "github-cli",
            "GitHub CLI".into(),
            l10n,
            computer::github(path, l10n),
        ),
        one(
            "remote-access",
            m::title_remote_access(l10n),
            l10n,
            zuse::remote_access(engine.clone(), l10n),
        ),
        some(
            "service",
            m::title_service(l10n),
            l10n,
            zuse::service(engine, l10n),
        ),
        some("wsl", "WSL".into(), l10n, computer::wsl(l10n)),
    ];
    let count = checks.len();
    let checks = futures::stream::iter(checks).buffered(count).concat().await;
    Report {
        version: zuse_update::current_version().into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        checks: checks.into_iter().map(without_isolates).collect(),
    }
}

/// What a check found, before it gets its place in the report.
struct Finding {
    status: Status,
    detail: String,
    fix: Option<String>,
}

fn fine(detail: String) -> Finding {
    Finding {
        status: Status::Fine,
        detail,
        fix: None,
    }
}
fn warning(detail: String, fix: String) -> Finding {
    Finding {
        status: Status::Warning,
        detail,
        fix: Some(fix),
    }
}
fn problem(detail: String, fix: String) -> Finding {
    Finding {
        status: Status::Problem,
        detail,
        fix: Some(fix),
    }
}

/// `check` as a line of the report, unless it has nothing to say here.
async fn line(
    id: String,
    title: String,
    l10n: &Localizer,
    check: impl Future<Output = Option<Finding>>,
) -> Option<Check> {
    let found = tokio::time::timeout(LIMIT, check)
        .await
        .unwrap_or_else(|_| Some(warning(m::timeout(l10n), m::fix_timeout(l10n))))?;
    Some(Check {
        id,
        status: found.status,
        title,
        detail: found.detail,
        fix: found.fix,
    })
}

fn some<'a>(
    id: &str,
    title: String,
    l10n: &'a Localizer,
    check: impl Future<Output = Option<Finding>> + Send + 'a,
) -> BoxFuture<'a, Vec<Check>> {
    line(id.into(), title, l10n, check)
        .map(Vec::from_iter)
        .boxed()
}

fn one<'a>(
    id: &str,
    title: String,
    l10n: &'a Localizer,
    check: impl Future<Output = Finding> + Send + 'a,
) -> BoxFuture<'a, Vec<Check>> {
    some(id, title, l10n, check.map(Some))
}

/// The localizer wraps values in invisible marks, which would travel along
/// when somebody copies a command or a link out of the report.
fn without_isolates(mut check: Check) -> Check {
    let clean = |text: &mut String| text.retain(|c| !matches!(c, '\u{2068}' | '\u{2069}'));
    clean(&mut check.detail);
    check.fix.iter_mut().for_each(clean);
    check
}

/// Run something that may wait for the disk away from the async threads.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

/// The closest folder to `path` that exists.
fn existing(path: &Path) -> Option<&Path> {
    path.ancestors().find(|folder| folder.is_dir())
}

#[cfg(test)]
mod tests;
