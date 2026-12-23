//! Calls on a cloud Intern ([`zuse_protocol::intern_relay`]), relayed to its
//! computer through the command mailbox. This is the one way any client
//! changes or reads a cloud Intern: nothing connects to the computer itself.
//! Who may make a call is decided here, by the chat access rule: any member
//! who may message the Intern may talk to it; only its owner may change it
//! ([`ChatOperation::ManageIntern`]).
use super::*;
use crate::access::{Access, ChatOperation, WorkspaceChat};
use zuse_protocol::intern_relay::{self as relay, Call, Reply, Request};

/// Fields only the app's own engine reads, or only a computer sets.
fn client_only(key: &str) -> bool {
    key.starts_with('_')
        || matches!(
            key,
            "cloudWorkspaceId"
                | "cloudCreate"
                | "targetDeviceId"
                | "expectedAccountId"
                | "expectedOrganizationId"
        )
}

fn command_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-:.".contains(&b))
}

/// The lane of an Intern's calls: in order, apart from its chats.
fn lane(intern: &str) -> String {
    format!("zapper:{intern}")
}

impl RuntimeControl {
    /// Seal `request` into the computer's mailbox (waking it when it
    /// sleeps). The reply is read with [`Self::intern_call_status`].
    pub async fn intern_call_submit(
        &self,
        id: &str,
        access: &Access,
        request: Request,
        now: i64,
    ) -> Result<Value, ApiError> {
        if !command_id(&request.command_id) {
            return Err(ApiError::bad_request("zapper_call_identity_invalid"));
        }
        if !relay::METHODS.contains(&request.method.as_str()) {
            return Err(ApiError::bad_request("zapper_call_method_invalid"));
        }
        let Value::Object(mut params) = request.params else {
            return Err(ApiError::bad_request("zapper_call_invalid"));
        };
        params.retain(|key, _| !client_only(key));
        // Relayed under the pre-rename method and field names (`zapperId`),
        // which runtimes of every version read; clients may send either.
        let (method, params) = relay::wire_call(&request.method, Value::Object(params));
        if serde_json::to_vec(&params).map_or(true, |bytes| bytes.len() > relay::PARAMS_BYTES) {
            return Err(ApiError::bad_request("zapper_call_too_large"));
        }
        self.require_workspace_plan(&access.owner_id, now).await?;
        let fresh = self
            .scope_chat_actor(id, access, ChatOperation::Write)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        if let Some((_, policy)) = &fresh
            && !policy.matches(&row)
        {
            return Err(ApiError::conflict("workspace_sharing_changed"));
        }
        let authorized = fresh.as_ref().map_or(access, |(access, _)| access);
        self.authorize_task_command_row(&row, authorized, true)?;
        let intern = intern_of(&row)?;
        if params["zapperId"].as_str() != Some(intern) {
            return Err(ApiError::bad_request("zapper_call_scope_mismatch"));
        }
        if relay::manages(&method, &params) {
            WorkspaceChat::from_row(&row)?
                .authorize(authorized, ChatOperation::ManageIntern)
                .map_err(|_| ApiError::forbidden("zapper_owner_required"))?;
        }
        if !task_commands::command_mode(&row) || row["wrapped_transcript_key"].is_null() {
            return Err(ApiError::conflict("cloud_command_runtime_update_required"));
        }
        // A new Intern's computer takes its first call before its runtime
        // has started; the base's runtime is the one that will answer it.
        if !capabilities::RuntimeCapabilities::of(&mut *tx, &row)
            .await?
            .has(relay::CAPABILITY)
        {
            let waiting = self
                .demand_runtime_update(&mut tx, &row, relay::CAPABILITY, now)
                .await;
            tx.commit().await?;
            return Err(waiting);
        }
        let existing: Option<(String, Value)> = sqlx::query_as(
            "SELECT state,envelope FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2",
        )
        .bind(id)
        .bind(&request.command_id)
        .fetch_optional(&mut *tx)
        .await?;
        let call = Call {
            command_id: request.command_id.clone(),
            session_id: intern.to_owned(),
            method,
            params,
        };
        let bytes = zeroize::Zeroizing::new(
            serde_json::to_vec(&call).map_err(|_| ApiError::bad_request("zapper_call_invalid"))?,
        );
        let envelope = self.seal_command(
            &row,
            authorized,
            intern,
            &call.command_id,
            relay::KIND,
            &bytes,
            now,
        )?;
        // A retry of the same call returns where it is; another under its
        // identity is refused.
        if let Some((state, existing)) = existing {
            if existing["kind"] != relay::KIND
                || existing["fingerprint"] != envelope.fingerprint.as_str()
            {
                return Err(ApiError::conflict("command-fingerprint-mismatch"));
            }
            tx.commit().await?;
            return Ok(json!({"commandId":call.command_id,"state":state}));
        }
        let accepted = self
            .insert_task_envelope_tx(&mut tx, &row, &envelope, &lane(intern), now)
            .await?;
        // A running computer takes the call at once. A call is not a
        // message and starts no computer: a sleeping one takes it when a
        // message wakes it, which the wake rule decides here as anywhere.
        let running = row["state"] == "ready"
            && row["runtime_state"] == "online"
            && row["desired_state"] == "ready";
        let wake = if running {
            json!({"state":"ready"})
        } else {
            let wake = self.evaluate_tx(&mut tx, &row, now).await?;
            wake.reply().unwrap_or_else(|| json!({"state":"asleep"}))
        };
        tx.commit().await?;
        let _ = self.mailbox_changes.send(Arc::from(id));
        super::lifecycle::wakeup::send();
        Ok(json!({"commandId":call.command_id,"state":accepted["state"],"wake":wake}))
    }

