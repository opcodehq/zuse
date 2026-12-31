//! Files people attach to their Slack messages, for a request to Zuse. This
//! server never reads a file: it tells a small Worker of ours
//! (`infra/cloud/attachments`) where the file is and where its parts go, and
//! keeps the names, sizes and digests.
//!
//! ```text
//! message ─▶ Incoming (id, name, size, address)
//! new chat ─▶ digest (Worker) ─▶ declared with the chat ─▶ copied once it exists
//! existing chat or Intern ─▶ copied, then sent with the message
//! ```
//!
//! A file never holds a request back: one that can't come along is named in
//! what the agent reads.
use super::*;
use futures::StreamExt as _;
use zuse_protocol::cloud_assets as wire;

/// Files copied at once for one request, and in one step: Slack requests of
/// other teams get their turn between a request's steps.
const PARALLEL: usize = 4;
/// How often a file is tried before the request goes on without it.
const TRIES: u32 = 4;
/// One file's read and storage, so also the longest a step here takes.
const TIMEOUT: Duration = Duration::from_secs(40);

/// Where our Worker is and what proves this server to it.
pub(super) struct Copier {
    url: String,
    token: zeroize::Zeroizing<String>,
}
impl Copier {
    /// `None` when this server has no Worker: requests then go on without
    /// their files.
    pub(super) fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(url) = std::env::var("ZUSE_ATTACHMENTS_URL")
            .ok()
            .filter(|url| !url.trim().is_empty())
        else {
            return Ok(None);
        };
        let parsed = reqwest::Url::parse(url.trim())?;
        anyhow::ensure!(
            parsed.scheme() == "https"
                && parsed.path() == "/"
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.query().is_none()
                && parsed.fragment().is_none(),
            "ZUSE_ATTACHMENTS_URL must be the Worker's HTTPS origin"
        );
        let token = std::env::var("CLOUD_PUBLICATION_EDGE_TOKEN").unwrap_or_default();
        anyhow::ensure!(
            token.len() >= 32,
            "ZUSE_ATTACHMENTS_URL requires CLOUD_PUBLICATION_EDGE_TOKEN"
        );
        Ok(Some(Self::new(parsed.as_str(), token)))
    }
    pub(super) fn new(url: &str, token: String) -> Self {
        Self {
            url: format!("{}/copy", url.trim_end_matches('/')),
            token: token.into(),
        }
    }
}

/// Why a file doesn't come along.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Missing {
    TooLarge,
    TooMany,
    Unreadable,
}
/// One file attached in Slack, as far as it has come.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Incoming {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) size: usize,
    url: String,
    /// Known once the Worker read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sha256: Option<String>,
    /// In the chat's storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) asset: Option<wire::Asset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) missing: Option<Missing>,
    #[serde(default)]
    tries: u32,
}

