//! Managed CLI checks for the workspace-local acceptance image layout.
use super::*;

pub fn validate_runtime_api(raw: Option<&str>) -> Result<()> {
    if root()?.is_some() {
        let url = reqwest::Url::parse(raw.context("Local guest API URL is required")?)?;
        ensure!(
            url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.username().is_empty()
                && url.password().is_none(),
            "Local guest requires a loopback API"
        );
    }
    Ok(())
}

pub(super) fn root() -> Result<Option<PathBuf>> {
    let Some(raw) = std::env::var_os("ZUSE_LOCAL_GH_ROOT") else {
        return Ok(None);
    };
    let origin = reqwest::Url::parse(&std::env::var("ZUSE_LOCAL_DIRECTORY_ORIGIN")?)?;
    ensure!(
        std::env::var("ZUSE_DEPLOYMENT_ENVIRONMENT").as_deref() == Ok("local")
            && origin.scheme() == "http"
            && origin.host_str() == Some("127.0.0.1")
            && origin.username().is_empty()
            && origin.password().is_none()
            && origin.path() == "/"
            && origin.query().is_none()
            && origin.fragment().is_none(),
        "Local managed CLI requires the loopback directory"
    );
    let root = PathBuf::from(raw);
    ensure!(
        root.is_absolute() && root.canonicalize()? == root,
        "Invalid local managed CLI root"
    );
    Ok(Some(root))
}

pub(super) fn receipt(root: &Path) -> Result<crate::image::GithubCliReceipt> {
    let uid = unsafe { libc::geteuid() };
    for directory in [root.to_path_buf(), root.join("bin"), root.join("libexec")] {
        controlled_directory(&directory, uid)?;
    }
    let gh = root.join("libexec/gh");
    let version = cli_version(&gh, uid)?;
    ensure!(
        std::fs::metadata(&gh)?.len() <= 128 * 1024 * 1024,
        "github_cli_managed_binary_invalid"
    );
    let wrapper = root.join("bin/gh");
    let wrapper_bytes = format!(
        "#!/bin/sh\nexec {} github-from-profile \"$@\"\n",
        shell_quote(&std::env::current_exe()?),
    );
    let wrapper_sha256 = wrapper_sha(&wrapper, uid, wrapper_bytes.as_bytes())?;
    let profile = root.join("profile.sh");
    let profile_bytes = format!("export PATH={}:\"$PATH\"\n", shell_quote(&root.join("bin")));
    managed_profile(&profile, uid, profile_bytes.as_bytes())?;
    let shell = std::process::Command::new("/usr/bin/timeout")
        .args([
            "--kill-after=1s",
            "5s",
            "/bin/bash",
            "-lc",
            ". \"$1\" && command -v gh && gh --version",
            "local-gh",
        ])
        .arg(&profile)
        .env_clear()
        .env("ZUSE_DEPLOYMENT_ENVIRONMENT", "local")
        .env(
            "ZUSE_LOCAL_DIRECTORY_ORIGIN",
            std::env::var("ZUSE_LOCAL_DIRECTORY_ORIGIN")?,
        )
        .env("ZUSE_LOCAL_GH_ROOT", root)
        .output()?;
    ensure!(
        login_shell_proof(
            &shell.stdout,
            shell.status.success(),
            &version,
            wrapper.to_str().context("Invalid wrapper path")?
        ),
        "github_cli_managed_login_path_invalid"
    );
    Ok(crate::image::GithubCliReceipt {
        version,
        sha256: format!("{:x}", Sha256::digest(std::fs::read(gh)?)),
        wrapper_sha256: Some(wrapper_sha256),
        login_shell_resolved_managed: Some(true),
    })
}
