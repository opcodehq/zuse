//! The destination side of moving a cloud chat to this computer: the
//! handoff record on the API, the checkpoint download straight from object
//! storage, and the folder the code lands in
//! (`~/zuse/cloud/handoff/<owner>-<repo>/<chat>`, next to synced folders).
//! The move itself (restore and adopt) is `rpc::cloud_move`.
use super::checkout_sync::repo;
use super::*;
use anyhow::Context;
use futures::{StreamExt as _, TryStreamExt as _};
use sha2::{Digest, Sha256};
use std::{
    io::{Read as _, Seek as _, SeekFrom, Write as _},
    path::{Path, PathBuf},
};
use zuse_protocol::cloud_handoff::{self as wire, cipher};

/// Parts in flight at once.
const PARALLEL: usize = 6;
/// How long a sleeping computer may take to wake for the export.
const WAKE: Duration = Duration::from_secs(5 * 60);

/// What the move needs from the API. A trait so tests can stand in for it.
#[async_trait::async_trait]
pub trait Server: Send + Sync {
    async fn create(&self, request: &wire::Create) -> Result<wire::Handoff>;
    /// Stop the chat's running turn (admitted while the handoff fences it).
    async fn interrupt(&self, session_id: &str) -> Result<()>;
    /// Ask the computer to export and upload; it reports on the record.
    async fn export(&self, handoff: &wire::Handoff) -> Result<()>;
    async fn get(&self, handoff_id: &str) -> Result<wire::Handoff>;
    async fn claim(&self, handoff_id: &str, device_id: &str) -> Result<wire::Claimed>;
    async fn complete(
        &self,
        handoff_id: &str,
        device_id: &str,
        local_chat_id: &str,
    ) -> Result<wire::Handoff>;
    async fn fail(&self, handoff_id: &str, reason: &str) -> Result<()>;
    /// The chat's repository: `host/owner/repo` and its clone URL.
    async fn repository(&self) -> Result<(String, Option<String>)>;
}

/// The API, as the signed-in user on this computer.
pub struct Api {
    api: Arc<CloudApi>,
    auth: Auth,
    account: String,
    organization: Option<String>,
    workspace: String,
}

impl Api {
    /// The latest handoff of cloud chat `session_id`, if any.
    pub async fn latest(&self, session_id: &str) -> Result<Option<wire::Handoff>> {
        self.call(
            &[
                "v1",
                "cloud",
                "workspaces",
                &self.workspace,
                "sessions",
                session_id,
                "handoff",
            ],
            None,
        )
        .await
    }

    pub fn new(
        auth: Auth,
        expected_account: &str,
        expected_organization: Option<&str>,
        workspace: &str,
    ) -> Result<Self> {
        let api = CloudApi::shared()?;
        ensure!(
            auth.workos_enabled() || api.loopback,
            "Sign in to access cloud workspaces."
        );
        let account = auth
            .user_id()
            .ok_or_else(|| anyhow::anyhow!("Sign in to access cloud workspaces."))?;
        let organization = auth.state().org_id().map(str::to_owned);
        ensure!(
            account == expected_account && organization.as_deref() == expected_organization,
            "This computer is signed in to another account. Sign in to the same account to hand off here."
        );
        ensure!(
            !workspace.is_empty() && workspace.len() <= 512,
            "Select a cloud computer."
        );
        Ok(Self {
            api,
            auth,
            account,
            organization,
            workspace: workspace.into(),
        })
    }

    async fn token(&self) -> Result<String> {
        let token = self
            .auth
            .access_token()
            .await
            .map_err(|_| anyhow::anyhow!("Sign in to access cloud workspaces."))?;
        ensure!(
            self.auth.user_id().as_deref() == Some(self.account.as_str())
                && self.auth.state().org_id() == self.organization.as_deref(),
            "The account changed. Start the handoff again."
        );
        Ok(token)
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        path: &[&str],
        body: Option<Value>,
    ) -> Result<T> {
        let token = self.token().await?;
        let value = self
            .api
            .request_scoped(&token, path, body, self.organization.as_deref(), &[])
            .await?;
        serde_json::from_value(value).context("The cloud service sent an unexpected handoff.")
    }
}

