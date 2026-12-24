//! Putting the bundled Linux engine into a distribution.
//!
//! The archive goes in over stdin, so it needs neither the Windows drives
//! mounted in the distribution nor a path both sides agree on. An engine is
//! unpacked beside its final place, run once, and only then moved there, so a
//! directory that exists is complete. Its name is the archive's digest: an
//! updated app installs beside the old engine and removes that one after.
use crate::{Error, Launcher, failure, tail};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Beside the Windows app's executable.
const ARCHIVE: &str = "wsl/engine.tar.gz";
/// Where engines live, below the distribution user's home.
const ROOT: &str = ".local/share/zuse-wsl";
/// A cold distribution on a slow disk takes a while; a stuck one must end.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(240);

/// The Linux engine this app carries.
#[derive(Clone, Debug)]
pub struct Bundle {
    archive: PathBuf,
    digest: String,
}

impl Bundle {
    /// The archive packaged with this app, or `ZUSE_WSL_ENGINE` for a
    /// development build.
    pub fn find() -> Result<Self, Error> {
        let archive = std::env::var_os("ZUSE_WSL_ENGINE")
            .map(PathBuf::from)
            .or_else(|| Some(std::env::current_exe().ok()?.parent()?.join(ARCHIVE)))
            .ok_or_else(missing)?;
        Self::at(&archive)
    }

    /// An archive with its digest beside it, in `<archive>.sha256`.
    pub fn at(archive: &Path) -> Result<Self, Error> {
        let mut sidecar = archive.as_os_str().to_owned();
        sidecar.push(".sha256");
        let digest = std::fs::read_to_string(sidecar).map_err(|_| missing())?;
        let digest = digest.split_whitespace().next().unwrap_or_default();
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(missing());
        }
        Ok(Self {
            archive: archive.to_owned(),
            digest: digest.to_ascii_lowercase(),
        })
    }

    fn id(&self) -> &str {
        &self.digest[..32]
    }

    /// The installed engine, relative to the distribution user's home.
    pub(crate) fn program(&self) -> String {
        format!("./{ROOT}/{}/zuse", self.id())
    }
}

fn missing() -> Error {
    Error::Unsupported("This build of Zuse has no Linux engine for WSL. Reinstall Zuse.".into())
}

/// `$1` is the engines' directory below home, `$2` this engine's name.
/// Prints `ready`, `arch <machine>`, or `stage <name>` for an empty one.
const PREPARE: &str = r#"set -eu
umask 077
machine=$(uname -m)
if [ "$machine" != x86_64 ]; then echo "arch $machine"; exit 0; fi
mkdir -p "$HOME/$1"
cd "$HOME/$1"
if [ -x "$2/zuse" ]; then echo ready; exit 0; fi
stage=$(mktemp -d ".stage.XXXXXX")
echo "stage $stage"
"#;

/// `$3` is the unpacked stage. Another window may have installed the same
/// engine meanwhile, which is as good. Engines still running keep their
/// files: they start themselves again as an agent's tools.
const FINISH: &str = r#"set -eu
cd "$HOME/$1"
if ! "./$3/zuse" --version; then rm -rf "./$3"; exit 3; fi
if [ ! -x "$2/zuse" ]; then mv -T "./$3" "./$2" 2>/dev/null || [ -x "$2/zuse" ]; fi
rm -rf "./$3"
here=$(pwd -P)
for old in *; do
  case "$old" in "$2"|'*') continue ;; esac
  if ls -l /proc/[0-9]*/exe 2>/dev/null | grep -qF "$here/$old/"; then continue; fi
  rm -rf "./$old"
done
find . -maxdepth 1 -name '.stage.*' -mmin +60 -exec rm -rf {} + 2>/dev/null || true
echo installed
"#;

/// Install `bundle` in `distro` unless it is there.
pub(crate) async fn install(
    launcher: &Launcher,
    distro: &str,
    bundle: &Bundle,
) -> Result<(), Error> {
    tokio::time::timeout(INSTALL_TIMEOUT, unpack(launcher, distro, bundle))
        .await
        .map_err(|_| Error::Unreachable(format!("Setting up Zuse in {distro} took too long.")))?
}

async fn unpack(launcher: &Launcher, distro: &str, bundle: &Bundle) -> Result<(), Error> {
    let answer = script(launcher, distro, PREPARE, &[ROOT, bundle.id()]).await?;
    let stage = match answer.split_once(' ') {
        _ if answer == "ready" => return Ok(()),
        Some(("arch", machine)) => {
            return Err(Error::Unsupported(format!(
                "Zuse needs a 64-bit Intel or AMD Linux distribution; {distro} is {machine}."
            )));
        }
        Some(("stage", stage))
            if stage.starts_with(".stage.")
                && stage.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') =>
        {
            stage.to_owned()
        }
        _ => return Err(failure(distro, &answer)),
    };
    tracing::info!(distro, "installing the Linux engine");
    let started = std::time::Instant::now();
    extract(launcher, distro, bundle, &format!("{ROOT}/{stage}")).await?;
    script(launcher, distro, FINISH, &[ROOT, bundle.id(), &stage]).await?;
    tracing::info!(
        distro,
        ms = started.elapsed().as_millis() as u64,
        "installed the Linux engine"
    );
    Ok(())
}

/// Run a script given on stdin and return the last line it printed.
async fn script(
    launcher: &Launcher,
    distro: &str,
    script: &str,
    arguments: &[&str],
) -> Result<String, Error> {
    let mut program = vec!["sh", "-s", "--"];
    program.extend(arguments);
    let mut command = launcher.exec(distro, &program);
    let mut child = command.stdin(Stdio::piped()).spawn().map_err(spawn_error)?;
    if let Some(mut stdin) = child.stdin.take() {
        // A distribution that fails to start closes this early; its own
        // message says why.
        let _ = stdin.write_all(script.as_bytes()).await;
    }
    let output = child.wait_with_output().await.map_err(spawn_error)?;
    if !output.status.success() {
        let mut said = output.stderr;
        if said.iter().all(u8::is_ascii_whitespace) {
            said = output.stdout;
        }
        return Err(failure(distro, &tail(&said)));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.lines().last().unwrap_or_default().trim().to_owned())
}

/// Send the archive into `stage`, checking it on the way.
async fn extract(
    launcher: &Launcher,
    distro: &str,
    bundle: &Bundle,
    stage: &str,
) -> Result<(), Error> {
    let mut archive = tokio::fs::File::open(&bundle.archive)
        .await
        .map_err(|_| missing())?;
    let mut command = launcher.exec(distro, &["tar", "-xzf", "-", "-C", stage]);
    let mut child = command.stdin(Stdio::piped()).spawn().map_err(spawn_error)?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let send = async move {
        let mut digest = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        loop {
            let read = archive.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            stdin.write_all(&buffer[..read]).await?;
        }
        stdin.shutdown().await?;
        Ok::<_, std::io::Error>(hex::encode(digest.finalize()))
    };
    let (sent, output) = tokio::join!(send, child.wait_with_output());
    let output = output.map_err(spawn_error)?;
    if !output.status.success() {
        return Err(failure(distro, &tail(&output.stderr)));
    }
    match sent {
        Ok(digest) if digest == bundle.digest => Ok(()),
        Ok(_) => Err(Error::Unsupported(
            "Zuse's Linux engine is damaged. Reinstall Zuse.".into(),
        )),
        Err(error) => Err(failure(distro, &error.to_string())),
    }
}

pub(crate) fn spawn_error(error: std::io::Error) -> Error {
    Error::Unreachable(format!("Couldn't run wsl.exe: {error}"))
}
