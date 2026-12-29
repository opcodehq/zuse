//! Windows updates: a copy that Setup installed runs the next release's Setup,
//! without questions from the app and interactively from `zuse update`. An
//! explicit `zuse-update.json` feed supports standalone executable swaps.
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const CONFIG: &str = "zuse-update.json";
/// The running image, moved aside during a swap. A running executable can be
/// renamed but not deleted, so the file survives until the process exits and
/// is removed by the relaunched instance (or the next update attempt).
const BACKUP: &str = "zuse.exe.old";
/// Deterministic name for the copy that becomes the next installation; a
/// crash between the two renames leaves at most this file behind.
const INCOMING: &str = ".zuse-update-incoming.exe";
/// The installer's uninstall entry (`AppId` in `dist/windows/zuse.iss`, plus
/// Inno Setup's `_is1` suffix). Settings → Apps reads `DisplayVersion` here.
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{9F205C0E-713D-4D26-8F91-835151E78F9A}_is1";

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn user_registry_string(key: &str, name: &str) -> Option<std::ffi::OsString> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};

    let mut value = vec![0u16; 32768];
    let mut bytes = std::mem::size_of_val(value.as_slice()) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = value.iter().position(|&c| c == 0)?;
    Some(std::ffi::OsString::from_wide(&value[..end]))
}

fn setup_directory() -> Option<PathBuf> {
    let dir = PathBuf::from(user_registry_string(UNINSTALL_KEY, "InstallLocation")?);
    dir.is_absolute().then_some(dir)
}

/// A portable copy or source build can coexist with a registered installation.
fn is_setup_install() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_setup_executable(&exe))
}

pub(super) fn is_setup_executable(exe: &Path) -> bool {
    let Some(installed) = setup_directory().map(|dir| dir.join("zuse.exe")) else {
        return false;
    };
    match (exe.canonicalize(), installed.canonicalize()) {
        (Ok(exe), Ok(installed)) => exe == installed,
        _ => false,
    }
}

fn setup_artifact(manifest: &super::Manifest) -> anyhow::Result<String> {
    let version = semver::Version::parse(&manifest.version)?;
    let file = format!(
        "zuse-{version}-windows-{}-setup.exe",
        std::env::consts::ARCH
    );
    ensure!(
        manifest.files.get(&file).is_some_and(|meta| {
            meta.sha256
                .as_ref()
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        }),
        "Windows updates require a SHA-256 checksum for {file}"
    );
    Ok(file)
}

/// Download and verify the release's Setup, or reuse a copy of the same file.
pub async fn stage_setup(
    edge_url: &str,
    manifest: &super::Manifest,
    data_dir: &Path,
) -> anyhow::Result<PathBuf> {
    let file = setup_artifact(manifest)?;
    let directory = data_dir.join("updates").join(&manifest.version);
    let staged = directory.join(&file);
    let expected = manifest.files[&file].sha256.as_deref().unwrap_or_default();
    if verify_digest(&staged, expected).is_err() {
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory)
            .with_context(|| format!("creating {}", directory.display()))?;
        super::download_release_file(edge_url, manifest, &file, &staged).await?;
    }
    std::fs::write(directory.join("sha256"), expected)?;
    Ok(staged)
}

/// Setup replaces the entire package, including this running CLI. Launch it
/// interactively and exit rather than waiting with zuse.exe locked.
pub fn launch_setup(staged: &Path) -> anyhow::Result<()> {
    verify(staged)?;
    std::process::Command::new(staged)
        .spawn()
        .context("launching Zuse Setup")?;
    Ok(())
}

/// Run a staged Setup without questions once this process has exited. Setup
/// changes nothing when another process still runs the installed Zuse, and
/// with `relaunch` it opens the app again either way (`dist/windows/zuse.iss`).
pub fn apply_setup(staged: &Path, directory: &Path, relaunch: bool) -> anyhow::Result<()> {
    verify(staged)?;
    ensure!(!session_is_ending(), "Windows is shutting down");
    // Quitting the app leaves the service and its agents at work. They stop
    // only for a restart that someone asked for.
    ensure!(
        relaunch || !service_installed(),
        "the background service may be working"
    );
    let program = directory.join("zuse.exe");
    std::process::Command::new(staged)
        .args(setup_arguments(
            staged,
            std::process::id(),
            relaunch.then_some(&program),
        ))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("launching Zuse Setup")?;
    Ok(())
}