#[async_trait::async_trait]
impl Server for Api {
    async fn create(&self, request: &wire::Create) -> Result<wire::Handoff> {
        self.call(
            &["v1", "cloud", "workspaces", &self.workspace, "handoffs"],
            Some(serde_json::to_value(request)?),
        )
        .await
    }

    async fn interrupt(&self, session_id: &str) -> Result<()> {
        let params = json!({
            "chatId": session_id,
            "cloudCommandId": format!("handoff-interrupt-{}", uuid::Uuid::new_v4()),
            "command": {"kind": "interrupt"},
        });
        let reply = task_commands::maybe_forward(
            self.api.clone(),
            self.auth.clone(),
            self.account.clone(),
            self.organization.clone(),
            self.workspace.clone(),
            zuse_protocol::methods::QUEUE_COMMAND,
            params,
            0,
        )
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        if let Some(zuse_rpc::RpcReply::Stream(mut stream)) = reply
            && let Some(frame) = stream.next().await
            && let Some(error) = frame["err"].as_str()
        {
            anyhow::bail!("{error}");
        }
        Ok(())
    }

    async fn export(&self, handoff: &wire::Handoff) -> Result<()> {
        let request = zuse_protocol::handoff::CloudExportRequest {
            handoff_id: handoff.handoff_id.clone(),
            chat_id: handoff.session_id.clone(),
        };
        environment::call_when_ready(
            self.api.clone(),
            &self.auth,
            &self.workspace,
            zuse_protocol::handoff::EXPORT_CLOUD,
            serde_json::to_value(request)?,
            WAKE,
        )
        .await?;
        Ok(())
    }

    async fn get(&self, handoff_id: &str) -> Result<wire::Handoff> {
        self.call(&["v1", "cloud", "handoffs", handoff_id], None)
            .await
    }

    async fn claim(&self, handoff_id: &str, device_id: &str) -> Result<wire::Claimed> {
        self.call(
            &["v1", "cloud", "handoffs", handoff_id, "claim"],
            Some(serde_json::to_value(wire::Claim {
                destination_device_id: device_id.into(),
            })?),
        )
        .await
    }

    async fn complete(
        &self,
        handoff_id: &str,
        device_id: &str,
        local_chat_id: &str,
    ) -> Result<wire::Handoff> {
        self.call(
            &["v1", "cloud", "handoffs", handoff_id, "complete"],
            Some(serde_json::to_value(wire::Complete {
                destination_device_id: device_id.into(),
                local_chat_id: local_chat_id.into(),
            })?),
        )
        .await
    }

    async fn fail(&self, handoff_id: &str, reason: &str) -> Result<()> {
        let reason: String = reason.chars().take(300).collect();
        let _: Value = self
            .call(
                &["v1", "cloud", "handoffs", handoff_id, "fail"],
                Some(serde_json::to_value(wire::Fail { reason })?),
            )
            .await?;
        Ok(())
    }

    async fn repository(&self) -> Result<(String, Option<String>)> {
        let token = self.token().await?;
        let metadata = self
            .api
            .request_scoped(
                &token,
                &["v1", "cloud", "workspaces", &self.workspace],
                None,
                self.organization.as_deref(),
                &[],
            )
            .await?;
        let row = metadata.get("workspace").unwrap_or(&metadata);
        checkout_sync::repository(&self.api, &self.auth, &self.account, row).await
    }
}

/// What a handoff error code means for the user, for codes the app knows.
pub fn message(code: &str) -> Option<&'static str> {
    Some(match code {
        wire::RUNTIME_UPDATE_REQUIRED => "Update computer to hand off.",
        wire::OTHER_CHAT_RUNNING => {
            "Another chat on this cloud computer is running. Stop it, then hand off."
        }
        wire::IN_PROGRESS => "This chat is already being handed off.",
        wire::CHAT_MOVED => "This chat has moved to another computer.",
        wire::NOT_FOUND => "This handoff is no longer available. Start it again.",
        wire::STATE_CONFLICT => "This handoff changed on another computer. Start it again.",
        wire::INCOMPLETE => "The checkpoint didn't finish uploading. Start the handoff again.",
        wire::TOO_LARGE => "This chat's changes are over the 200 MB handoff limit.",
        _ => return None,
    })
}

