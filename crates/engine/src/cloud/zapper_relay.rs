//! Calls on a cloud Zapper go through the server, which checks who may make
//! them and relays them to the Zapper's computer through its command mailbox
//! (see [`zuse_protocol::zapper_relay`]). This engine never connects to that
//! computer for them, so team computers work like personal ones.
use super::*;

/// Make `method` on the Zapper living on `workspace` and wait (up to
/// `within`) for the computer's reply. A sleeping computer wakes for it.
pub(crate) async fn call(
    api: Arc<CloudApi>,
    auth: &Auth,
    workspace: &str,
    method: &str,
    params: Value,
    within: Duration,
) -> Result<Value> {
    let organization = auth.state().org_id().map(str::to_owned);
    let command = uuid::Uuid::new_v4().to_string();
    let request = zuse_protocol::zapper_relay::Request {
        command_id: command.clone(),
        method: method.to_owned(),
        params,
    };
    let token = auth.access_token().await.map_err(session_error)?;
    api.request_unmapped(
        &token,
        &["v1", "cloud", "workspaces", workspace, "zapper-calls"],
        Some(serde_json::to_value(&request)?),
        organization.as_deref(),
        reqwest::Method::POST,
    )
    .await
    .map_err(refusal)?;
    let deadline = tokio::time::Instant::now() + within;
    let mut wait = Duration::from_millis(250);
    loop {
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(2));
        let token = auth.access_token().await.map_err(session_error)?;
        let status = match api
            .request_unmapped(
                &token,
                &[
                    "v1",
                    "cloud",
                    "workspaces",
                    workspace,
                    "zapper-calls",
                    &command,
                ],
                None,
                organization.as_deref(),
                reqwest::Method::GET,
            )
            .await
        {
            Ok(status) => status,
            // Not reaching the server is retried until the deadline.
            Err(error) if error.downcast_ref::<CloudHttpFailure>().is_none() => Value::Null,
            Err(error) => return Err(refusal(error)),
        };
        if let Some(reply) = settled(&status) {
            return reply;
        }
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!(
                "The Zapper's computer didn't answer in time. It will still make the change when it wakes."
            );
        }
    }
}

/// The outcome of a call the computer has finished with, if it has.
fn settled(status: &Value) -> Option<Result<Value>> {
    Some(match status["state"].as_str()? {
        "applied" => match status["error"].as_str() {
            Some(error) => Err(anyhow::anyhow!("{error}")),
            None => Ok(status["result"].clone()),
        },
        "outcome-unknown" => Err(anyhow::anyhow!(
            "The Zapper's computer stopped before confirming the change. Check the Zapper before trying again."
        )),
        "rejected" => Err(anyhow::anyhow!(
            "The Zapper's computer refused the request{}.",
            status["category"]
                .as_str()
                .map(|code| format!(" ({code})"))
                .unwrap_or_default()
        )),
        "expired" | "cancelled" => Err(anyhow::anyhow!(
            "The request expired before the Zapper's computer took it."
        )),
        _ => return None,
    })
}

/// What a refusal from the server means for the user.
fn refusal(error: anyhow::Error) -> anyhow::Error {
    let Some(code) = error
        .downcast_ref::<CloudHttpFailure>()
        .and_then(|failure| failure.code())
    else {
        return error;
    };
    match code {
        "zapper_owner_required" => {
            anyhow::anyhow!("Only the Zapper's owner can change its settings or status.")
        }
        "zapper_computer_not_found" | "zapper_call_not_found" => {
            anyhow::anyhow!("This Zapper's computer is gone.")
        }
        code => match conflict_message(code) {
            Some(message) => anyhow::anyhow!("{message}"),
            None => error,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_finished_call_settles_and_a_method_error_is_its_outcome() {
        assert!(settled(&json!({"state":"leased"})).is_none());
        assert!(settled(&Value::Null).is_none());
        assert_eq!(
            settled(&json!({"state":"applied","result":{"id":"z"}}))
                .unwrap()
                .unwrap(),
            json!({"id":"z"})
        );
        let error = settled(&json!({"state":"applied","result":null,"error":"Stale revision"}))
            .unwrap()
            .unwrap_err();
        assert_eq!(error.to_string(), "Stale revision");
        assert!(
            settled(&json!({"state":"outcome-unknown"}))
                .unwrap()
                .is_err()
        );
    }
}
