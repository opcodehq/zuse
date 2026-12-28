//! Task-local gh launcher. The broker supplies one repository's user token only
//! to the real CLI child, never to arguments, gitconfig or a global environment.
use super::*;
use anyhow::Context;
use std::ffi::OsString;
pub const MANAGED_GH: &str = "/usr/bin/gh";

#[cfg(feature = "local-acceptance")]
mod local;
#[cfg(feature = "local-acceptance")]
pub use local::validate_runtime_api;

/// Where the managed gh lives. Root bases own it as root so the task user
/// cannot replace it. A home base (Prized has no root) installs it under
/// /home/prized/.zuse, owned by the only user there; the same exact-bytes and
/// mode checks apply, but nothing is protected from that user.
struct GhLayout {
    gh: &'static str,
    wrapper: &'static str,
    wrapper_bytes: &'static [u8],
    profile: &'static str,
    profile_bytes: &'static [u8],
    ancestors: &'static [&'static str],
    home: &'static str,
    user: &'static str,
    path: &'static str,
    /// Per-task profile marker naming the task's gh launcher.
    marker: &'static str,
    owned_by_task_user: bool,
}
static ROOT_LAYOUT: GhLayout = GhLayout {
    gh: MANAGED_GH,
    wrapper: MANAGED_WRAPPER,
    wrapper_bytes: MANAGED_WRAPPER_BYTES,
    profile: MANAGED_PROFILE,
    profile_bytes: MANAGED_PROFILE_BYTES,
    ancestors: &[
        "/opt",
        "/opt/zuse",
        "/opt/zuse/bin",
        "/etc",
        "/etc/profile.d",
    ],
    home: "/home/zuse",
    user: "zuse",
    path: "/opt/zuse/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    marker: "/home/zuse/.zuse-github-cli",
    owned_by_task_user: false,
};
static HOME_LAYOUT: GhLayout = GhLayout {
    gh: "/home/prized/.zuse/libexec/gh",
    wrapper: "/home/prized/.zuse/bin/gh",
    wrapper_bytes:
        b"#!/bin/sh\nexec /home/prized/.zuse/bin/zuse-cloud-runtime github-from-profile \"$@\"\n",
    profile: "/home/prized/.zuse/profile.d/zz-zuse-managed-bin.sh",
    profile_bytes: br#"# Zuse managed commands; retain an existing task-specific PATH prefix.
case ":${PATH:-}:" in
  *":/home/prized/.zuse/bin:"*) ;;
  *) PATH="/home/prized/.zuse/bin:${PATH:-/usr/bin:/bin}" ;;
