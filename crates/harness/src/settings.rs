//! Small profile-owned scheduling policy, independent of models and credentials.
use crate::{Error, Options};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Scheduling {
    pub parallel_reads: usize,
    pub children: usize,
}
impl Default for Scheduling {
    fn default() -> Self {
        Self {
            parallel_reads: 4,
            children: 3,
        }
    }
}
impl Scheduling {
    pub fn load(profile: &Path) -> Result<Self, Error> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let settings = match options.open(profile.join("harness/runtime.json")) {
            Ok(file) => {
                if !file.metadata().map_err(|_| Error::Storage)?.is_file() {
                    return Err(Error::Tool(
                        "Runtime settings must be a regular file".into(),
                    ));
                }
                let mut data = vec![];
                file.take(4097)
                    .read_to_end(&mut data)
                    .map_err(|_| Error::Storage)?;
                if data.len() > 4096 {
                    return Err(Error::Tool("Runtime settings exceed 4 KiB".into()));
                }
                serde_json::from_slice(&data)
                    .map_err(|_| Error::Tool("Invalid runtime settings".into()))?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(_) => return Err(Error::Storage),
        };
        let mut options = Options::new("validation");
        settings.apply(&mut options)?;
        Ok(settings)
    }
    pub fn apply(&self, options: &mut Options) -> Result<(), Error> {
        if !(1..=16).contains(&self.parallel_reads)
            || !(1..=crate::state::MAX_RUNNING_CHILDREN).contains(&self.children)
        {
            return Err(Error::Tool(
                "parallelReads must be 1..16 and children 1..32".into(),
            ));
        }
        options.max_parallel_reads = self.parallel_reads;
        options.max_children = self.children;
        Ok(())
    }
}