fn setup_arguments(staged: &Path, app: u32, relaunch: Option<&Path>) -> Vec<std::ffi::OsString> {
    let with_path = |name: &str, path: &Path| {
        let mut argument = std::ffi::OsString::from(name);
        argument.push(path);
        argument
    };
    let mut arguments: Vec<std::ffi::OsString> = [
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/NOCLOSEAPPLICATIONS",
    ]
    .map(Into::into)
    .into();
    arguments.push(format!("/WaitFor={app}").into());
    arguments.push(with_path("/LOG=", &staged.with_file_name("setup.log")));
    arguments.extend(relaunch.map(|program| with_path("/Relaunch=", program)));
    arguments
}

/// Signing out or shutting down quits the app too, and would cut Setup off.
fn session_is_ending() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// Whether `zuse daemon install` was run for this account.
fn service_installed() -> bool {
    std::env::var_os("LOCALAPPDATA").is_some_and(|local| {
        Path::new(&local)
            .join(r"Zuse\service\service.json")
            .exists()
    })
}

#[derive(serde::Deserialize)]
struct Config {
    releases_url: String,
}

pub(super) fn is_managed(exe: &Path) -> bool {
    exe.file_name().is_some_and(|name| name == "zuse.exe")
        && exe.parent().is_some_and(|dir| dir.join(CONFIG).is_file())
}

pub(super) fn release_url() -> anyhow::Result<Option<String>> {
    let exe = std::env::current_exe()?;
    if !is_managed(&exe) {
        return Ok(None);
    }
    let config: Config = serde_json::from_slice(&std::fs::read(exe.with_file_name(CONFIG))?)
        .context("reading Windows update configuration")?;
    super::validate_release_override(&config.releases_url).map(Some)
}

pub fn artifact(version: &str) -> String {
    format!("zuse-{version}-windows-{}.exe", std::env::consts::ARCH)
}

/// Download next to the installation, verifying its mandatory checksum.
/// Each attempt has its own directory, so failed or concurrent downloads cannot
/// leave a reusable, partially staged executable.
pub async fn stage(
    edge_url: &str,
    manifest: &super::Manifest,
    directory: &Path,
) -> anyhow::Result<PathBuf> {
    ensure!(
        manifest
            .version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
        "invalid Windows release version"
    );
    let file = artifact(&manifest.version);
    let expected = manifest
        .files
        .get(&file)
        .and_then(|meta| meta.sha256.as_deref())
        .context("Windows updates require a SHA-256 checksum")?;
    ensure!(
        expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid SHA-256 checksum"
    );
    let temporary = tempfile::Builder::new()
        .prefix(".zuse-update-")
        .tempdir_in(directory)?;
    let staged = temporary.path().join("zuse.exe");
    super::download_release_file(edge_url, manifest, &file, &staged).await?;
    std::fs::write(temporary.path().join("sha256"), expected)?;
    std::fs::write(temporary.path().join("version"), &manifest.version)?;
    verify(&staged)?;
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio::process::Command::new(&staged)
            .arg("--version")
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("staged executable version check timed out")??;
    ensure!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).trim()
                == format!("zuse {}", manifest.version),
        "staged executable has the wrong version or cannot run"
    );
    let _ = temporary.keep();
    Ok(staged)
}

fn verify(staged: &Path) -> anyhow::Result<()> {
    let expected = std::fs::read_to_string(staged.with_file_name("sha256"))?;
    verify_digest(staged, expected.trim())
}

fn verify_digest(path: &Path, expected: &str) -> anyhow::Result<()> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    ensure!(
        format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(expected),
        "staged update checksum mismatch"
    );
    Ok(())
}