esac
export PATH
"#,
    ancestors: &[
        "/home/prized/.zuse",
        "/home/prized/.zuse/bin",
        "/home/prized/.zuse/profile.d",
    ],
    home: "/home/prized",
    user: "prized",
    path: "/home/prized/.zuse/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    marker: "/home/prized/.zuse-github-cli",
    owned_by_task_user: true,
};
/// The runtime runs from the base it was installed with.
fn gh_layout() -> &'static GhLayout {
    let home = std::env::current_exe().is_ok_and(|exe| exe.starts_with("/home/prized/.zuse/"));
    if home { &HOME_LAYOUT } else { &ROOT_LAYOUT }
}
/// Owner of the managed files: root, or the task user on a home base.
fn managed_owner(layout: &GhLayout) -> u32 {
    if layout.owned_by_task_user {
        unsafe { libc::geteuid() }
    } else {
        0
    }
}
fn task_uid(layout: &GhLayout) -> u32 {
    if layout.owned_by_task_user {
        unsafe { libc::geteuid() }
    } else {
        10001
    }
}
fn supported_args(args: &[OsString]) -> bool {
    if args.first().is_some_and(|a| a == "auth") && args.get(1).is_none_or(|a| a != "status") {
        return false;
    }
    for (index, arg) in args.iter().enumerate() {
        let Some(option) = arg.to_str() else {
            return false;
        };
        // Cobra accepts joined/clustered shorthand options as well as -h HOST.
        // Auth status's -t/--show-token would otherwise export the broker token.
        let short = option.strip_prefix('-').filter(|v| !v.starts_with('-'));
        if short.is_some_and(|v| v.len() > 1 && v.contains('h'))
            || (args.first().is_some_and(|v| v == "auth")
                && (option.starts_with("--show-token") || short.is_some_and(|v| v.contains('t'))))
        {
            return false;
        }
        if let Some(value) = arg
            .to_str()
            .filter(|v| v.starts_with("http://") || v.starts_with("https://"))
        {
            let Ok(url) = reqwest::Url::parse(value) else {
                return false;
            };
            if url.scheme() != "https"
                || !matches!(url.host_str(), Some("github.com" | "api.github.com"))
                || !url.username().is_empty()
                || url.password().is_some()
                || url.port().is_some()
            {
                return false;
            }
        }

        if arg == "-h"
            && args
                .get(index + 1)
                .is_none_or(|value| value != "github.com")
        {
            return false;
        }
        if arg == "--hostname" && args.get(index + 1).is_none_or(|v| v != "github.com") {
            return false;
        }
        if arg
            .to_str()
            .is_some_and(|s| s.starts_with("--hostname=") && s != "--hostname=github.com")
        {
            return false;
        }
    }
    true
}
pub fn managed_cli_version() -> Result<String> {
    let (path, uid) = managed_binary()?;
    cli_version(&path, uid)
}
fn managed_binary() -> Result<(PathBuf, u32)> {
    #[cfg(feature = "local-acceptance")]
    if let Some(root) = local::root()? {
        return Ok((root.join("libexec/gh"), unsafe { libc::geteuid() }));
    }
    let layout = gh_layout();
    Ok((PathBuf::from(layout.gh), managed_owner(layout)))
}
fn cli_version(path: &Path, uid: u32) -> Result<String> {
    ensure!(
        std::fs::symlink_metadata(path)?.file_type().is_file(),
        "github_cli_managed_binary_missing"
    );
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path)?;
    ensure!(
        metadata.uid() == uid && metadata.permissions().mode() & 0o022 == 0,
        "github_cli_managed_binary_untrusted"
    );
    let output = std::process::Command::new(path)
        .arg("--version")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .output()?;
    ensure!(
        output.status.success() && output.stdout.len() <= 1024,
        "github_cli_version_invalid"
    );
    let line = std::str::from_utf8(&output.stdout)?
        .lines()
        .next()
        .unwrap_or_default();
    ensure!(
        line.starts_with("gh version 2.") && !line.chars().any(char::is_control),
        "github_cli_version_unsupported"
    );
    Ok(line.into())
}
const MANAGED_WRAPPER: &str = "/opt/zuse/bin/gh";
const MANAGED_WRAPPER_BYTES: &[u8] =
    b"#!/bin/sh\nexec /usr/local/bin/zuse-cloud-runtime github-from-profile \"$@\"\n";
const MANAGED_PROFILE: &str = "/etc/profile.d/zz-zuse-managed-bin.sh";
const MANAGED_PROFILE_BYTES: &[u8] =
    br#"# Zuse managed commands; retain an existing task-specific PATH prefix.
case ":${PATH:-}:" in
  *":/opt/zuse/bin:"*) ;;
  *) PATH="/opt/zuse/bin:${PATH:-/usr/bin:/bin}" ;;
