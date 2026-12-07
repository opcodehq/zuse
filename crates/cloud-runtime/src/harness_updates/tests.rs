//! Fake bundles end to end: build, sign, serve, download, verify, install,
//! adopt at a boundary, keep what is in use, roll back, attest.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};

fn signing() -> SigningKey {
    SigningKey::from_bytes(&[9u8; 32])
}
fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

/// A deterministic bundle tar: `bin/<agent>` prints `version`, plus a notice.
fn bundle_tar(agent: &str, version: &str, extra: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut builder = ::tar::Builder::new(Vec::new());
    let script =
        format!("#!/bin/sh\n[ \"$1\" = --version ] || exit 2\necho '{version} (fixture)'\n");
    let mut files: Vec<(String, Vec<u8>, u32)> = vec![
        ("LICENSE".into(), b"fixture".to_vec(), 0o444),
        (format!("bin/{agent}"), script.into_bytes(), 0o555),
    ];
    files.extend(
        extra
            .iter()
            .map(|(p, b, m)| ((*p).to_owned(), b.to_vec(), *m)),
    );
    for (path, bytes, mode) in files {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(bytes.len() as u64);
        header.set_mode(mode);
        header.set_mtime(0);
        header.set_entry_type(::tar::EntryType::Regular);
        builder
            .append_data(&mut header, &path, bytes.as_slice())
            .unwrap();
    }
    builder.into_inner().unwrap()
}

fn signed(agent: &str, version: &str, tar: &[u8], reads: &[&str]) -> (SignedHarnessBundle, String) {
    let bundle = SignedHarnessBundle {
        sha256: sha(tar),
        agent: agent.into(),
        version: version.into(),
        architecture: std::env::consts::ARCH.into(),
        executable: format!("bin/{agent}"),
        adapter: wire::adapter_for(agent).unwrap().into(),
        state_format: format!("{agent}-sessions-v1"),
        reads_state_formats: std::iter::once(format!("{agent}-sessions-v1"))
            .chain(reads.iter().map(|r| (*r).to_owned()))
            .collect(),
        capabilities: vec![],
    };
    let signature = STANDARD.encode(signing().sign(&bundle.signing_bytes()).to_bytes());
    (bundle, signature)
}

struct Fixture {
    dir: tempfile::TempDir,
    config: Config,
}
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let image = |version: &str| {
        Some(HarnessBinding {
            sha256: None,
            version: version.into(),
            state_format: "image-tested-v1".into(),
        })
    };
    let config = Config {
        root: dir.path().join("data/harnesses"),
        verifying_key: signing().verifying_key(),
        architecture: std::env::consts::ARCH.into(),
        agents: vec![
            AgentConfig {
                agent: "claude".into(),
                image: image("2.1.300"),
            },
            AgentConfig {
                agent: "codex".into(),
                image: None,
            },
        ],
    };
    Fixture { dir, config }
}

#[test]
fn artifacts_are_verified_before_anything_is_installed() {
    let f = fixture();
    let dir = f.dir.path().join("work");
    private_directory(&dir).unwrap();
    let tar = bundle_tar("claude", "2.1.312", &[]);
    let (bundle, signature) = signed("claude", "2.1.312", &tar, &[]);
    verify_bundle(
        &bundle,
        &signature,
        &signing().verifying_key(),
        std::env::consts::ARCH,
    )
    .unwrap();
    let mut tampered = bundle.clone();
    tampered.version = "2.1.313".into();
    assert!(
        verify_bundle(
            &tampered,
            &signature,
            &signing().verifying_key(),
            std::env::consts::ARCH
        )
        .is_err()
    );
    assert!(
        verify_bundle(
            &bundle,
            &signature,
            &SigningKey::from_bytes(&[1; 32]).verifying_key(),
            std::env::consts::ARCH
        )
        .is_err()
    );
    assert!(verify_bundle(&bundle, &signature, &signing().verifying_key(), "riscv64").is_err());

    // Digest mismatch.
    let compressed = dir.join("evil.zst");
    std::fs::write(&compressed, zstd::encode_all(&b"evil"[..], 3).unwrap()).unwrap();
    assert_eq!(
        store::decompress(&compressed, &dir.join("evil.tar"), &bundle.sha256)
            .unwrap_err()
            .to_string(),
        ARTIFACT_INVALID
    );
    // Links and traversal are refused.
    for evil in ["link", "traversal"] {
        let mut builder = ::tar::Builder::new(Vec::new());
        let mut header = ::tar::Header::new_gnu();
        header.set_size(0);
        if evil == "link" {
            header.set_entry_type(::tar::EntryType::Symlink);
            builder
                .append_link(&mut header, "bin/claude", "/etc/passwd")
                .unwrap();
        } else {
            header.set_entry_type(::tar::EntryType::Regular);
            header.as_old_mut().name[..9].copy_from_slice(b"../escape");
            header.set_cksum();
            builder.append(&header, &[][..]).unwrap();
        }
        let path = dir.join(format!("{evil}.tar"));
        std::fs::write(&path, builder.into_inner().unwrap()).unwrap();
        let tree = dir.join(format!("{evil}-tree"));
        private_directory(&tree).unwrap();
        assert!(store::extract(&path, &tree, &bundle).is_err(), "{evil}");
    }
    // The probe demands the exact version.
    let tree = dir.join("tree");
    private_directory(&tree).unwrap();
    std::fs::write(dir.join("ok.tar"), &tar).unwrap();
    let executable = store::extract(&dir.join("ok.tar"), &tree, &bundle).unwrap();
    store::probe(&executable, "2.1.312").unwrap();
    assert_eq!(
        store::probe(&executable, "2.1.31").unwrap_err().to_string(),
        PROBE_FAILED
    );
    assert!(store::reports_version("claude 2.1.312 (x)", "2.1.312"));
    assert!(!store::reports_version("2.1.3120", "2.1.312"));
    assert!(!store::reports_version("12.1.312", "2.1.312"));
}