    /// Where a call is, and once the computer ran it, its reply. Only the
    /// member who made the call reads it.
    pub async fn intern_call_status(
        &self,
        id: &str,
        access: &Access,
        command: &str,
    ) -> Result<Value, ApiError> {
        if !command_id(command) {
            return Err(ApiError::bad_request("zapper_call_identity_invalid"));
        }
        let fresh = self
            .scope_chat_actor(id, access, ChatOperation::Write)
            .await?;
        let authorized = fresh.as_ref().map_or(access, |(access, _)| access);
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        self.authorize_task_command_row(&row, authorized, true)?;
        let found: Option<(String, Option<String>, Option<String>, Option<String>, Value)> =
            sqlx::query_as("SELECT state,category,result_iv,result_ciphertext,envelope FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2")
                .bind(id)
                .bind(command)
                .fetch_optional(&self.pool)
                .await?;
        let not_found = || ApiError::not_found("zapper_call_not_found");
        let (state, category, iv, ciphertext, envelope) = found.ok_or_else(not_found)?;
        if envelope["kind"] != relay::KIND
            || zuse_protocol::cloud_commands::command_principal(envelope.get("actor"))
                .map_or_else(|| access.owner_id.clone(), |sender| sender.subject)
                != authorized.actor.account_id
        {
            return Err(not_found());
        }
        let mut status = json!({"commandId":command,"state":state});
        if let Some(category) = category {
            status["category"] = json!(category);
        }
        if state != "applied" {
            return Ok(status);
        }
        let reply = match (iv, ciphertext) {
            (Some(iv), Some(ciphertext)) => {
                self.open_intern_reply(&row, envelope, &iv, &ciphertext)
            }
            _ => None,
        };
        match reply {
            Some(reply) if reply.command_id == command => {
                status["result"] = reply.result.unwrap_or(Value::Null);
                if let Some(page) = reply.page {
                    status["page"] = json!(page);
                }
                if let Some(error) = reply.error {
                    status["error"] = json!(error);
                }
            }
            _ => status["error"] = json!("The Intern's reply couldn't be read."),
        }
        Ok(status)
    }

    fn open_intern_reply(
        &self,
        row: &Value,
        envelope: Value,
        iv: &str,
        ciphertext: &str,
    ) -> Option<Reply> {
        let envelope: zuse_protocol::cloud_commands::CommandEnvelope =
            serde_json::from_value(envelope).ok()?;
        let key = self
            .master
            .open_transcript_key(
                row["account_id"].as_str()?,
                row["workspace_id"].as_str()?,
                row["wrapped_transcript_key"].as_str()?,
            )
            .ok()?;
        let key = zuse_cloud_runtime::mailbox::CommandKey::parse(&key).ok()?;
        let bytes = key.decrypt_result(&envelope, iv, ciphertext).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// The Intern an Intern computer is for; any other computer has none.
fn intern_of(row: &Value) -> Result<&str, ApiError> {
    crate::store::Workspace::intern_id(row)
        .ok_or_else(|| ApiError::not_found("zapper_computer_not_found"))
}