/// Replace the running executable with the staged update.
///
/// A hand-rolled swap replaces `self-replace` here: that crate renames the
/// running executable away and schedules its deletion *before* copying the
/// replacement back, so a failed copy (disk full, antivirus lock) left no
/// launchable installation. This swap copies first, moves the running image
/// aside only when the replacement is verified in place, and restores the
/// previous executable on every failure after that move. The relaunch cleanup
/// and [`Self::recover_from_backup`] cover the leftovers of a hard crash
/// between the two renames.
pub fn apply(staged: &Path, directory: &Path, relaunch: bool) -> anyhow::Result<()> {
    let installed = directory.join("zuse.exe");
    ensure!(
        std::env::current_exe()?.canonicalize()? == installed.canonicalize()?,
        "update must run from its installation"
    );
    verify(staged)?;
    recover_from_backup(&installed)?;
    swap_into_place(staged, &installed)?;
    if let Ok(version) = std::fs::read_to_string(staged.with_file_name("version")) {
        refresh_installer_version(version.trim());
    }
    if relaunch {
        relaunch_after_exit(&installed).context("relaunching updated application")?;
    }
    let _ = std::fs::remove_file(staged);
    let _ = std::fs::remove_file(staged.with_file_name("sha256"));
    let _ = std::fs::remove_file(staged.with_file_name("version"));
    if let Some(parent) = staged.parent() {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
}

/// Start `program` so that it opens the app once this process has exited.
pub(crate) fn relaunch_after_exit(program: &Path) -> std::io::Result<()> {
    std::process::Command::new(program)
        .args(["--wait-for-exit", &std::process::id().to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
}

/// Settle leftovers from a previous swap: restore the backup when the
/// installation itself is missing (a crash between the two renames), or drop
/// the backup when the installation is already in place.
fn recover_from_backup(installed: &Path) -> anyhow::Result<()> {
    let Some(directory) = installed.parent() else {
        return Ok(());
    };
    let backup = directory.join(BACKUP);
    if !backup.exists() {
        return Ok(());
    }
    if installed.exists() {
        let _ = std::fs::remove_file(&backup);
        return Ok(());
    }
    std::fs::rename(&backup, installed)
        .context("restoring the installation from its pre-update backup")
}

/// Move `staged` onto `installed` through a verified copy, keeping the old
/// image as a recoverable backup until the new one is in place.
fn swap_into_place(staged: &Path, installed: &Path) -> anyhow::Result<()> {
    let directory = installed
        .parent()
        .context("installation has no parent directory")?;
    let backup = directory.join(BACKUP);
    let incoming = directory.join(INCOMING);
    let expected = std::fs::read_to_string(staged.with_file_name("sha256"))
        .context("reading the staged checksum")?;
    let expected = expected.trim().to_owned();

    // Copy and re-verify before touching the installation: an error here, or
    // a corrupt copy, leaves the launch path alone.
    if let Err(err) = std::fs::copy(staged, &incoming)
        .and_then(|_| verify_digest(&incoming, &expected).map_err(std::io::Error::other))
    {
        let _ = std::fs::remove_file(&incoming);
        return Err(err).context("copying the staged update into the installation directory");
    }

    // The running image can be renamed but not deleted; move it aside only
    // now that the replacement is verified next to it.
    if let Err(err) = std::fs::rename(installed, &backup) {
        let _ = std::fs::remove_file(&incoming);
        return Err(err).context("moving the running executable aside for replacement");
    }
    if let Err(err) = std::fs::rename(&incoming, installed) {
        // The installation must not be left missing: restore the backup or
        // fail loudly about both errors.
        std::fs::rename(&backup, installed)
            .context("restoring the previous executable after a failed update")?;
        return Err(err).context("installing the updated executable");
    }
    Ok(())
}

/// Called by the newly installed desktop before it opens the engine profile.
/// The old image, renamed aside by the update, can only be deleted after its
/// process exits — this is that moment.
pub fn wait_for_exit(pid: u32) -> anyhow::Result<()> {
    ensure!(pid != std::process::id(), "cannot wait for own process");
    let result = wait_for_exit_impl(pid);
    let _ = remove_own_backup();
    result
}

fn wait_for_exit_impl(pid: u32) -> anyhow::Result<()> {
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(()); // The previous instance already exited.
        }
        return Err(error).context("opening previous instance");
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    if unsafe { WaitForSingleObject(process.as_raw_handle(), 60000) } != WAIT_OBJECT_0 {
        bail!("previous instance did not exit within 60 seconds");
    }
    Ok(())
}

/// Startup cleanup for a normal launch: the image an earlier update renamed
/// aside can be deleted once no process runs it. Best-effort — a previous
/// instance still exiting keeps it until the next launch.
pub fn cleanup_previous_image() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if is_managed(&exe) {
        let _ = remove_own_backup();
    }
}

/// Keep the installer's uninstall entry truthful after an in-app update. A
/// portable install has no entry, and the open simply fails.
fn refresh_installer_version(version: &str) {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegOpenKeyExW, RegSetValueExW,
    };
    if !is_setup_install() {
        return;
    }
    let path = wide(UNINSTALL_KEY);
    let mut key: HKEY = std::ptr::null_mut();
    let opened =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_SET_VALUE, &mut key) };
    if opened != ERROR_SUCCESS {
        return;
    }
    let name = wide("DisplayVersion");
    let data = wide(version);
    let status = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * std::mem::size_of::<u16>()) as u32,
        )
    };
    unsafe { RegCloseKey(key) };
    if status != ERROR_SUCCESS {
        tracing::warn!(status, "could not update the installer's DisplayVersion");
    }
}

