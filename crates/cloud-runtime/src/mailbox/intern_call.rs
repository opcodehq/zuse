//! Intern calls the server relayed through the mailbox
//! ([`zuse_protocol::intern_relay`]). The server decided who may make each
//! one; this computer checks the call is for its own Intern, runs it on its
//! engine and seals the reply into the acknowledgment.
use super::*;
use zuse_protocol::intern_relay::{self as relay, Call, Reply};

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
    let mut call: Call = serde_json::from_slice(bytes).map_err(|_| "command-payload-invalid")?;
    if call.command_id != envelope.command_id || call.session_id != envelope.session_id {
        return Err("command-payload-identity-mismatch");
    }
    if !relay::METHODS.contains(&call.method.as_str()) {
        return Err("intern-call-method-not-allowed");
    }
    let params = call
        .params
        .as_object()
        .ok_or("intern-call-params-invalid")?;
    if params
        .keys()
        .any(|key| key.starts_with('_') || REFUSED_FIELDS.contains(&key.as_str()))
    {
        return Err("intern-call-params-invalid");
    }
    // The session of an Intern call is the Intern it is for.
    let intern = params
        .get("internId")
        .or_else(|| params.get(zuse_protocol::interns::legacy::ID_FIELD));
    if intern.and_then(Value::as_str) != Some(call.session_id.as_str()) {
        return Err("intern-call-scope-mismatch");
    }
    // Senders use the names from before Zappers were renamed Interns; this
    // engine runs the call under its current names.
    (call.method, call.params) = relay::current_call(&call.method, call.params);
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
            error: Some("The Intern's reply is too large to send.".into()),
            page: None,
        })
        .ok()?;
    }
    key.encrypt(envelope, &bytes).ok()
}

/// Run `call` on this computer's engine. A method's own error is its reply;
/// only a call that never reached the engine is an admission failure. A
/// result too large for one reply is kept here briefly and sent in pages.
pub async fn run_intern_call(rpc: &dyn zuse_rpc::RpcService, call: &Call) -> Result<Reply> {
    let reply = |result: Option<Value>, error: Option<String>, page: Option<relay::Page>| Reply {
        command_id: call.command_id.clone(),
        result,
        error,
        page,
    };
    if call.method == relay::PAGE_METHOD {
        let cursor = call.params["cursor"].as_str().unwrap_or_default();
        return Ok(match PAGES.page(&call.session_id, cursor) {
            Some(page) => reply(None, None, Some(page)),
            None => reply(
                None,
                Some("This reply is no longer available. Try again.".into()),
                None,
            ),
        });
    }
    Ok(match rpc.handle(&call.method, call.params.clone()).await {
        Ok(zuse_rpc::RpcReply::Value(value)) => {
            let text = serde_json::to_vec(&value)?;
            if text.len() <= relay::PAGE_BYTES {
                reply(Some(value), None, None)
            } else {
                reply(None, None, Some(PAGES.first(&call.session_id, text)))
            }
        }
        Ok(_) => reply(None, Some("The Intern gave no reply.".into()), None),
        Err(error) => {
            let mut error = error.to_string();
            if error.len() > 4096 {
                let mut end = 4096;
                while !error.is_char_boundary(end) {
                    end -= 1;
                }
                error.truncate(end);
            }
            reply(None, Some(error), None)
        }
    })
}

