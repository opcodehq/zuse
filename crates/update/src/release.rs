//! Release track policy and local package identity.
use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::{Manifest, current_version, fetch_release_metadata, parse_version};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    Stable,
    Preview,
}

impl ReleaseChannel {
    pub const ALL: [Self; 2] = [Self::Stable, Self::Preview];

    pub fn for_version(version: &str) -> Self {
        if parse_version(version).is_some_and(|version| !version.pre.is_empty()) {
            Self::Preview
        } else {
            Self::Stable
        }
    }

    pub fn accepts(self, version: &str) -> bool {
        parse_version(version)
            .is_some_and(|version| self == Self::Preview || version.pre.is_empty())
    }
}

/// Absent preferences follow the installed build; invalid preferences fail closed.
pub fn load_channel(data_dir: &Path) -> anyhow::Result<ReleaseChannel> {
    match std::fs::read(data_dir.join("release-channel.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("reading the release channel"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(ReleaseChannel::for_version(current_version()))
        }
        Err(error) => Err(error).context("reading the release channel"),
    }
}

/// Remember the installed track on first launch, so a preview installation
/// stays opted into previews even after it installs a stable promotion.
pub fn initialize_channel(data_dir: &Path) -> anyhow::Result<ReleaseChannel> {
    use std::io::Write as _;
    let channel = load_channel(data_dir)?;
    if data_dir.join("release-channel.json").exists() {
        return Ok(channel);
    }
    std::fs::create_dir_all(data_dir)?;
    let mut file = tempfile::NamedTempFile::new_in(data_dir)?;
    file.write_all(&serde_json::to_vec(&channel)?)?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(data_dir.join("release-channel.json")) {
        Ok(_) => Ok(channel),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            load_channel(data_dir)
        }
        Err(error) => Err(error).context("saving the initial release channel"),
    }
}

/// Persist before changing the running updater. An unsuccessful save keeps the old track.
pub fn save_channel(data_dir: &Path, channel: ReleaseChannel) -> anyhow::Result<()> {
    use std::io::Write as _;
    std::fs::create_dir_all(data_dir)?;
    let mut file = tempfile::NamedTempFile::new_in(data_dir)?;
    file.write_all(&serde_json::to_vec(&channel)?)?;
    file.as_file().sync_all()?;
    file.persist(data_dir.join("release-channel.json"))?;
    Ok(())
}

/// Packagers can reuse compiled binaries across preview tags. This small file
/// travels beside executables, or in Resources inside a signed macOS app bundle.
pub(super) fn release_identity(exe: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Identity {
        version: String,
    }
    let directory = exe.parent()?;
    let identity = if directory.ends_with("Contents/MacOS") {
        directory.parent()?.join("Resources/release.json")
    } else {
        directory.join("release.json")
    };
    let bytes = std::fs::read(identity).ok()?;
    if bytes.len() > 1024 {
        return None;
    }
    let identity: Identity = serde_json::from_slice(&bytes).ok()?;
    let version = parse_version(&identity.version)?;
    (identity.version == version.to_string()).then_some(identity.version)
}

/// The packaged identity, unless it belongs to another build.
pub(super) fn packaged_version(exe: &Path, compiled: &str) -> Option<String> {
    let identity = release_identity(exe)?;
    let (version, compiled) = (parse_version(&identity)?, parse_version(compiled)?);
    ((version.major, version.minor, version.patch)
        == (compiled.major, compiled.minor, compiled.patch))
        .then_some(identity)
}

#[derive(Debug, Deserialize)]
pub(super) struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
}

/// Each platform joins a release as soon as its own build is ready, so a
/// published release can still lack this computer's downloads. Artifact names
/// start `zuse-<version>-<os>-<arch>`, followed by `.` or `-`.
pub(super) fn lists_platform<'a>(
    names: impl IntoIterator<Item = &'a str>,
    version: &str,
    (os, arch): (&str, &str),
) -> bool {
    let prefix = format!("zuse-{version}-{os}-{arch}");
    names.into_iter().any(|name| {
        name.strip_prefix(&prefix)
            .is_some_and(|rest| rest.starts_with(['.', '-']))
    })
}

/// A release whose checksums don't list this platform yet is not an update
/// here: keep the running version until this platform's files are published.
pub(super) fn for_this_platform(manifest: Manifest) -> Manifest {
    if manifest.version == current_version()
        || lists_platform(
            manifest.files.keys().map(String::as_str),
            &manifest.version,
            super::platform_key(),
        )
    {
        return manifest;
    }
    tracing::info!(
        version = %manifest.version,
        "the newest release has no download for this platform yet"
    );
    Manifest {
        version: current_version().to_owned(),
        ..Default::default()
    }
}

/// Preview includes stable promotions as well as prereleases, ordered by
/// version rather than publish time. Ignore drafts, unrelated tags and releases
/// whose checksummed artifacts for this platform have not been published yet.
fn newest_release<'a>(releases: &'a [GitHubRelease], platform: (&str, &str)) -> Option<&'a str> {
    releases
        .iter()
        .filter_map(|release| {
            let version = release.tag_name.strip_prefix('v')?;
            let parsed = parse_version(version)?;
            let is_preview = !parsed.pre.is_empty();
            if release.draft
                || release.prerelease != is_preview
                || !release
                    .assets
                    .iter()
                    .any(|asset| asset.name == "SHA256SUMS")
                || !lists_platform(
                    release.assets.iter().map(|asset| asset.name.as_str()),
                    version,
                    platform,
                )
            {
                return None;
            }
            Some(version)
        })
        .max_by(|left, right| {
            parse_version(left)
                .unwrap()
                .cmp_precedence(&parse_version(right).unwrap())
        })
}