esac
export PATH
"#;
fn controlled_directory(path: &Path, uid: u32) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o022 == 0,
        "github_cli_managed_ancestor_invalid"
    );
    Ok(())
}
fn managed_profile(path: &Path, uid: u32, expected: &[u8]) -> Result<()> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == uid
            && metadata.nlink() == 1
            && metadata.mode() & 0o777 == 0o644
            && metadata.len() <= 4096,
        "github_cli_managed_profile_invalid"
    );
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes == expected, "github_cli_managed_profile_invalid");
    Ok(())
}
fn wrapper_sha(path: &Path, expected_uid: u32, expected: &[u8]) -> Result<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == expected_uid
            && metadata.nlink() == 1
            && metadata.mode() & 0o022 == 0
            && metadata.mode() & 0o111 != 0
            && metadata.len() <= 4096,
        "github_cli_managed_wrapper_invalid"
    );
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes == expected, "github_cli_managed_wrapper_invalid");
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}
fn login_shell_proof(stdout: &[u8], success: bool, version: &str, wrapper: &str) -> bool {
    if !success || stdout.len() > 4096 {
        return false;
    }
    let Ok(text) = std::str::from_utf8(stdout) else {
        return false;
    };
    let mut lines = text.lines();
    lines.next() == Some(wrapper) && lines.next() == Some(version)
}
pub fn managed_cli_receipt() -> Result<crate::image::GithubCliReceipt> {
    #[cfg(feature = "local-acceptance")]
    if let Some(root) = local::root()? {
        return local::receipt(&root);
    }
    let version = managed_cli_version()?;
    let layout = gh_layout();
    let owner = managed_owner(layout);
    ensure!(
        std::fs::metadata(layout.gh)?.len() <= 128 * 1024 * 1024,
        "github_cli_managed_binary_invalid"
    );
    let bytes = std::fs::read(layout.gh)?;
    for path in layout.ancestors {
        controlled_directory(Path::new(path), owner)?;
    }
    managed_profile(Path::new(layout.profile), owner, layout.profile_bytes)?;
    let wrapper_sha256 = wrapper_sha(Path::new(layout.wrapper), owner, layout.wrapper_bytes)?;
    // Image-only probe: no task profile or credential is provisioned. GNU
    // timeout bounds profile startup; only command resolution/version run.
    let shell = std::process::Command::new("/usr/bin/timeout")
        .args([
            "--kill-after=1s",
            "5s",
            "/bin/bash",
            "-lc",
            "command -v gh && gh --version",
        ])
        .env_clear()
        .env("HOME", layout.home)
        .env("USER", layout.user)
        .env("LOGNAME", layout.user)
        .env("PATH", layout.path)
        .output()?;
    ensure!(
        login_shell_proof(
            &shell.stdout,
            shell.status.success(),
            &version,
            layout.wrapper
        ),
        "github_cli_managed_login_path_invalid"
    );
    Ok(crate::image::GithubCliReceipt {
        version,
        sha256: format!("{:x}", Sha256::digest(bytes)),
        wrapper_sha256: Some(wrapper_sha256),
        login_shell_resolved_managed: Some(true),
    })
}
impl GithubAuth {
    pub fn cli_directory(&self) -> PathBuf {
        self.directory.join("bin")
    }
    pub fn install_cli(&self, executable: &Path) -> Result<PathBuf> {
        managed_cli_version()?;
        let bin = self.directory.join("bin");
        std::fs::DirBuilder::new().mode(0o700).create(&bin)?;
        let path = bin.join("gh");
        // Everything interpolated here is non-secret and shell-quoted. The
        // managed executable implements validation, authority and child auth.
        let script = format!(
            "#!/bin/sh\nexec {} github-cli --socket {} --repository {} -- \"$@\"\n",
            shell_quote(executable),
            shell_quote(&self.socket),
            shell_quote(Path::new(&self.broker.repository))
        );
        crate::identity::atomic_write(&path, script.as_bytes())?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        crate::identity::atomic_write(
            &profile_marker()?.0,
            &serde_json::to_vec(
                &json!({"version":1,"workspaceId":self.broker.recipient.workspace,"launcher":path}),
            )?,
        )?;
        Ok(path)
    }
}
/// Decide which GitHub identity a `gh` invocation should use:
/// - `gh pr create`: follows the user's Commit author setting (`"commit"`).
/// - `gh auth ...`: uses the user's own token (`"user"`).
/// - Attaching a file: the user's own token. GitHub's upload endpoint takes
///   tokens from only some Apps.
/// - Comments, PR edits, reviews, issues and reads: default to the Zuse GitHub
///   App installation token (`"app"`), falling back to the user token only if
///   the server does not support App grants yet.
pub(crate) fn classify_cli_identity(args: &[OsString]) -> &'static str {
    let first = args.first().and_then(|a| a.to_str());
    let second = args.get(1).and_then(|a| a.to_str());
    let attaches = || {
        args.iter()
            .filter_map(|a| a.to_str())
            .any(|a| a == "--attach" || a.starts_with("--attach="))
    };
    match (first, second) {
        (Some("pr"), Some("create" | "new")) => "commit",
        (Some("auth"), _) => "user",
        (Some("pr" | "issue"), _) if attaches() => "user",
        _ => "app",
    }
}

