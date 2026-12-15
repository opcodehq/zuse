//! Zapper calls the server relayed through the mailbox
//! ([`zuse_protocol::zapper_relay`]). The server decided who may make each
//! one; this computer checks the call is for its own Zapper, runs it on its
//! engine and seals the reply into the acknowledgment.
use super::*;
use zuse_protocol::zapper_relay::{self as relay, Call, Reply};

/// Fields only the app's own engine reads, or only the computer sets.
const REFUSED_FIELDS: &[&str] = &[
    "cloudWorkspaceId",
    "cloudCreate",
    "targetDeviceId",
    "expectedAccountId",
    "expectedOrganizationId",
];

pub(super) fn decode(
    envelope: &CommandEnvelope,
    bytes: &[u8],
) -> std::result::Result<Call, &'static str> {
    let call: Call = serde_json::from_slice(bytes).map_err(|_| "command-payload-invalid")?;
    if call.command_id != envelope.command_id || call.session_id != envelope.session_id {
        return Err("command-payload-identity-mismatch");
    }
    if !relay::METHODS.contains(&call.method.as_str()) {
        return Err("zapper-call-method-not-allowed");
    }
    let params = call
        .params
        .as_object()
        .ok_or("zapper-call-params-invalid")?;
    if params
        .keys()
        .any(|key| key.starts_with('_') || REFUSED_FIELDS.contains(&key.as_str()))
    {
        return Err("zapper-call-params-invalid");
    }
    // The session of a Zapper call is the Zapper it is for.
    if params.get("zapperId").and_then(Value::as_str) != Some(call.session_id.as_str()) {
        return Err("zapper-call-scope-mismatch");
    }
    Ok(call)
}

/// The sealed reply, or `None` when it can't be sealed (the acknowledgment
/// then carries no reply). One too large to deliver becomes an error.
pub(super) fn seal(
    key: &CommandKey,
    envelope: &CommandEnvelope,
    reply: &Reply,
) -> Option<(String, String)> {
    let mut bytes = serde_json::to_vec(reply).ok()?;
    if bytes.len() > relay::REPLY_BYTES {
        bytes = serde_json::to_vec(&Reply {
            command_id: reply.command_id.clone(),
            result: None,
            error: Some("The Zapper's reply is too large to send.".into()),
        })
        .ok()?;
    }
    key.encrypt(envelope, &bytes).ok()
}

/// Run `call` on this computer's engine. A method's own error is its reply;
/// only a call that never reached the engine is an admission failure.
pub async fn run_zapper_call(rpc: &dyn zuse_rpc::RpcService, call: &Call) -> Result<Reply> {
    let reply = |result: Option<Value>, error: Option<String>| Reply {
        command_id: call.command_id.clone(),
        result,
        error,
    };
    Ok(match rpc.handle(&call.method, call.params.clone()).await {
        Ok(zuse_rpc::RpcReply::Value(value)) => reply(Some(value), None),
        Ok(_) => reply(None, Some("The Zapper gave no reply.".into())),
        Err(error) => reply(None, Some(error.to_string())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(kind: &str) -> CommandEnvelope {
        CommandEnvelope {
            protocol_version: zuse_protocol::cloud_commands::PROTOCOL_VERSION,
            workspace_id: "computer".into(),
            session_id: "zapper".into(),
            command_id: "call".into(),
            kind: kind.into(),
            fingerprint: String::new(),
            schema_version: 1,
            key_version: 1,
            destruction_fence: 0,
            created_at: 1,
            iv: String::new(),
            ciphertext: String::new(),
            dependencies: vec![],
            actor: None,
            author: None,
        }
    }
    fn call(method: &str, params: Value) -> Vec<u8> {
        serde_json::to_vec(&Call {
            command_id: "call".into(),
            session_id: "zapper".into(),
            method: method.into(),
            params,
        })
        .unwrap()
    }

    #[test]
    fn a_call_reaches_only_its_own_zapper_with_its_own_fields() {
        let envelope = envelope(relay::KIND);
        let method = zuse_protocol::control::ZAPPER_COMMAND;
        decode(&envelope, &call(method, json!({"zapperId":"zapper"}))).unwrap();
        for (method, params, code) in [
            (
                method,
                json!({"zapperId":"other"}),
                "zapper-call-scope-mismatch",
            ),
            (method, json!({}), "zapper-call-scope-mismatch"),
            (
                method,
                json!({"zapperId":"zapper","_zapperActor":"chat"}),
                "zapper-call-params-invalid",
            ),
            (
                method,
                json!({"zapperId":"zapper","cloudWorkspaceId":"computer"}),
                "zapper-call-params-invalid",
            ),
            (
                "Mutate",
                json!({"zapperId":"zapper"}),
                "zapper-call-method-not-allowed",
            ),
        ] {
            assert_eq!(decode(&envelope, &call(method, params)).err(), Some(code));
        }
    }

    #[test]
    fn the_reply_is_sealed_for_its_command_and_a_huge_one_becomes_an_error() {
        let key = CommandKey::parse(&B64.encode([7u8; 32])).unwrap();
        let envelope = envelope(relay::KIND);
        let small = Reply {
            command_id: "call".into(),
            result: Some(json!({"ok":true})),
            error: None,
        };
        let (iv, ciphertext) = seal(&key, &envelope, &small).unwrap();
        let opened: Reply =
            serde_json::from_slice(&key.decrypt_result(&envelope, &iv, &ciphertext).unwrap())
                .unwrap();
        assert_eq!(opened, small);
        let mut other = envelope.clone();
        other.command_id = "another".into();
        assert!(key.decrypt_result(&other, &iv, &ciphertext).is_err());

        let huge = Reply {
            command_id: "call".into(),
            result: Some(json!("x".repeat(relay::REPLY_BYTES))),
            error: None,
        };
        let (iv, ciphertext) = seal(&key, &envelope, &huge).unwrap();
        let opened: Reply =
            serde_json::from_slice(&key.decrypt_result(&envelope, &iv, &ciphertext).unwrap())
                .unwrap();
        assert!(opened.result.is_none() && opened.error.is_some());
    }
}
