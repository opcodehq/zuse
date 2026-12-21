//! Files an Intern attaches to its Slack posts, with Slack's external upload
//! flow: this service asks Slack for an upload URL per file, the Intern's
//! computer sends the bytes to that URL itself, and the post then shares the
//! uploaded files into its channel or thread. File bytes never pass through
//! this service or its database.
//!
//! `files:write` came after the first installs. An install without it still
//! posts the text, with a note that an admin must reinstall Zuse in Slack.
use super::*;
use zuse_protocol::slack::{
    SLACK_FILES_NEED_REINSTALL, SLACK_FILES_PER_POST, SlackFile, slack_file_refusal,
};

pub(super) const FILES_SCOPE: &str = "files:write";

/// An upload Slack handed out for one post's place, sealed so a post can only
/// share files prepared for the same Intern and channel.
#[derive(Serialize, Deserialize)]
pub(super) struct Upload {
    file: String,
    title: String,
}

/// How a post's files ended up.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Attached {
    Posted,
    NeedsReinstall,
    Failed,
}
impl Attached {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Posted => "posted",
            Self::NeedsReinstall => "needsReinstall",
            Self::Failed => "failed",
        }
    }
}

fn upload_context(owner_key: &str, channel: &str) -> String {
    format!("zuse-slack-upload-v1\n{owner_key}\n{channel}")
}

impl Slack {
    /// Whether the install granted `files:write`, read like
    /// `chat:write.customize`: an install from before scopes were recorded
    /// has not.
    async fn files_granted(&self, team: &str) -> Result<bool, ApiError> {
        let granted: Option<Option<String>> =
            sqlx::query_scalar("SELECT granted_scopes FROM zuse_rust_slack_installs WHERE team_id=$1")
                .bind(team)
                .fetch_optional(&self.pool)
                .await?;
        Ok(!missing_scopes(granted.flatten().as_deref()).contains(&FILES_SCOPE))
    }

    /// Slack upload URLs for `files`, one each, with the sealed tickets a post
    /// passes back to share them.
    pub(super) async fn prepare_files(
        &self,
        owner_key: &str,
        team: &str,
        channel: &str,
        token: &str,
        files: Vec<SlackFile>,
    ) -> Result<Value, ApiError> {
        if files.is_empty() || files.len() > SLACK_FILES_PER_POST {
            return Err(invalid());
        }
        if files.iter().any(|file| slack_file_refusal(file).is_some()) {
            return Err(ApiError::bad_request("slack_file_refused"));
        }
        let reinstall = || {
            Ok(json!({
                "linked": true,
                "uploads": [],
                "files": Attached::NeedsReinstall.label(),
                "note": SLACK_FILES_NEED_REINSTALL,
            }))
        };
        if !self.files_granted(team).await? {
            return reinstall();
        }
        let mut uploads = Vec::with_capacity(files.len());
        for file in files {
            let name = file.name.trim().to_owned();
            let reply = match self
                .call(
                    token,
                    "files.getUploadURLExternal",
                    json!({"filename": name, "length": file.size.to_string()}),
                )
                .await?
            {
                Ok(reply) => reply,
                // Recorded scopes can be stale; Slack has the last word.
                Err(error) if error == "missing_scope" => return reinstall(),
                Err(_) => return Err(unavailable()),
            };
            let (Some(url), Some(id)) = (reply["upload_url"].as_str(), reply["file_id"].as_str())
            else {
                return Err(unavailable());
            };
            let ticket = self.seal(
                &upload_context(owner_key, channel),
                &Upload {
                    file: id.to_owned(),
                    title: name.clone(),
                },
            )?;
            uploads.push(json!({"name": name, "uploadUrl": url, "ticket": ticket}));
        }
        Ok(json!({"linked": true, "uploads": uploads}))
    }

    /// The uploads a post's tickets name, refused unless every one was
    /// prepared for this place.
    pub(super) fn open_uploads(
        &self,
        owner_key: &str,
        channel: &str,
        tickets: &[String],
    ) -> Result<Vec<Upload>, ApiError> {
        if tickets.len() > SLACK_FILES_PER_POST {
            return Err(invalid());
        }
        tickets
            .iter()
            .map(|ticket| {
                self.open(&upload_context(owner_key, channel), ticket)
                    .map_err(|_| invalid())
            })
            .collect()
    }

    /// Share uploaded files in `channel`, in `thread` when the post replied
    /// in one. Never fails the post they belong to.
    pub(super) async fn complete_files(
        &self,
        token: &str,
        channel: &str,
        thread: Option<&str>,
        uploads: &[Upload],
    ) -> Attached {
        let files: Vec<Value> = uploads
            .iter()
            .map(|upload| json!({"id": upload.file, "title": upload.title}))
            .collect();
        let mut body = json!({
            "files": Value::Array(files).to_string(),
            "channel_id": channel,
        });
        if let Some(thread) = thread {
            body["thread_ts"] = json!(thread);
        }
        match self.call(token, "files.completeUploadExternal", body).await {
            Ok(Ok(_)) => Attached::Posted,
            Ok(Err(error)) if error == "missing_scope" => Attached::NeedsReinstall,
            Ok(Err(error)) => {
                tracing::warn!(%error, "Slack refused an Intern's files");
                Attached::Failed
            }
            Err(error) => {
                tracing::warn!(code = error.code, "Slack refused an Intern's files");
                Attached::Failed
            }
        }
    }
}
