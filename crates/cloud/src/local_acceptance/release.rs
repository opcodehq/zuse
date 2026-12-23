//! Detached signatures for the loopback base and its exact guest artifacts.
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{env, fs, path::Path};
use zuse_cloud_runtime::capabilities::CommandAdmissionReceipt;

fn certified_report() -> Result<(Vec<u8>, Value)> {
    let public =
        fs::read(env::var_os("ZUSE_LOCAL_BASE_PUBLIC_KEY").context("Missing fixture base key")?)?;
    let key = VerifyingKey::from_bytes(public.as_slice().try_into()?)?;
    let signature = fs::read(
        env::var_os("ZUSE_LOCAL_BASE_SIGNATURE").context("Missing fixture base signature")?,
    )?;
    let signature = Signature::from_slice(&signature)?;
    let bytes =
        fs::read(env::var_os("ZUSE_LOCAL_BASE_REPORT").context("Missing fixture base report")?)?;
    ensure!(
        bytes.len() <= 256 * 1024,
        "Fixture base report is too large"
    );
    key.verify_strict(&bytes, &signature)
        .context("Fixture base report signature is invalid")?;
    let value: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        value["schema"] == 1 && value["release"]["artifactId"] == "team-live",
        "Invalid fixture base report"
    );
    Ok((bytes, value))
}

/// The key the loopback stack signs its own runtime release with: the
/// fixture base's. The contract key signs only what the release pipeline built.
pub fn release_key() -> Result<VerifyingKey> {
    let public =
        fs::read(env::var_os("ZUSE_LOCAL_BASE_PUBLIC_KEY").context("Missing fixture base key")?)?;
    Ok(VerifyingKey::from_bytes(public.as_slice().try_into()?)?)
}

pub fn verify_registration(bytes: &[u8]) -> Result<()> {
    let (report, value) = certified_report()?;
    let mut release: Value = serde_json::from_slice(bytes)?;
    let digest = release
        .as_object_mut()
        .and_then(|release| release.remove("certificationReportSha256"));
    ensure!(
        digest == Some(Value::String(format!("{:x}", Sha256::digest(report))))
            && release == value["release"],
        "Fixture base release does not match its signed report"
    );
    check_artifacts(&value["release"])
}

pub(super) fn verify_artifacts() -> Result<()> {
    let (_, report) = certified_report()?;
    check_artifacts(&report["release"])
}

fn check_artifacts(release: &Value) -> Result<()> {
    let manifest = &release["manifest"];
    let receipt: CommandAdmissionReceipt =
        serde_json::from_value(manifest["commandAdmission"].clone())?;
    let guest = env::var_os("ZUSE_LOCAL_GUEST_BINARY").context("Missing fixture runtime binary")?;
    ensure!(
        receipt.matches_binary(Path::new(&guest)),
        "Fixture binary does not match its command-admission receipt"
    );
    let cli = env::var_os("ZUSE_LOCAL_GH_ROOT").context("Missing fixture managed CLI directory")?;
    for (relative, field) in [("libexec/gh", "sha256"), ("bin/gh", "wrapperSha256")] {
        let artifact = fs::read(Path::new(&cli).join(relative))?;
        ensure!(
            manifest["githubCli"][field] == format!("{:x}", Sha256::digest(artifact)),
            "Fixture managed CLI does not match its receipt"
        );
    }
    Ok(())
}
