//! Application storage paths. Provider credentials keep their own locations.

use std::ffi::OsString;
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    resolve_data_dir(|name| std::env::var_os(name)).expect(MISSING)
}

/// The default profile, or None when the environment names no home.
pub fn default_data_dir() -> Option<PathBuf> {
    resolve_data_dir(|name| std::env::var_os(name))
}

#[cfg(windows)]
const MISSING: &str = "LOCALAPPDATA and USERPROFILE not set; set ZUSE_DATA_DIR";
#[cfg(not(windows))]
const MISSING: &str = "HOME not set";

fn resolve_data_dir(mut env: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(dir) = env("ZUSE_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    #[cfg(windows)]
    {
        // Explorer does not set HOME. Do not let a shell-specific HOME select
        // a different workspace from a desktop launch, or migrate credentials
        // between Unix-style and native Windows directories implicitly.
        let local = env("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env("USERPROFILE")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join("AppData").join("Local"))
            })?;
        Some(local.join("Zuse"))
    }
    #[cfg(not(windows))]
    {
        Some(PathBuf::from(env("HOME")?).join(".zuse-native"))
    }
}
