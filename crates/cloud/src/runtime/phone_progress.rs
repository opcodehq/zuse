//! What a person's cloud chats are doing, for their phones
//! (`crate::phone_progress`). States are read from the turns; how far a run
//! has come is what its computer reported last.
use super::*;
use zuse_protocol::phone_progress::{
    CloudRuns, MAX_RUNS, MAX_STEP, NamedRun, ProgressChat, ProgressState, STEPS, Texts,
};

/// Reports are of no use after this long.
const KEEP_RUNS_MS: i64 = 86_400_000;

/// The latest turn of each chat the person started that runs, waits or ended
/// after `$2`. Computers with a purpose of their own (an Intern's) are not
/// chats of a person, and someone who left a workspace hears no more of it.
const TURNS: &str =
    "SELECT jsonb_build_object('workspace_id',w.workspace_id,'account_id',w.account_id,
  'renamed',CASE WHEN s.session_id=w.initial_session_id THEN w.request_config->>'rustChatTitle' END,
  'session_id',s.session_id,'metadata_ciphertext',s.metadata_ciphertext,
  'state',e.state,'started_at',COALESCE(e.started_at,e.created_at),'finished_at',e.finished_at,
  'run_ciphertext',r.run_ciphertext)
 FROM api_cloud_workspaces w
 JOIN zuse_rust_task_command_sessions s ON s.workspace_id=w.workspace_id AND s.state='active'
 JOIN LATERAL (
  SELECT state,started_at,finished_at,created_at FROM zuse_rust_task_command_execution
  WHERE workspace_id=w.workspace_id AND session_id=s.session_id AND message_id IS NOT NULL
   AND (state IN ('running','waiting-input') OR finished_at>$2)
  ORDER BY created_at DESC,command_id DESC LIMIT 1
 ) e ON true
 LEFT JOIN zuse_rust_progress_runs r ON r.workspace_id=w.workspace_id AND r.session_id=s.session_id
  AND r.reported_at>=COALESCE(e.started_at,e.created_at)
 WHERE w.request_config->>'rustActorId'=$1 AND w.desired_state IN ('ready','paused')
  AND w.request_config->'computerPurpose' IS NULL
  AND NOT EXISTS(SELECT 1 FROM zuse_workspace_member_changes c
   WHERE c.target_user_id=$1 AND w.account_id='organization:'||c.organization_id
    AND (c.desired_role IS NULL OR c.desired_role='billing'))
 LIMIT 200";

fn run_context(owner: &str, id: &str, chat: &str) -> String {
    super::task_commands::context(owner, id, chat, "session", "run")
}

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
        let run = self.reported_run(row);
        let steps = run.as_ref().map_or(&[][..], |run| &run.step_names);
        Some(ProgressChat {
            id: row["session_id"].as_str()?.to_owned(),
            state,
            since: since.as_i64()?,
            sealed: false,
            texts: Texts::of(title.as_deref(), steps),
            run: run.map(|run| run.run),
        })
    }

    fn reported_run(&self, row: &Value) -> Option<NamedRun> {
        let text = |name: &str| row[name].as_str();
        let context = run_context(
            text("account_id")?,
            text("workspace_id")?,
            text("session_id")?,
        );
        let plain = self.master.open_api(&context, text("run_ciphertext")?);
        serde_json::from_slice(&plain.ok()?).ok()
    }

    /// Takes in how far the runs on computer `id` have come. False when no
    /// phone of the person follows them; then nothing is kept.
    pub async fn runs_came_further(
        &self,
        id: &str,
        credential: &str,
        report: &CloudRuns,
        now: i64,
    ) -> Result<bool, ApiError> {
        let fits = |run: &NamedRun| {
            run.run.agent.len() <= 256
                && run.step_names.len() <= STEPS
                && run.step_names.iter().all(|step| step.len() <= MAX_STEP * 4)
        };
        if report.runs.len() > MAX_RUNS || !report.runs.values().all(fits) {
            return Err(ApiError::bad_request("cloud_run_progress_invalid"));
        }
        let row: Value =
            crate::db::chat_row::optional(&self.pool, id, None, crate::db::chat_row::Lock::None)
                .await?
                .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        super::mailbox::runtime_auth(&row, credential, now)?;
        let config = &row["request_config"];
        if config["rustRuntimeStorage"]["storageIncarnationId"] != report.storage_incarnation_id {
            return Err(ApiError::conflict("cloud_run_progress_runtime_fenced"));
        }
        let person = config["rustActorId"].as_str().unwrap_or_default();
        let followed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_progress_phones WHERE account_id=$1)",
        )
        .bind(person)
        .fetch_one(&self.pool)
        .await?;
        if !followed {
            return Ok(false);
        }
        let owner = required(&row, "account_id")?;
        let mut tx = self.pool.begin().await?;
        for (chat, run) in &report.runs {
            let sealed = self
                .master
                .seal_api(&run_context(owner, id, chat), &json!(run).to_string())
                .map_err(ApiError::unavailable_because(
                    "cloud_run_progress_unavailable",
                ))?;
            sqlx::query(
                "INSERT INTO zuse_rust_progress_runs(workspace_id,session_id,run_ciphertext,reported_at)
                 SELECT workspace_id,session_id,$3,$4 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2
                 ON CONFLICT(workspace_id,session_id) DO UPDATE SET run_ciphertext=EXCLUDED.run_ciphertext,reported_at=EXCLUDED.reported_at",
            )
            .bind(id)
            .bind(chat)
            .bind(sealed)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("DELETE FROM zuse_rust_progress_runs WHERE reported_at<$1")
            .bind(now - KEEP_RUNS_MS)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO zuse_rust_progress_wakes(account_id) VALUES($1)")
            .bind(person)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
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
        let title = |row: &Value| control.progress_of(row).unwrap().texts.title;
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