/// The files of one Slack message.
pub(super) fn attached(message: &Value) -> Vec<Incoming> {
    let files = message["files"].as_array().into_iter().flatten();
    // A deleted file leaves an empty entry behind.
    files
        .filter(|file| file["mode"] != "tombstone")
        .filter_map(|file| {
            let id = file["id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 64)?;
            let size = file["size"].as_u64().unwrap_or(0) as usize;
            let url = ["url_private_download", "url_private"]
                .iter()
                .find_map(|field| file[*field].as_str())
                .filter(|url| url.len() <= 2048 && url.starts_with("https://files.slack.com/"))
                .unwrap_or("");
            Some(Incoming {
                id: id.to_owned(),
                name: file_name(file["name"].as_str().or(file["title"].as_str()), id),
                size,
                url: url.to_owned(),
                sha256: None,
                asset: None,
                missing: if url.is_empty() || size == 0 {
                    // Kept somewhere else, or hidden from the app.
                    Some(Missing::Unreadable)
                } else {
                    (size > wire::MAX_BYTES).then_some(Missing::TooLarge)
                },
                tries: 0,
            })
        })
        .collect()
}
/// A name storage accepts, the way a commit records it.
fn file_name(name: Option<&str>, id: &str) -> String {
    let clean: String = name
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let clean = wire::committed_name(&clean);
    // The end keeps the extension.
    let mut start = clean.len().saturating_sub(200);
    while !clean.is_char_boundary(start) {
        start += 1;
    }
    match clean[start..].trim() {
        "" => id.to_owned(),
        name => name.to_owned(),
    }
}
/// Add a message's files to a request's, within what one message carries.
pub(super) fn add(files: &mut Vec<Incoming>, more: Vec<Incoming>) {
    for mut file in more {
        if files.iter().any(|known| known.id == file.id) {
            continue;
        }
        let coming = || files.iter().filter(|f| f.missing.is_none());
        if file.missing.is_none()
            && (coming().count() >= wire::MAX_ASSETS
                || coming().map(|f| f.size).sum::<usize>() + file.size > wire::MAX_MESSAGE_BYTES)
        {
            file.missing = Some(Missing::TooMany);
        }
        files.push(file);
    }
}
/// Keep to what the computer a new chat starts on takes: `most` files, and
/// with fewer than today's runtimes take, their smaller total too.
pub(super) fn limit(files: &mut [Incoming], most: usize) {
    if most >= wire::MAX_ASSETS {
        return;
    }
    let (mut count, mut bytes) = (0, 0);
    for file in files.iter_mut().filter(|file| file.missing.is_none()) {
        if count == most || bytes + file.size > wire::LEGACY_MAX_MESSAGE_BYTES {
            file.missing = Some(Missing::TooMany);
        } else {
            count += 1;
            bytes += file.size;
        }
    }
}
/// Names after a quoted message, so the agent knows which file came with it.
pub(super) fn named(files: &[Incoming]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
    format!(" [attached: {}]", names.join(", "))
}
/// What the agent reads about files that could not come along.
pub(super) fn left_behind(files: &[Incoming]) -> String {
    let missing: Vec<String> = files
        .iter()
        .filter_map(|file| {
            let why = match file.missing? {
                Missing::TooLarge => format!(
                    "{} MB, and files from Slack can be up to {} MB",
                    file.size.div_ceil(1024 * 1024),
                    wire::MAX_BYTES / (1024 * 1024)
                ),
                Missing::TooMany => "too many files for one request".to_owned(),
                Missing::Unreadable => "it could not be read from Slack".to_owned(),
            };
            Some(format!("{} ({why})", file.name))
        })
        .collect();
    if missing.is_empty() {
        return String::new();
    }
    format!(
        "\n\n[Zuse could not bring these files along from Slack: {}. If you need one, say so in your answer.]",
        missing.join("; ")
    )
}
/// `text` with [`left_behind`] after it, or alone where a computer would
/// refuse both as too long: a file never refuses its request.
pub(super) fn with_left_behind(text: &str, files: &[Incoming]) -> String {
    let note = left_behind(files);
    if text.len() + note.len() > zuse_protocol::cloud_task_commands::MAX_TEXT_BYTES {
        return text.to_owned();
    }
    text.to_owned() + &note
}
/// Whether the new chat's first message declares a file that then could not
/// be stored: its computer would wait for the file and fail without it.
pub(super) fn declared_and_lost(e: &Event) -> bool {
    e.files
        .iter()
        .any(|file| file.sha256.is_some() && file.asset.is_none() && file.missing.is_some())
}
/// The files a new chat declares with its first message.
pub(super) fn pending(e: &Event) -> Vec<wire::PendingAsset> {
    e.files
        .iter()
        .filter(|file| file.missing.is_none())
        .filter_map(|file| {
            Some(wire::PendingAsset {
                upload_id: upload_id(e, file),
                mime_type: wire::mime_for_name(&file.name).to_owned(),
                original_name: file.name.clone(),
                size_bytes: file.size,
                sha256: file.sha256.clone()?,
            })
        })
        .collect()
}
/// The files a message to an existing chat carries.
pub(super) fn assets(e: &Event) -> Vec<wire::Asset> {
    e.files
        .iter()
        .filter_map(|file| file.asset.clone())
        .collect()
}
/// The same for every try, so a repeat finds what the last one stored.
fn upload_id(e: &Event, file: &Incoming) -> String {
    let digest = hash(&format!("{}:{}:{}", e.team, e.id, file.id));
    format!("slack-{}", &digest[..40])
}

/// What a request's files need next.
#[derive(Clone, Copy)]
pub(super) enum Step<'a> {
    /// Read each once for its digest: their chat doesn't exist yet.
    Read,
    /// Copy each into this chat's storage.
    Store {
        access: &'a Access,
        workspace: &'a str,
    },
}
impl Slack {
    /// Take one pass over the next files `step` still has work on. `Some(delay)`
    /// means the request must be saved in its phase and run again; `None`,
    /// that every file is through or named as missing.
    pub(super) async fn files_step(
        &self,
        e: &mut Event,
        token: &str,
        step: Step<'_>,
    ) -> Option<i64> {
        let mut open: Vec<usize> = e
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| {
                file.missing.is_none()
                    && match step {
                        Step::Read => file.sha256.is_none(),
                        Step::Store { .. } => file.asset.is_none(),
                    }
            })
            .map(|(index, _)| index)
            .collect();
        if open.is_empty() {
            return None;
        }
        let Some(copier) = &self.config.copier else {
            for index in open {
                e.files[index].missing = Some(Missing::Unreadable);
            }
            return None;
        };
        open.truncate(PARALLEL);
        let request: &Event = e;
        let done: Vec<(usize, Result<(String, Option<wire::Asset>), ApiError>)> =
            futures::stream::iter(open)
                .map(|index| async move {
                    let file = &request.files[index];
                    let result = match step {
                        Step::Read => self
                            .copy(copier, token, file, None)
                            .await
                            .map(|sha256| (sha256, None)),
                        Step::Store { access, workspace } => self
                            .store_file(copier, token, request, file, access, workspace)
                            .await
                            .map(|asset| (asset.sha256.clone(), Some(asset))),
                    };
                    (index, result)
                })
                .buffer_unordered(PARALLEL)
                .collect()
                .await;
        let (mut delay, mut given_up) = (0, vec![]);
        for (index, result) in done {
            let file = &mut e.files[index];
            match result {
                Ok((sha256, asset)) => {
                    file.sha256 = Some(sha256);
                    file.asset = asset;
                    file.tries = 0;
                }
                Err(error) => {
                    file.tries += 1;
                    tracing::warn!(
                        code = error.code,
                        size = file.size,
                        tries = file.tries,
                        "A file attached in Slack was not copied"
                    );
                    if file.tries >= TRIES {
                        file.missing = Some(Missing::Unreadable);
                        given_up.push(index);
                    } else {
                        delay = delay.max(1000 << file.tries);
                    }
                }
            }
        }
        if let Step::Store { access, workspace } = step {
            for index in given_up {
                self.drop_upload(e, &e.files[index], access, workspace)
                    .await;
            }
        }
        Some(delay)
    }
    /// Forget a file's unfinished upload, so it doesn't count toward the
    /// uploads its chat may have open. One a message holds stays. Best effort:
    /// what is left expires.
    async fn drop_upload(&self, e: &Event, file: &Incoming, access: &Access, workspace: &str) {
        let Some(runtime) = &self.app.runtime else {
            return;
        };
        let request = wire::DirectDiscard {
            idempotency_key: format!("workspace:{workspace}"),
            upload_id: upload_id(e, file),
        };
        if let Err(error) = runtime
            .workspace_asset_direct_discard(workspace, access, request, now())
            .await
        {
            tracing::warn!(
                code = error.code,
                "A Slack file's upload was left to expire"
            );
        }
    }
    async fn store_file(
        &self,
        copier: &Copier,
        token: &str,
        e: &Event,
        file: &Incoming,
        access: &Access,
        workspace: &str,
    ) -> Result<wire::Asset, ApiError> {
        let runtime = self.app.runtime.as_ref().ok_or_else(unavailable)?;
        let idempotency_key = format!("workspace:{workspace}");
        let upload_id = upload_id(e, file);
        let upload = runtime
            .workspace_asset_direct_start(
                workspace,
                access,
                wire::DirectStart {
                    idempotency_key: idempotency_key.clone(),
                    upload_id: upload_id.clone(),
                    size_bytes: file.size,
                },
                now(),
            )
            .await?;
        let sha256 = self.copy(copier, token, file, Some(&upload)).await?;
        // A new chat declared this digest with its first message.
        if file.sha256.as_ref().is_some_and(|known| *known != sha256) {
            return Err(ApiError::conflict("slack_file_changed"));
        }
        let committed = runtime
            .workspace_asset_direct_commit(
                workspace,
                access,
                wire::Commit {
                    idempotency_key,
                    upload_id,
                    mime_type: wire::mime_for_name(&file.name).to_owned(),
                    original_name: file.name.clone(),
                    size_bytes: file.size,
                    sha256,
                },
                now(),
            )
            .await?;
        serde_json::from_value(committed["asset"].clone()).map_err(|_| unavailable())
    }
    /// Have the Worker read one file and, with `upload`, store it. Returns
    /// the file's digest.
    async fn copy(
        &self,
        copier: &Copier,
        token: &str,
        file: &Incoming,
        upload: Option<&wire::DirectUpload>,
    ) -> Result<String, ApiError> {
        let failed = || ApiError::unavailable("slack_file_copy_failed");
        let mut body = json!({
            "source": {"url": file.url, "token": token},
            "sizeBytes": file.size,
        });
        if let Some(upload) = upload {
            body["asset"] =
                json!({"id": upload.asset_id, "key": upload.key, "parts": upload.parts});
        }
        let response = self
            .http
            .post(&copier.url)
            .bearer_auth(copier.token.as_str())
            .timeout(TIMEOUT)
            .json(&body)
            .send()
            .await
            .map_err(|_| failed())?;
        if !response.status().is_success() {
            return Err(failed());
        }
        let answer: Value = serde_json::from_slice(&crate::auth::bounded_body(response).await?)
            .map_err(|_| failed())?;
        answer["sha256"]
            .as_str()
            .filter(|_| answer["sizeBytes"].as_u64() == Some(file.size as u64))
            .map(str::to_owned)
            .ok_or_else(failed)
    }
}