pub(super) async fn fetch_github_preview(client: &reqwest::Client) -> anyhow::Result<Manifest> {
    let mut releases = Vec::new();
    // Bound the work and response size. Twenty release bodies fit within the
    // metadata limit; five pages cover a hundred recent published builds.
    for page in 1..=5 {
        let url =
            format!("https://api.github.com/repos/opcodehq/zuse/releases?per_page=20&page={page}");
        let response = fetch_release_metadata(client, &url).await?;
        anyhow::ensure!(
            response.status.is_success(),
            "checking preview releases: HTTP {}",
            response.status
        );
        let batch: Vec<GitHubRelease> =
            serde_json::from_slice(&response.body).context("parsing preview releases")?;
        let last = batch.len() < 20;
        releases.extend(batch);
        if last {
            break;
        }
    }
    let Some(version) = newest_release(&releases, super::platform_key()) else {
        return Ok(Manifest {
            version: current_version().to_owned(),
            ..Default::default()
        });
    };
    let url = format!("{}/download/v{version}/SHA256SUMS", super::RELEASES_PAGE);
    let manifest = super::fetch_github_latest(client, &url).await?;
    anyhow::ensure!(
        manifest.version == version,
        "release tag and checksums disagree"
    );
    Ok(for_this_platform(manifest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::version_newer;

    #[test]
    fn previews_order_numerically_and_promote_to_stable() {
        assert!(version_newer("0.26.0-preview.10", "0.26.0-preview.9"));
        assert!(version_newer("0.26.0", "0.26.0-preview.10"));
        assert!(version_newer("0.27.0-preview.1", "0.26.0"));
        assert!(!version_newer("0.26.0-preview.1", "0.26.0"));
        assert!(!version_newer("0.26.0+build.2", "0.26.0+build.1"));
        assert!(!ReleaseChannel::Stable.accepts("0.27.0-preview.1"));
        assert!(ReleaseChannel::Preview.accepts("0.26.0"));
        assert!(!ReleaseChannel::Preview.accepts("../../release"));
    }

    const LINUX: (&str, &str) = ("linux", "x86_64");

    fn release(tag: &str, prerelease: bool, draft: bool, assets: &[&str]) -> serde_json::Value {
        let assets: Vec<_> = assets
            .iter()
            .map(|name| serde_json::json!({ "name": name.replace("{v}", &tag[1..]) }))
            .collect();
        serde_json::json!({"tag_name": tag, "prerelease": prerelease, "draft": draft, "assets": assets})
    }

    #[test]
    fn preview_selection_ignores_drafts_unrelated_and_incomplete_releases() {
        let linux = &["SHA256SUMS", "zuse-{v}-linux-x86_64.tar.gz"];
        let releases: Vec<GitHubRelease> = serde_json::from_value(serde_json::json!([
            release("v0.26.0-preview.9", true, false, linux),
            release("v0.26.0-preview.10", true, false, linux),
            release("v99.0.0", false, true, linux),
            release("v98.0.0", false, false, &[]),
            release("control-v99.0.0", false, false, linux),
            release("v0.27.0-preview.1", false, false, linux),
        ]))
        .unwrap();
        assert_eq!(newest_release(&releases, LINUX), Some("0.26.0-preview.10"));
        let mut releases = releases;
        releases.push(serde_json::from_value(release("v0.26.0", false, false, linux)).unwrap());
        assert_eq!(newest_release(&releases, LINUX), Some("0.26.0"));
    }

    #[test]
    fn a_release_without_this_platforms_downloads_is_not_offered_yet() {
        let releases: Vec<GitHubRelease> = serde_json::from_value(serde_json::json!([
            release(
                "v0.26.0-preview.9",
                true,
                false,
                &["SHA256SUMS", "zuse-{v}-linux-x86_64.deb"]
            ),
            release(
                "v0.26.0-preview.10",
                true,
                false,
                &["SHA256SUMS", "zuse-{v}-macos-aarch64.tar.gz"]
            ),
            // Uploaded, but the checksum list has not been rewritten yet.
            release(
                "v0.26.0-preview.11",
                true,
                false,
                &["zuse-{v}-linux-x86_64.tar.gz"]
            ),
            // A different architecture whose name shares this one's prefix.
            release(
                "v0.26.0-preview.12",
                true,
                false,
                &["SHA256SUMS", "zuse-{v}-linux-x86_64x.tar.gz"]
            ),
        ]))
        .unwrap();
        assert_eq!(newest_release(&releases, LINUX), Some("0.26.0-preview.9"));
        assert_eq!(
            newest_release(&releases, ("macos", "aarch64")),
            Some("0.26.0-preview.10")
        );
        assert_eq!(newest_release(&releases, ("windows", "x86_64")), None);
    }

    #[test]
    fn checksums_without_this_platform_keep_the_running_version() {
        let (os, arch) = crate::platform_key();
        let other = if os == "linux" { "windows" } else { "linux" };
        let partial = crate::manifest_from_checksums(&format!(
            "{}  zuse-999.0.0-{other}-{arch}.tar.gz\n",
            "a".repeat(64)
        ))
        .unwrap();
        assert_eq!(for_this_platform(partial).version, current_version());
        let complete = crate::manifest_from_checksums(&format!(
            "{}  zuse-999.0.0-{other}-{arch}.tar.gz\n{}  zuse-999.0.0-{os}-{arch}.tar.gz\n",
            "a".repeat(64),
            "b".repeat(64)
        ))
        .unwrap();
        assert_eq!(for_this_platform(complete).version, "999.0.0");
    }
}
