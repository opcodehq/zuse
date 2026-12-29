//! The list of drivers, and what plain sandbox drivers share: input checks,
//! machine sizes, receipts and file upload through a shell.
use super::{ExecResult, ProviderError, contract::*};
use base64::{Engine as _, engine::general_purpose::STANDARD};

macro_rules! drivers {
    ($($driver:ident),+ $(,)?) => {
        /// Every plugin. The order is the order of provider lists derived
        /// from it.
        pub static PLUGINS: &[&dyn super::plugin::ProviderPlugin] =
            &[$(&super::$driver::PLUGIN),+];
        /// Every manifest, in [`PLUGINS`] order.
        pub const MANIFESTS: [&super::manifest::ProviderManifest;
            [$(stringify!($driver)),+].len()] = [$(&super::$driver::MANIFEST),+];
    };
}
drivers![
    boxd, boat, e2b, daytona, prized, instabox, blaxel, morph, sprites, vercel,
];

/// The plugin of a driver that is only an adapter: `MANIFEST` in scope, and
/// a type with `from_config`.
macro_rules! plugin {
    ($driver:ident) => {
        pub struct Plugin;
        pub static PLUGIN: Plugin = Plugin;
        impl super::plugin::ProviderPlugin for Plugin {
            fn manifest(&self) -> &'static super::manifest::ProviderManifest {
                &MANIFEST
            }
            fn connect(
                &self,
                config: &super::plugin::ProviderConfig,
            ) -> Result<std::sync::Arc<dyn super::contract::Provider>, ProviderError> {
                Ok(std::sync::Arc::new($driver::from_config(config)?))
            }
        }
    };
}
pub(super) use plugin;

/// Labels a driver puts on the machines it creates.
pub(super) const NAME_LABEL: &str = "zuse-allocation-name";
pub(super) const OPERATION_LABEL: &str = "zuse-allocation-operation";

/// How long one command may run in a machine.
pub(super) const COMMAND_SECONDS: u64 = 60;
/// How long to wait for the answer to one, transport included.
pub(super) const COMMAND_WAIT: std::time::Duration =
    std::time::Duration::from_secs(COMMAND_SECONDS + 10);

/// vCPUs and memory (MiB) of a plan size.
pub(super) fn size(id: &str) -> Result<(u32, u32), ProviderError> {
    zuse_protocol::cloud_billing::plans::size_resources(id).ok_or(ProviderError::Rejected)
}

/// A receipt whose completion is judged by inspecting the machine.
pub(super) fn receipt(id: &str, desired: DesiredState) -> ProviderOperation {
    ProviderOperation {
        resource_id: id.into(),
        operation_id: None,
        desired,
    }
}

/// A delete that found nothing has done its work.
pub(super) fn deleted<T>(
    id: &str,
    answer: Result<T, ProviderError>,
) -> Result<ProviderOperation, ProviderError> {
    match answer {
        Ok(_) | Err(ProviderError::NotFound) => Ok(receipt(id, DesiredState::Deleted)),
        Err(error) => Err(error),
    }
}

/// The one machine an allocation name may have.
pub(super) fn only<T>(mut found: Vec<T>) -> Result<Option<T>, ProviderError> {
    match found.len() {
        0 | 1 => Ok(found.pop()),
        _ => Err(ProviderError::Conflict),
    }
}

pub(super) fn check_artifact(
    artifact: &str,
    binding: Option<&super::artifact::ArtifactBinding>,
) -> Result<(), ProviderError> {
    if binding.is_some()
        || artifact.is_empty()
        || artifact.len() > 256
        || artifact.chars().any(char::is_control)
    {
        return Err(ProviderError::Rejected);
    }
    Ok(())
}

pub(super) fn check_lifetime(seconds: u32) -> Result<(), ProviderError> {
    if (60..=86400).contains(&seconds) {
        Ok(())
    } else {
        Err(ProviderError::Rejected)
    }
}

pub(super) fn check_command(command: &str) -> Result<(), ProviderError> {
    if command.len() > 131072 || command.contains('\0') {
        return Err(ProviderError::Rejected);
    }
    Ok(())
}

pub(super) fn exec_result(
    exit_code: Option<i64>,
    stdout: impl Into<Vec<u8>>,
    stderr: impl Into<Vec<u8>>,
) -> Result<ExecResult, ProviderError> {
    Ok(ExecResult {
        exit_code: exit_code
            .and_then(|code| i32::try_from(code).ok())
            .ok_or(ProviderError::OutcomeUnknown)?,
        stdout: stdout.into(),
        stderr: stderr.into(),
    })
}

pub(super) fn check_upload(path: &str, contents: &[u8]) -> Result<(), ProviderError> {
    if contents.len() > 1024 * 1024
        || !path.starts_with('/')
        || path.contains("/../")
        || path.chars().any(char::is_control)
    {
        return Err(ProviderError::Rejected);
    }
    Ok(())
}

/// Linux refuses a single argument over 128 KiB, so a file travels in parts
/// whose base64 stays well below that.
const PART: usize = 72 * 1024;

/// Write a file with commands alone, for providers without a file API that
/// reaches every path. It appears under `path` only once it is complete.
pub(super) async fn upload_by_shell(
    provider: &dyn Provider,
    id: &str,
    path: &str,
    contents: &[u8],
) -> Result<(), ProviderError> {
    check_upload(path, contents)?;
    for command in upload_commands(path, contents, &uuid::Uuid::new_v4().simple().to_string()) {
        if provider.execute(id, &command).await?.exit_code != 0 {
            return Err(ProviderError::OutcomeUnknown);
        }
    }
    Ok(())
}

pub(super) fn upload_commands(path: &str, contents: &[u8], unique: &str) -> Vec<String> {
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let target = quote(path);
    let partial = quote(&format!("{path}.{unique}"));
    let mut commands = vec![format!("mkdir -p \"$(dirname {target})\" && : > {partial}")];
    commands.extend(contents.chunks(PART).map(|part| {
        format!(
            "printf '%s' '{}' | base64 -d >> {partial}",
            STANDARD.encode(part)
        )
    }));
    commands.push(format!("mv -f {partial} {target}"));
    commands
}
