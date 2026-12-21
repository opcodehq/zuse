//! Calls on a cloud Intern go through the server, which checks who may make
//! them and relays them to the Intern's computer through its command mailbox
//! (see [`zuse_protocol::intern_relay`]). This engine never connects to that
//! computer for them, so team computers work like personal ones.
use super::*;

/// Make `method` on the Intern living on `workspace` and wait (up to
/// `within`) for the computer's reply. A sleeping computer wakes for it. A
/// reply too large for one acknowledgment arrives in pages, read in turn.
pub(crate) async fn call(
    api: Arc<CloudApi>,
    auth: &Auth,
    workspace: &str,
    method: &str,
    params: Value,
    within: Duration,
) -> Result<Value> {
    let deadline = tokio::time::Instant::now() + within;
    let params = zuse_protocol::interns::legacy::from_legacy_params(params);
    let intern = params["internId"].clone();
    let mut text = Vec::new();
    let mut outcome = once(&api, auth, workspace, method, params, deadline).await?;
    loop {
        let page = match outcome {
            Outcome::Done(value) => return Ok(value),
            Outcome::Page(page) => page,
        };
        let next = assemble(&mut text, page)?;
        let Some(cursor) = next else {
            return Ok(serde_json::from_slice(&text)?);
        };
        outcome = once(
            &api,
            auth,
            workspace,
            zuse_protocol::intern_relay::PAGE_METHOD,
            json!({"internId": intern, "cursor": cursor}),
            deadline,
        )
        .await?;
    }
}

/// What one relayed call returned: the whole result, or one page of it.
enum Outcome {
    Done(Value),
    Page(zuse_protocol::intern_relay::Page),
}

/// Add `page` to the result read so far; the cursor of the next page, if any.
fn assemble(text: &mut Vec<u8>, page: zuse_protocol::intern_relay::Page) -> Result<Option<String>> {
    use base64::Engine as _;
    ensure!(
        page.offset == text.len() && page.total <= 256 * 1024 * 1024,
        "The Intern's reply arrived out of order. Try again."
    );
    text.extend(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&page.data)
            .map_err(|_| anyhow::anyhow!("The Intern's reply couldn't be read."))?,
    );
    ensure!(
        text.len() <= page.total && (page.next.is_some() || text.len() == page.total),
        "The Intern's reply arrived incomplete. Try again."
    );
    Ok(page.next)
}

/// The calls route under its pre-rename name, which every server mounts.
const CALLS: &str = "zapper-calls";

async fn once(
    api: &Arc<CloudApi>,
    auth: &Auth,
    workspace: &str,
    method: &str,
    params: Value,
    deadline: tokio::time::Instant,
) -> Result<Outcome> {
    let organization = auth.state().org_id().map(str::to_owned);
    let command = uuid::Uuid::new_v4().to_string();
    // Pre-rename method, fields and route: a server or computer from before
    // Zappers were renamed Interns only knows those; newer ones accept both.
    let (method, params) = zuse_protocol::intern_relay::wire_call(method, params);
    let request = zuse_protocol::intern_relay::Request {
        command_id: command.clone(),
        method,
        params,
    };
    let token = auth.access_token().await.map_err(session_error)?;
    // Subscribe before POST so a fast completion hint arrives without waiting
    // out the backoff timer.
    let mut events = api
        .account_events
        .subscribe(api.clone(), auth.clone())
        .ok()
        .map(|(_feed, rx)| rx);
    api.request_unmapped(
        &token,
        &["v1", "cloud", "workspaces", workspace, CALLS],
        Some(serde_json::to_value(&request)?),
        organization.as_deref(),
        reqwest::Method::POST,
    )
    .await
    .map_err(refusal)?;
    // A running computer answers within tens of milliseconds: wake immediately
    // on an account-event hint, or back off while a sleeping computer boots.
    let mut wait = Duration::from_millis(50);
    loop {
        if let Some(rx) = events.as_mut() {
            let sleep = tokio::time::sleep(wait);
            tokio::pin!(sleep);
            loop {
                tokio::select! {
                    _ = &mut sleep => break,
                    event = rx.recv() => match event {
                        Ok(frame) if frame["data"]["workspaceId"].as_str() == Some(workspace) => break,
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                        Err(_) => {
                            events = None;
                            break;
                        }
                    }
                }
            }
        } else {
            tokio::time::sleep(wait).await;
        }
        wait = (wait * 2).min(Duration::from_secs(2));
        let token = auth.access_token().await.map_err(session_error)?;
        let status = match api
            .request_unmapped(
                &token,
                &["v1", "cloud", "workspaces", workspace, CALLS, &command],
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
        if let Some(outcome) = settled(&status) {
            return outcome;
        }
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!(
                "The Intern's computer didn't answer in time. It will still make the change when it wakes."
            );
        }
    }
}