fn link_allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        || (url.scheme() == "http"
            && url.host_str().is_some_and(|h| {
                h == "localhost"
                    || h.parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            }))
}

async fn get_part(
    client: reqwest::Client,
    link: wire::PartLink,
    key: [u8; 32],
    handoff: String,
    size: u64,
) -> Result<(u64, Vec<u8>)> {
    let url = reqwest::Url::parse(&link.url)
        .ok()
        .filter(link_allowed)
        .context("The checkpoint link is invalid.")?;
    let mut attempt = 0u64;
    let sealed = loop {
        attempt += 1;
        let failure = match client.get(url.clone()).send().await {
            Ok(response) if response.status().is_success() => match response.bytes().await {
                Ok(bytes) => break bytes,
                Err(error) => error.to_string(),
            },
            Ok(response) if !response.status().is_server_error() => {
                anyhow::bail!("The checkpoint download failed ({}).", response.status())
            }
            Ok(response) => response.status().to_string(),
            Err(error) => error.to_string(),
        };
        if attempt >= 3 {
            anyhow::bail!("The checkpoint download failed: {failure}");
        }
        tokio::time::sleep(Duration::from_millis(500 * attempt)).await;
    };
    let seq = link.seq;
    let plain = tokio::task::spawn_blocking(move || {
        let key = zeroize::Zeroizing::new(key);
        cipher::open(&key, &handoff, seq, size, &sealed)
    })
    .await?
    .context("The checkpoint failed its integrity check.")?;
    ensure!(
        plain.len() as u64 == wire::part_len(size, seq),
        "The checkpoint failed its integrity check."
    );
    Ok((seq, plain))
}

/// Download and open every sealed part into `file`, then check the whole
/// checkpoint's digest. Bytes come straight from object storage.
pub async fn download(links: &wire::Links, file: &Path) -> Result<()> {
    let size = links.size_bytes;
    ensure!(
        size > 0
            && size <= wire::MAX_BYTES
            && links.part_bytes == wire::PART_BYTES
            && links.parts.len() as u64 == wire::part_count(size)
            && links
                .parts
                .iter()
                .enumerate()
                .all(|(index, link)| link.seq == index as u64),
        "The cloud service sent invalid checkpoint links."
    );
    let key = zuse_protocol::cloud_assets::cipher::key(&links.key)
        .context("The cloud service sent invalid checkpoint links.")?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(300))
        .build()?;
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .read(true)
        .open(file)?;
    out.set_len(size)?;
    let mut parts = futures::stream::iter(
        links
            .parts
            .iter()
            .cloned()
            .map(|link| get_part(client.clone(), link, key, links.handoff_id.clone(), size)),
    )
    .buffer_unordered(PARALLEL);
    while let Some((seq, plain)) = parts.try_next().await? {
        out.seek(SeekFrom::Start(seq * wire::PART_BYTES))?;
        out.write_all(&plain)?;
    }
    out.flush()?;
    out.seek(SeekFrom::Start(0))?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = out.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    ensure!(
        format!("{:x}", digest.finalize()) == links.sha256,
        "The checkpoint failed its integrity check."
    );
    Ok(())
}

/// The root handoff folders live under: next to synced chat folders.
pub fn folders_root() -> Result<PathBuf> {
    Ok(checkout_sync::folders_root()?.join("handoff"))
}

/// How the destination folder was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    /// A worktree of the user's clone of the repository.
    Worktree,
    /// A fresh clone.
    Clone,
    /// A new empty repository (no clone was possible and the checkpoint
    /// carries the whole history).
    Empty,
}