fn remove_own_backup() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let Some(directory) = exe.parent() else {
        return Ok(());
    };
    std::fs::remove_file(directory.join(BACKUP))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_requires_its_own_checksum() {
        let mut manifest = super::super::Manifest {
            version: "0.27.19".into(),
            ..Default::default()
        };
        assert!(setup_artifact(&manifest).is_err());
        let file = format!("zuse-0.27.19-windows-{}-setup.exe", std::env::consts::ARCH);
        manifest.files.entry(file.clone()).or_default().sha256 = Some("bad".into());
        assert!(setup_artifact(&manifest).is_err());
        manifest.files.entry(file.clone()).or_default().sha256 = Some("ab".repeat(32));
        assert_eq!(setup_artifact(&manifest).unwrap(), file);
    }

    #[test]
    fn setup_waits_for_the_app_and_reopens_it_only_when_asked() {
        let staged = Path::new(r"C:\Zuse data\updates\1.0.0\setup.exe");
        let quit = setup_arguments(staged, 42, None);
        assert!(quit.contains(&"/WaitFor=42".into()));
        assert!(quit.contains(&r"/LOG=C:\Zuse data\updates\1.0.0\setup.log".into()));
        let restart = setup_arguments(staged, 42, Some(Path::new(r"C:\My apps\zuse.exe")));
        assert_eq!(restart[..quit.len()], quit);
        assert_eq!(restart[quit.len()..], [r"/Relaunch=C:\My apps\zuse.exe"]);
    }

    #[tokio::test]
    async fn a_staged_setup_is_reused_only_for_the_release_that_lists_it() {
        let folder = tempfile::tempdir().unwrap();
        let mut manifest = super::super::Manifest {
            version: "1.0.0".into(),
            ..Default::default()
        };
        let file = format!("zuse-1.0.0-windows-{}-setup.exe", std::env::consts::ARCH);
        let staged = folder.path().join("updates").join("1.0.0").join(&file);
        std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
        std::fs::write(&staged, "setup").unwrap();
        let nowhere = "http://127.0.0.1:1";

        manifest.files.entry(file.clone()).or_default().sha256 =
            Some(format!("{:x}", Sha256::digest("setup")));
        let reused = stage_setup(nowhere, &manifest, folder.path()).await;
        assert_eq!(reused.unwrap(), staged);
        verify(&staged).unwrap();

        manifest.files.entry(file).or_default().sha256 = Some("ab".repeat(32));
        let other = stage_setup(nowhere, &manifest, folder.path()).await;
        assert!(other.is_err());
        assert!(!staged.exists());
    }

    #[test]
    fn only_the_setup_installation_removes_a_finished_setup() {
        let folder = tempfile::tempdir().unwrap();
        let stage = folder.path().join("updates").join("1.0.0");
        std::fs::create_dir_all(&stage).unwrap();
        let directory = folder.path().to_path_buf();
        let portable = super::super::InstallKind::WindowsPortable {
            directory: directory.clone(),
        };
        portable.clean_up_after_update(folder.path());
        assert!(stage.exists());
        super::super::InstallKind::WindowsSetup { directory }.clean_up_after_update(folder.path());
        assert!(!stage.exists());
    }

    #[test]
    fn a_staged_setup_that_changed_does_not_run() {
        let folder = tempfile::tempdir().unwrap();
        let staged = folder.path().join("setup.exe");
        std::fs::write(&staged, "changed").unwrap();
        std::fs::write(folder.path().join("sha256"), "ab".repeat(32)).unwrap();
        let error = apply_setup(&staged, folder.path(), true).unwrap_err();
        assert!(error.to_string().contains("checksum"), "{error:#}");
    }

    /// An open handle sharing read/write but NOT delete: `std::fs::copy` can
    /// still write through it, while the final rename (which needs delete
    /// access) fails with a sharing violation — a deterministic stand-in for
    /// antivirus or file-sharing errors after the old image has moved.
    struct NoDeleteHandle(*mut core::ffi::c_void);
    impl NoDeleteHandle {
        fn open(path: &Path) -> Self {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Foundation::GENERIC_READ;
            use windows_sys::Win32::Storage::FileSystem::{
                CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
            };
            let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
            wide.push(0);
            let raw = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            assert!(
                raw != -1isize as _,
                "CreateFileW failed: {}",
                std::io::Error::last_os_error()
            );
            Self(raw)
        }
    }
    impl Drop for NoDeleteHandle {
        fn drop(&mut self) {
            use windows_sys::Win32::Foundation::CloseHandle;
            unsafe { CloseHandle(self.0) };
        }
    }

    /// A staged update layout: `<dir>/zuse.exe` plus its `sha256` sidecar.
    fn staged_with(dir: &Path, bytes: &[u8]) -> PathBuf {
        let staged = dir.join("zuse.exe");
        std::fs::write(&staged, bytes).unwrap();
        std::fs::write(dir.join("sha256"), format!("{:x}", Sha256::digest(bytes))).unwrap();
        staged
    }

    #[test]
    fn failed_swap_after_old_image_moved_restores_the_installation() {
        let install = tempfile::tempdir().unwrap();
        let installed = install.path().join("zuse.exe");
        std::fs::write(&installed, b"old image").unwrap();
        let stage = tempfile::tempdir().unwrap();
        let staged = staged_with(stage.path(), b"new image");

        // The incoming file exists (so the handle can bind to it) and is held
        // open without delete sharing: the copy succeeds, the swap's final
        // rename fails after the running image has already been moved aside.
        let incoming = install.path().join(INCOMING);
        std::fs::write(&incoming, b"placeholder").unwrap();
        let lock = NoDeleteHandle::open(&incoming);

        let error = swap_into_place(&staged, &installed).unwrap_err();
        drop(lock);
        assert!(
            error
                .to_string()
                .contains("installing the updated executable"),
            "unexpected error: {error:#}"
        );
        // The launchable installation is the old executable again, and no
        // backup is left dangling.
        assert_eq!(std::fs::read(&installed).unwrap(), b"old image");
        assert!(!install.path().join(BACKUP).exists());

        // With the lock released the same swap succeeds end to end.
        swap_into_place(&staged, &installed).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"new image");
        assert!(!incoming.exists());
        assert!(install.path().join(BACKUP).exists());
    }

    #[test]
    fn corrupt_copy_is_rejected_before_the_installation_moves() {
        let install = tempfile::tempdir().unwrap();
        let installed = install.path().join("zuse.exe");
        std::fs::write(&installed, b"old image").unwrap();
        let stage = tempfile::tempdir().unwrap();
        let staged = staged_with(stage.path(), b"new image");
        // Corrupt the staged bytes after the sidecar was written.
        std::fs::write(&staged, b"tampered").unwrap();

        let error = swap_into_place(&staged, &installed).unwrap_err();
        assert!(
            error.to_string().contains("copying the staged update"),
            "unexpected error: {error:#}"
        );
        assert_eq!(std::fs::read(&installed).unwrap(), b"old image");
        assert!(!install.path().join(BACKUP).exists());
    }

    #[test]
    fn backup_recovers_a_missing_installation_and_clears_when_intact() {
        let install = tempfile::tempdir().unwrap();
        let installed = install.path().join("zuse.exe");
        let backup = install.path().join(BACKUP);
        std::fs::write(&backup, b"survivor").unwrap();

        // Installation missing: the backup is promoted back into place.
        recover_from_backup(&installed).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"survivor");
        assert!(!backup.exists());

        // Installation present: a stale backup is dropped, not applied.
        std::fs::write(&backup, b"stale").unwrap();
        recover_from_backup(&installed).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), b"survivor");
        assert!(!backup.exists());
    }
}