/// The outcome of a call the computer has finished with, if it has.
fn settled(status: &Value) -> Option<Result<Outcome>> {
    Some(match status["state"].as_str()? {
        "applied" => match (status["error"].as_str(), status.get("page")) {
            (Some(error), _) => Err(anyhow::anyhow!("{error}")),
            (None, Some(page)) => serde_json::from_value(page.clone())
                .map(Outcome::Page)
                .map_err(|_| anyhow::anyhow!("The Intern's reply couldn't be read.")),
            (None, None) => Ok(Outcome::Done(status["result"].clone())),
        },
        "outcome-unknown" => Err(anyhow::anyhow!(
            "The Intern's computer stopped before confirming the change. Check the Intern before trying again."
        )),
        "rejected" => Err(anyhow::anyhow!(
            "The Intern's computer refused the request{}.",
            status["category"]
                .as_str()
                .map(|code| format!(" ({code})"))
                .unwrap_or_default()
        )),
        "expired" | "cancelled" => Err(anyhow::anyhow!(
            "The request expired before the Intern's computer took it."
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
        "zapper_owner_required" | "intern_owner_required" => {
            anyhow::anyhow!("Only the Intern's owner can change its settings or status.")
        }
        "zapper_computer_not_found"
        | "zapper_call_not_found"
        | "intern_computer_not_found"
        | "intern_call_not_found" => {
            anyhow::anyhow!("This Intern's computer is gone.")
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
    use base64::Engine as _;

    fn done(status: Value) -> Value {
        match settled(&status).unwrap().unwrap() {
            Outcome::Done(value) => value,
            Outcome::Page(_) => panic!("expected a whole result"),
        }
    }

    #[test]
    fn only_a_finished_call_settles_and_a_method_error_is_its_outcome() {
        assert!(settled(&json!({"state":"leased"})).is_none());
        assert!(settled(&Value::Null).is_none());
        assert_eq!(
            done(json!({"state":"applied","result":{"id":"z"}})),
            json!({"id":"z"})
        );
        let Some(Err(error)) =
            settled(&json!({"state":"applied","result":null,"error":"Stale revision"}))
        else {
            panic!("expected the method's error");
        };
        assert_eq!(error.to_string(), "Stale revision");
        assert!(matches!(
            settled(&json!({"state":"outcome-unknown"})),
            Some(Err(_))
        ));
    }

    /// A result larger than one reply is read page by page into the whole.
    #[test]
    fn pages_assemble_in_order_into_the_whole_result() {
        let whole = serde_json::to_vec(&json!({"events":vec!["x".repeat(1000); 400]})).unwrap();
        let size = zuse_protocol::intern_relay::PAGE_BYTES;
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let mut text = Vec::new();
        let mut offset = 0;
        while offset < whole.len() {
            let end = (offset + size).min(whole.len());
            let status = json!({"state":"applied","result":null,"page":{
                "offset":offset,"total":whole.len(),"data":b64.encode(&whole[offset..end]),
                "next":(end < whole.len()).then(|| format!("c:{end}"))}});
            let Some(Ok(Outcome::Page(page))) = settled(&status) else {
                panic!("expected a page");
            };
            assert_eq!(
                assemble(&mut text, page).unwrap().is_some(),
                end < whole.len()
            );
            offset = end;
        }
        assert_eq!(text, whole);
        // A page out of order is refused rather than corrupting the result.
        let mut partial = Vec::new();
        let late = zuse_protocol::intern_relay::Page {
            offset: 10,
            total: 20,
            data: b64.encode(b"0123456789"),
            next: None,
        };
        assert!(assemble(&mut partial, late).is_err());
    }
}