/// Make the folder a moved chat's code lands in: a worktree of one of
/// `clones` that is a clone of `repository`, else a fresh clone of `url`,
/// holding `base` (fetched with this computer's own Git credentials).
pub fn prepare_folder(
    root: &Path,
    repository: &str,
    url: Option<&str>,
    chat: &str,
    clones: &[PathBuf],
    base: Option<&str>,
) -> Result<(PathBuf, Made)> {
    let path = checkout_sync::folder_for(root, repository, chat, &|path| path.exists());
    let url = url
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://{repository}.git"));
    let source = clones.iter().find_map(|clone| {
        repo::clone_root(clone).filter(|root| {
            repo::remote(root).map(|remote| checkout_sync::normalize(&remote))
                == Some(repository.to_owned())
        })
    });
    let made = match repo::create_folder(&path, source.as_deref(), &url)? {
        repo::Made::Worktree => Made::Worktree,
        repo::Made::Clone => Made::Clone,
        _ => Made::Empty,
    };
    if let Some(base) = base
        && repo::commit(&path, base)?.is_none()
    {
        let shallow = repo::git_ok(&path, &["rev-parse", "--is-shallow-repository"])
            .is_ok_and(|v| v == "true");
        let mut args = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"];
        if shallow {
            args.push("--depth=1");
        }
        args.extend(["origin", base]);
        repo::git_ok(&path, &args).with_context(|| {
            format!(
                "Couldn't fetch the chat's base commit {} from {repository}. Check this computer can reach the repository.",
                &base[..12.min(base.len())]
            )
        })?;
        ensure!(
            repo::commit(&path, base)?.is_some(),
            "The repository is missing the chat's base commit."
        );
    }
    Ok((path, made))
}

/// The "what moved" note the agent reads ahead of its next prompt.
pub fn what_moved(
    manifest: &zuse_handoff::v2::Manifest,
    folder: &Path,
    restored: &zuse_handoff::v2::Restored,
    device: &str,
) -> String {
    let mut note = format!(
        "<handoff>\nThis chat just moved from a cloud computer to {device}. Your working folder is now {}.",
        restored.cwd.display()
    );
    if manifest.source_root != folder.to_string_lossy() {
        note.push_str(&format!(
            " Paths under {} in the conversation above now live under {}.",
            manifest.source_root,
            folder.display()
        ));
    }
    match (&restored.branch, &manifest.branch) {
        (Some(here), Some(there)) if here != there => note.push_str(&format!(
            "\nBranch: {here} (named {there} on the cloud computer; that name is taken here)."
        )),
        (Some(here), _) => note.push_str(&format!("\nBranch: {here}.")),
        (None, _) => note.push_str("\nHEAD is detached, as it was."),
    }
    if let (Some(base), Some(base_ref)) = (&manifest.base, &manifest.base_ref) {
        note.push_str(&format!(
            "\nBase: {base_ref} at {}.",
            &base[..12.min(base.len())]
        ));
    }
    let moved = &manifest.moved;
    let list = |label: &str, files: &[String]| {
        if files.is_empty() {
            return String::new();
        }
        let shown: Vec<_> = files.iter().take(20).cloned().collect();
        let more = files.len().saturating_sub(shown.len());
        format!(
            "\n{label}: {}{}",
            shown.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        )
    };
    note.push_str(&format!("\nCommits not on the base: {}.", moved.commits));
    note.push_str(&list("Staged, still staged", &moved.staged));
    note.push_str(&list("Unstaged, still unstaged", &moved.unstaged));
    note.push_str(&list("Untracked, still untracked", &moved.untracked));
    let left = zuse_handoff::v2::left_behind_by_reason(manifest);
    if !left.is_empty() || manifest.ignored_more > 0 {
        note.push_str("\nLeft behind on the cloud computer:");
        for (reason, paths) in &left {
            note.push_str(&list(&format!("- {reason}"), paths));
        }
        if manifest.ignored_more > 0 {
            note.push_str(&format!(
                "\n- {} more ignored files (not listed)",
                manifest.ignored_more
            ));
        }
    }
    let conversation = &manifest.conversation;
    if conversation["interrupted"] == true {
        note.push_str(
            "\nThe move stopped your last turn partway through; its partial reply is above.",
        );
    }
    if conversation["approvalCancelled"] == true {
        note.push_str("\nA pending approval or question was cancelled by the move. Ask again if you still need it.");
    }
    note.push_str(
        "\nNothing that was running moved: dev servers, watchers and other processes stopped with the cloud computer. Ignored files such as dependencies and build output were not copied; reinstall or rebuild them here before relying on them.\n</handoff>",
    );
    note
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_loopback_links_are_followed() {
        let ok = |u: &str| link_allowed(&reqwest::Url::parse(u).unwrap());
        assert!(ok("https://bucket.example/x"));
        assert!(ok("http://localhost:9/x"));
        assert!(!ok("http://bucket.example/x"));
        assert!(!ok("file:///etc/passwd"));
    }
}
