//! `zuse update` — check for and apply a newer release, natively (the same
//! flow `edge/src/install.sh` performs: download → verify → symlink swap →
//! service restart). macOS app bundles swap the bundle instead, a Windows
//! installation opens the new Setup, and an AUR package names the command to
//! run. Source builds are report-only.

use anyhow::bail;
use zuse_update::{InstallKind, PackageManager, current_version, version_newer};

/// `--check` prints the verdict and exits (nonzero when an update is available,
/// so scripts can gate on it).
pub async fn update(edge_url: &str, check_only: bool) -> anyhow::Result<()> {
    let channel = zuse_update::load_channel(&crate::paths::data_dir())?;
    let manifest = zuse_update::fetch_latest_for_channel(edge_url, channel).await?;
    let current = current_version();
    if !version_newer(&manifest.version, current) {
        println!(
            "zuse {current} is up to date (latest: {}).",
            manifest.version
        );
        return Ok(());
    }
    println!("zuse {current} → {} available", manifest.version);
    if check_only {
        std::process::exit(1);
    }

    if let Some(root) = std::env::current_exe()
        .ok()
        .and_then(|exe| zuse_update::cli::install_root(&exe))
    {
        println!(
            "downloading {}…",
            zuse_update::cli::artifact(&manifest.version)
        );
        zuse_update::cli::update(edge_url, &manifest, &root).await?;
        println!(
            "installed {} — restart a running server to use the new version.",
            manifest.version
        );
        return Ok(());
    }
    if let Some((manager, command)) = PackageManager::detect()
        .and_then(|manager| Some((manager, manager.update_command(&manifest.version)?)))
    {
        bail!(
            "Zuse was installed with {}. Update it with: {command}",
            manager.name()
        );
    }
    let install = zuse_update::detect_install();
    if let Some(blocker) = install.desktop_update_blocker() {
        bail!("{blocker}");
    }
    match install {
        install @ InstallKind::LinuxPackage { .. } => in_place(&install, edge_url, &manifest).await,
        #[cfg(target_os = "linux")]
        install @ InstallKind::LinuxSystem(_) => in_place(&install, edge_url, &manifest).await,
        InstallKind::Managed { app_root } => {
            println!(
                "downloading {}…",
                zuse_update::headless_artifact(&manifest.version)
            );
            zuse_update::stage_headless(edge_url, &manifest, &app_root).await?;
            zuse_update::apply_headless(&app_root, &manifest.version)?;
            println!(
                "installed {} (current → {})",
                app_root.join(&manifest.version).display(),
                manifest.version
            );
            match zuse_update::restart_service() {
                Ok(()) => println!("engine service restarted."),
                Err(err) => println!(
                    "note: service restart failed ({err:#}) — restart the engine manually to finish."
                ),
            }
            Ok(())
        }
        InstallKind::MacApp { bundle } => {
            println!(
                "downloading {}…",
                zuse_update::mac_app_artifact(&manifest.version)
            );
            let data_dir = crate::paths::data_dir();
            let staged = zuse_update::stage_mac_app(edge_url, &manifest, &data_dir).await?;
            zuse_update::apply_mac_app(&staged, &bundle)?;
            println!("updated {} — relaunch Zuse to finish.", bundle.display());
            Ok(())
        }
        #[cfg(windows)]
        InstallKind::WindowsPortable { directory } => {
            let staged = zuse_update::windows::stage(edge_url, &manifest, &directory).await?;
            zuse_update::windows::apply(&staged, &directory, false)?;
            crate::daemon::restart_own()?;
            println!("updated to {} — relaunch Zuse to finish.", manifest.version);
            Ok(())
        }
        #[cfg(windows)]
        install @ InstallKind::WindowsSetup { .. } => {
            println!("downloading Zuse Setup {}…", manifest.version);
            let staged = install
                .stage_desktop(edge_url, &manifest, &crate::paths::data_dir())
                .await?;
            zuse_update::windows::launch_setup(&staged)?;
            println!("Zuse Setup launched — follow its prompts to finish updating.");
            Ok(())
        }
        InstallKind::Unmanaged => {
            bail!(
                "this binary is not update-managed (source build or hand-copied).\n\
                 Linux: with the .deb or .rpm, run `zuse update` without sudo; otherwise curl -fsSL https://zuse.sh/install.sh | sh, or run install.sh from the release tarball\n\
                 macOS: download the new Zuse.app dmg, or rebuild from source.\n\
                 Windows: install with the Zuse setup .exe from {}, or rebuild from source.",
                zuse_update::release_page(&manifest.version)
            )
        }
    }
}

async fn in_place(
    install: &InstallKind,
    edge_url: &str,
    manifest: &zuse_update::Manifest,
) -> anyhow::Result<()> {
    println!("downloading {}…", manifest.version);
    let staged = install
        .stage_desktop(edge_url, manifest, &crate::paths::data_dir())
        .await?;
    install.apply_desktop(&staged, false)?;
    println!("updated to {} — relaunch Zuse to finish.", manifest.version);
    Ok(())
}