pub fn run_cli(socket: &Path, repository: &str, args: &[OsString]) -> Result<i32> {
    ensure!(supported_args(args), "github_cli_managed_auth_required");
    ensure!(valid_repository(repository), "github_repository_invalid");
    managed_cli_version()?;
    let identity = classify_cli_identity(args);
    let input = format!(
        "protocol=https\nhost=github.com\npath={repository}.git\nzuse_identity={identity}\n\n"
    );
    let response = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(helper(socket, "get", input.as_bytes()))?;
    // A refusal carries no token but says why; show it like git does.
    let (response, message) = super::fork::split_message(&response);
    let secret = token(&response).inspect_err(|_| {
        if let Some(message) = &message {
            eprintln!("{message}");
        }
    })?;
    let opening = if super::open_pull_request::is_create(args) {
        use super::open_pull_request as open;
        let settings = open::Settings::read(&response);
        Some(
            open::arguments(args, &settings, open::read_body, open::body_file)
                .context("The pull request was not opened: its body could not be passed to gh")?,
        )
    } else {
        None
    };
    let args = match &opening {
        Some((args, notes)) => {
            for note in notes {
                eprintln!("{note}");
            }
            args.as_slice()
        }
        None => args,
    };
    exec_child(
        &managed_binary()?.0,
        args,
        &secret,
        &socket.with_extension("gh-config"),
    )
}
fn token(response: &[u8]) -> Result<Zeroizing<String>> {
    let value = std::str::from_utf8(response)?;
    let mut tokens = value
        .lines()
        .filter_map(|line| line.strip_prefix("password="));
    let token = tokens
        .next()
        .filter(|v| !v.is_empty() && v.len() <= 32768 && !v.chars().any(char::is_control))
        .ok_or_else(|| anyhow::anyhow!("github_credential_unavailable"))?;
    ensure!(tokens.next().is_none(), "github_credential_unavailable");
    Ok(Zeroizing::new(token.into()))
}
fn command(
    binary: &Path,
    args: &[OsString],
    secret: &str,
    config: &Path,
) -> Result<std::process::Command> {
    ensure!(
        binary.is_absolute() && binary.is_file(),
        "github_cli_managed_binary_missing"
    );
    if !config.exists() {
        std::fs::DirBuilder::new().mode(0o700).create(config)?;
    }
    let metadata = std::fs::symlink_metadata(config)?;
    ensure!(
        metadata.is_dir()
            && !metadata.file_type().is_symlink()
            && metadata.permissions().mode() & 0o077 == 0,
        "github_cli_config_invalid"
    );
    let mut command = std::process::Command::new(binary);
    command
        .args(args)
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN")
        .env_remove("GH_DEBUG")
        .env("GH_TOKEN", secret)
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_CONFIG_DIR", config);
    // Do not format/log command: its private OS child environment contains the
    // ephemeral token. ProcessRequest in the parent contains only this launcher.
    Ok(command)
}
fn exec_child(binary: &Path, args: &[OsString], secret: &str, config: &Path) -> Result<i32> {
    use std::os::unix::process::CommandExt;
    // Replace this launcher so cancellation targets the actual CLI process,
    // rather than leaving an orphan that might finish a write after timeout.
    Err(command(binary, args, secret, config)?.exec().into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn managed_directory_and_profile_reject_writable_or_redirected_entries() {
        use std::os::unix::fs::PermissionsExt;
        let temporary = tempfile::tempdir().unwrap();
        let directory = temporary.path().join("bin");
        std::fs::create_dir(&directory).unwrap();
        let uid = unsafe { libc::geteuid() };
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        controlled_directory(&directory, uid).unwrap();
        assert!(controlled_directory(&directory, u32::MAX).is_err());
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o775)).unwrap();
        assert!(controlled_directory(&directory, uid).is_err());
        let redirected = temporary.path().join("redirect");
        std::os::unix::fs::symlink(&directory, &redirected).unwrap();
        assert!(controlled_directory(&redirected, uid).is_err());
        let profile = temporary.path().join("profile");
        std::fs::write(&profile, MANAGED_PROFILE_BYTES).unwrap();
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o644)).unwrap();
        managed_profile(&profile, uid, MANAGED_PROFILE_BYTES).unwrap();
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o664)).unwrap();
        assert!(managed_profile(&profile, uid, MANAGED_PROFILE_BYTES).is_err());
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(&profile, b"export PATH=/wrong").unwrap();
        assert!(managed_profile(&profile, uid, MANAGED_PROFILE_BYTES).is_err());
        assert!(!login_shell_proof(
            b"/usr/local/bin/gh\ngh version 2.79.0\n",
            true,
            "gh version 2.79.0",
            MANAGED_WRAPPER
        ));
    }
    #[test]
    fn gh_auth_never_exports_tokens_or_overrides_the_pinned_host() {
        for args in [
            vec!["auth", "token"],
            vec!["auth", "login"],
            vec!["api", "--hostname=evil.test"],
            vec!["auth", "status", "-h", "evil.test"],
            vec!["auth", "status", "-hevil.test"],
            vec!["auth", "status", "-h=evil.test"],
            vec!["auth", "status", "-ah=evil.test"],
            vec!["auth", "status", "--show-token"],
            vec!["auth", "status", "--show-token=true"],
            vec!["auth", "status", "-t"],
            vec!["auth", "status", "-at"],
            vec!["api", "https://evil.test/resource"],
        ] {
            assert!(!supported_args(
                &args.into_iter().map(OsString::from).collect::<Vec<_>>()
            ));
        }
        assert!(supported_args(&[
            OsString::from("auth"),
            OsString::from("status")
        ]));
        assert!(supported_args(&[
            OsString::from("pr"),
            OsString::from("create"),
            OsString::from("--draft")
        ]));
        assert!(token(b"password=first\npassword=second\n").is_err());
        assert_eq!(
            classify_cli_identity(&[OsString::from("pr"), OsString::from("create")]),
            "commit"
        );
        assert_eq!(
            classify_cli_identity(&[OsString::from("pr"), OsString::from("comment")]),
            "app"
        );
        assert_eq!(
            classify_cli_identity(&[OsString::from("pr"), OsString::from("edit")]),
            "app"
        );
        assert_eq!(
            classify_cli_identity(&[OsString::from("issue"), OsString::from("comment")]),
            "app"
        );
        assert_eq!(
            classify_cli_identity(&[OsString::from("auth"), OsString::from("status")]),
            "user"
        );
        // GitHub refuses uploads from most Apps, so attaching needs the user's token.
        for attach in ["--attach", "--attach=video.mp4"] {
            assert_eq!(
                classify_cli_identity(&["pr", "comment", "5", attach].map(OsString::from)),
                "user"
            );
        }
    }
}

