//! What a person's cloud chats are doing, for their phones
//! (`crate::phone_progress`). Read from the turns; nothing is stored for it.
use super::*;
use zuse_protocol::phone_progress::{ProgressChat, ProgressState};

/// The latest turn of each chat the person started that runs, waits or ended
/// after `$2`. Computers with a purpose of their own (an Intern's) are not
/// chats of a person, and someone who left a workspace hears no more of it.
const TURNS: &str =
    "SELECT jsonb_build_object('workspace_id',w.workspace_id,'account_id',w.account_id,
  'renamed',CASE WHEN s.session_id=w.initial_session_id THEN w.request_config->>'rustChatTitle' END,
  'session_id',s.session_id,'metadata_ciphertext',s.metadata_ciphertext,
  'state',e.state,'started_at',COALESCE(e.started_at,e.created_at),'finished_at',e.finished_at)
 FROM api_cloud_workspaces w
 JOIN zuse_rust_task_command_sessions s ON s.workspace_id=w.workspace_id AND s.state='active'
 JOIN LATERAL (
  SELECT state,started_at,finished_at,created_at FROM zuse_rust_task_command_execution
  WHERE workspace_id=w.workspace_id AND session_id=s.session_id AND message_id IS NOT NULL
   AND (state IN ('running','waiting-input') OR finished_at>$2)
  ORDER BY created_at DESC,command_id DESC LIMIT 1
 ) e ON true
 WHERE w.request_config->>'rustActorId'=$1 AND w.desired_state IN ('ready','paused')
  AND w.request_config->'computerPurpose' IS NULL
  AND NOT EXISTS(SELECT 1 FROM zuse_workspace_member_changes c
   WHERE c.target_user_id=$1 AND w.account_id='organization:'||c.organization_id
    AND (c.desired_role IS NULL OR c.desired_role='billing'))
 LIMIT 200";

impl RuntimeControl {
    #[cfg(test)]
    pub(crate) fn for_phone_progress(pool: PgPool) -> Self {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let signing = ed25519_dalek::SigningKey::from_bytes(&[26; 32]);
        let public = B64.encode(signing.verifying_key().as_bytes());
        let jwk = json!({"kty": "OKP", "crv": "Ed25519", "d": B64.encode([26; 32]), "x": public});
        Self::from_pool(
            pool,
            MasterKey::parse(&B64.encode([27; 32])).unwrap(),
            TicketSigner::from_jwk(&jwk.to_string(), "https://fixture.invalid").unwrap(),
        )
    }

    pub(crate) async fn chats_in_progress(
        &self,
        person: &str,
        ended_after: i64,
    ) -> Result<Vec<ProgressChat>, ApiError> {
        let rows: Vec<Value> = sqlx::query_scalar(TURNS)
            .bind(person)
            .bind(ended_after)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .iter()
            .filter_map(|row| self.progress_of(row))
            .collect())
    }

    fn progress_of(&self, row: &Value) -> Option<ProgressChat> {
        let (state, since) = match row["state"].as_str()? {
            "running" => (ProgressState::Working, &row["started_at"]),
            "waiting-input" => (ProgressState::Waiting, &row["started_at"]),
            "completed" => (ProgressState::Done, &row["finished_at"]),
            "failed" | "outcome-unknown" => (ProgressState::Failed, &row["finished_at"]),
            // Stopped by a person.
            _ => return None,
        };
        // A title that cannot be opened is left out; the state still counts.
        let title = row["renamed"].as_str().map(str::to_owned).or_else(|| {
            let metadata = self.task_session_metadata(row, row).ok()?;
            metadata["title"].as_str().map(str::to_owned)
        });
        Some(ProgressChat {
            id: row["session_id"].as_str()?.to_owned(),
            state,
            since: since.as_i64()?,
            title: title.map(|title| {
                title
                    .chars()
                    .take(zuse_protocol::phone_progress::MAX_TITLE)
                    .collect()
            }),
            sealed: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_chat_is_called_what_its_person_calls_it() {
        let control = RuntimeControl::for_phone_progress(
            PgPool::connect_lazy("postgres://localhost/unused").unwrap(),
        );
        let named = json!({"title": "Fix the login page"});
        let sealed = control
            .seal_session_metadata("person", "ws", "chat", &named)
            .unwrap();
        let mut row = json!({
            "workspace_id": "ws", "account_id": "person", "session_id": "chat",
            "metadata_ciphertext": sealed, "state": "running", "started_at": 5,
        });
        let title = |row: &Value| control.progress_of(row).unwrap().title;
        assert_eq!(title(&row).as_deref(), Some("Fix the login page"));
        row["renamed"] = json!("Login");
        assert_eq!(title(&row).as_deref(), Some("Login"));

        // An unreadable title hides the title, not the chat.
        row["renamed"] = Value::Null;
        row["metadata_ciphertext"] = json!("broken");
        assert_eq!(title(&row), None);
        // Stopped by hand: nothing to tell.
        row["state"] = json!("cancelled");
        assert!(control.progress_of(&row).is_none());
    }
}
