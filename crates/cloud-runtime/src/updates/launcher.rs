//! Cheap proof check on the current root disk. A cold restore may reset it.
use sha2::{Digest, Sha256};
use std::{os::unix::fs::MetadataExt, path::Path};
pub fn verified_at_boot() -> bool {
    verified(
        Path::new("/usr/local/lib/zuse/harness-release.py"),
        Path::new("/usr/local/share/zuse/runtime-launch-verified.json"),
        0,
    )
}
fn verified(gate: &Path, receipt: &Path, owner: u32) -> bool {
    let check = || -> Option<bool> {
        for path in [gate, receipt] {
            let meta = path.symlink_metadata().ok()?;
            if !meta.is_file()
                || meta.uid() != owner
                || meta.nlink() != 1
                || meta.mode() & 0o022 != 0
                || meta.len() > 1_048_576
            {
                return Some(false);
            }
        }
        let proof: serde_json::Value =
            serde_json::from_slice(&std::fs::read(receipt).ok()?).ok()?;
        let digest = format!("{:x}", Sha256::digest(std::fs::read(gate).ok()?));
        Some(proof["version"] == 2 && proof["gateSha256"] == digest)
    };
    check().unwrap_or(false)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_cold_boot_rechecks_gate_after_root_disk_reset() {
        let dir = tempfile::tempdir().unwrap();
        let gate = dir.path().join("gate");
        let receipt = dir.path().join("receipt");
        std::fs::write(&gate, b"patched gate").unwrap();
        std::fs::write(&receipt,serde_json::to_vec(&serde_json::json!({"version":2,"gateSha256":format!("{:x}",Sha256::digest(b"patched gate"))})).unwrap()).unwrap();
        // The check refuses files others can write. Under a umask that lets
        // the group write, new files are such files: set what the installer sets.
        for path in [&gate, &receipt] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let owner = unsafe { libc::getuid() };
        assert!(verified(&gate, &receipt, owner));
        std::fs::write(&gate, b"base gate after reset").unwrap();
        assert!(!verified(&gate, &receipt, owner));
        std::fs::remove_file(&receipt).unwrap();
        assert!(!verified(&gate, &receipt, owner));
    }
}