fn profile_launcher_at(marker: &Path, uid: u32) -> Result<PathBuf> {
    use std::{
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(marker)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == uid
            && metadata.nlink() == 1
            && metadata.permissions().mode() & 0o077 == 0
            && metadata.len() <= 4096,
        "github_cli_profile_invalid"
    );
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    let value: Value = serde_json::from_slice(&bytes)?;
    ensure!(value["version"] == 1, "github_cli_profile_invalid");
    let path = PathBuf::from(
        value["launcher"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("github_cli_profile_invalid"))?,
    );
    ensure!(
        path.is_absolute() && path.file_name() == Some(std::ffi::OsStr::new("gh")),
        "github_cli_profile_invalid"
    );
    let bin = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("github_cli_profile_invalid"))?;
    let root = bin
        .parent()
        .ok_or_else(|| anyhow::anyhow!("github_cli_profile_invalid"))?;
    ensure!(
        bin.file_name() == Some(std::ffi::OsStr::new("bin"))
            && root
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("zuse-git-")),
        "github_cli_profile_invalid"
    );
    for (entry, is_directory) in [(path.as_path(), false), (bin, true), (root, true)] {
        let stat = std::fs::symlink_metadata(entry)?;
        ensure!(
            !stat.file_type().is_symlink()
                && stat.uid() == uid
                && stat.permissions().mode() & 0o077 == 0
                && (if is_directory {
                    stat.is_dir()
                } else {
                    stat.is_file()
                }),
            "github_cli_profile_invalid"
        );
    }
    Ok(path)
}
pub fn run_profile(args: &[OsString]) -> Result<i32> {
    use std::os::unix::process::CommandExt;
    if args.len() == 1 && matches!(args[0].to_str(), Some("--version" | "-v")) {
        managed_cli_version()?;
        return Err(std::process::Command::new(managed_binary()?.0)
            .arg("--version")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .exec()
            .into());
    }
    let (marker, uid) = profile_marker()?;
    let path = profile_launcher_at(&marker, uid)?;
    Err(std::process::Command::new(path).args(args).exec().into())
}
pub(super) fn clear_profile(directory: &Path) {
    let Ok((marker, _)) = profile_marker() else {
        return;
    };
    if let Ok(value) = std::fs::read(&marker)
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).map_err(std::io::Error::other))
    {
        if value["launcher"]
            .as_str()
            .is_some_and(|p| Path::new(p).starts_with(directory))
        {
            let _ = std::fs::remove_file(marker);
        }
    }
}

fn profile_marker() -> Result<(PathBuf, u32)> {
    #[cfg(feature = "local-acceptance")]
    if local::root()?.is_some() {
        let home = std::env::var_os("HOME").context("Local guest home is required")?;
        return Ok((PathBuf::from(home).join(".zuse-github-cli"), unsafe {
            libc::geteuid()
        }));
    }
    let layout = gh_layout();
    Ok((PathBuf::from(layout.marker), task_uid(layout)))
}