/// Large results waiting to be read page by page. Bounded in count, bytes
/// and age; a result read to its end, or pushed out, is gone.
struct Pages(Mutex<Vec<Kept>>);
struct Kept {
    id: String,
    intern: String,
    text: Arc<Vec<u8>>,
    at: std::time::Instant,
}
static PAGES: Pages = Pages(Mutex::new(Vec::new()));
const KEPT_RESULTS: usize = 16;
const KEPT_BYTES: usize = 64 * 1024 * 1024;
const KEPT_FOR: Duration = Duration::from_secs(600);
impl Pages {
    fn first(&self, intern: &str, text: Vec<u8>) -> relay::Page {
        let mut id = [0u8; 16];
        OsRng.fill_bytes(&mut id);
        let id = B64.encode(id);
        let text = Arc::new(text);
        let mut kept = self.0.lock().unwrap();
        kept.retain(|k| k.at.elapsed() < KEPT_FOR);
        kept.push(Kept {
            id: id.clone(),
            intern: intern.to_owned(),
            text: text.clone(),
            at: std::time::Instant::now(),
        });
        while kept.len() > KEPT_RESULTS
            || kept.iter().map(|k| k.text.len()).sum::<usize>() > KEPT_BYTES
        {
            kept.remove(0);
        }
        drop(kept);
        self.part(&id, &text, 0)
    }
    fn page(&self, intern: &str, cursor: &str) -> Option<relay::Page> {
        let (id, offset) = cursor.split_once(':')?;
        let offset: usize = offset.parse().ok()?;
        let mut kept = self.0.lock().unwrap();
        let index = kept
            .iter()
            .position(|k| k.id == id && k.intern == intern && k.at.elapsed() < KEPT_FOR)?;
        let text = kept[index].text.clone();
        if offset >= text.len() {
            return None;
        }
        let page = self.part(id, &text, offset);
        if page.next.is_none() {
            kept.remove(index);
        }
        Some(page)
    }
    fn part(&self, id: &str, text: &[u8], offset: usize) -> relay::Page {
        let end = (offset + relay::PAGE_BYTES).min(text.len());
        relay::Page {
            offset,
            total: text.len(),
            data: B64.encode(&text[offset..end]),
            next: (end < text.len()).then(|| format!("{id}:{end}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(kind: &str) -> CommandEnvelope {
        CommandEnvelope {
            protocol_version: zuse_protocol::cloud_commands::PROTOCOL_VERSION,
            workspace_id: "computer".into(),
            session_id: "intern".into(),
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
            session_id: "intern".into(),
            method: method.into(),
            params,
        })
        .unwrap()
    }

    #[test]
    fn a_call_reaches_only_its_own_intern_with_its_own_fields() {
        let envelope = envelope(relay::KIND);
        let method = zuse_protocol::control::INTERN_COMMAND;
        decode(&envelope, &call(method, json!({"internId":"intern"}))).unwrap();
        for (method, params, code) in [
            (
                method,
                json!({"internId":"other"}),
                "intern-call-scope-mismatch",
            ),
            (method, json!({}), "intern-call-scope-mismatch"),
            (
                method,
                json!({"internId":"intern","_internActor":"chat"}),
                "intern-call-params-invalid",
            ),
            (
                method,
                json!({"internId":"intern","cloudWorkspaceId":"computer"}),
                "intern-call-params-invalid",
            ),
            (
                "Mutate",
                json!({"internId":"intern"}),
                "intern-call-method-not-allowed",
            ),
        ] {
            assert_eq!(decode(&envelope, &call(method, params)).err(), Some(code));
        }
    }

    /// Clients and servers send pre-rename names; the engine runs the call
    /// under its current ones.
    #[test]
    fn a_call_under_pre_rename_names_runs_under_current_ones() {
        let envelope = envelope(relay::KIND);
        let decoded = decode(
            &envelope,
            &call("ZapperCommand", json!({"zapperId":"intern"})),
        )
        .unwrap();
        assert_eq!(decoded.method, zuse_protocol::control::INTERN_COMMAND);
        assert_eq!(decoded.params, json!({"internId":"intern"}));
        assert_eq!(
            decode(&envelope, &call("ZapperFiles", json!({"zapperId":"other"}))).err(),
            Some("intern-call-scope-mismatch")
        );
        let page = decode(
            &envelope,
            &call("ZapperReplyPage", json!({"zapperId":"intern","cursor":"c"})),
        )
        .unwrap();
        assert_eq!(page.method, relay::PAGE_METHOD);
    }

    #[test]
    fn the_reply_is_sealed_for_its_command_and_a_huge_one_becomes_an_error() {
        let key = CommandKey::parse(&B64.encode([7u8; 32])).unwrap();
        let envelope = envelope(relay::KIND);
        let small = Reply {
            command_id: "call".into(),
            result: Some(json!({"ok":true})),
            error: None,
            page: None,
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
            page: None,
        };
        let (iv, ciphertext) = seal(&key, &envelope, &huge).unwrap();
        let opened: Reply =
            serde_json::from_slice(&key.decrypt_result(&envelope, &iv, &ciphertext).unwrap())
                .unwrap();
        assert!(opened.result.is_none() && opened.error.is_some());
    }

    /// An Intern whose events or files answer with this.
    struct Answers(Value);
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Answers {
        async fn handle(
            &self,
            _: &str,
            _: Value,
        ) -> std::result::Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            zuse_rpc::RpcReply::value(&self.0)
        }
    }

    #[tokio::test]
    async fn a_result_larger_than_one_reply_arrives_whole_in_pages() {
        let key = CommandKey::parse(&B64.encode([9u8; 32])).unwrap();
        let envelope = envelope(relay::KIND);
        // A busy Intern's history: far more than one acknowledgment holds,
        // with text that grows when escaped.
        let events: Vec<Value> = (0..4000)
            .map(|n| json!({"id":format!("event-{n}"),"text":format!("line \"{n}\"\n\u{e9}").repeat(20)}))
            .collect();
        let whole = json!({"events": events});
        assert!(serde_json::to_vec(&whole).unwrap().len() > 4 * relay::REPLY_BYTES);
        let rpc = Answers(whole.clone());
        let call = |id: &str, method: &str, params: Value| Call {
            command_id: id.into(),
            session_id: "intern".into(),
            method: method.into(),
            params,
        };
        let mut reply = run_intern_call(
            &rpc,
            &call(
                "events",
                zuse_protocol::control::INTERN_EVENTS,
                json!({"internId":"intern"}),
            ),
        )
        .await
        .unwrap();
        let mut text = Vec::new();
        let mut pages = 0;
        loop {
            // Every page seals under the limit, never as the too-large error.
            let (iv, ciphertext) = seal(&key, &envelope, &reply).unwrap();
            let opened: Reply =
                serde_json::from_slice(&key.decrypt_result(&envelope, &iv, &ciphertext).unwrap())
                    .unwrap();
            assert!(opened.error.is_none() && opened.result.is_none());
            let page = opened.page.unwrap();
            assert_eq!(page.offset, text.len());
            text.extend(B64.decode(&page.data).unwrap());
            pages += 1;
            let Some(next) = page.next else { break };
            // Another Intern can't read it.
            let other = Call {
                session_id: "other".into(),
                ..call(
                    "peek",
                    relay::PAGE_METHOD,
                    json!({"internId":"other","cursor":next}),
                )
            };
            assert!(run_intern_call(&rpc, &other).await.unwrap().error.is_some());
            reply = run_intern_call(
                &rpc,
                &call(
                    &format!("page-{pages}"),
                    relay::PAGE_METHOD,
                    json!({"internId":"intern","cursor":next}),
                ),
            )
            .await
            .unwrap();
        }
        assert!(pages > 4);
        assert_eq!(serde_json::from_slice::<Value>(&text).unwrap(), whole);
        // A small result needs no pages.
        let small = run_intern_call(
            &Answers(json!({"ok":true})),
            &call(
                "small",
                zuse_protocol::control::INTERN_FILES,
                json!({"internId":"intern"}),
            ),
        )
        .await
        .unwrap();
        assert_eq!(small.result, Some(json!({"ok":true})));
        assert!(small.page.is_none());
    }
}
