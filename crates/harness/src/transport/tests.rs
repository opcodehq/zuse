use super::*;
use crate::{
    Message, ModelInput, RequestBudget, RequestPurpose, Role, ToolCategory, ToolDefinition, Tools,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};
#[test]
fn stream_error_classification_preserves_safe_codes_and_ignores_null() {
    for protocol in [
        Protocol::Responses,
        Protocol::Messages,
        Protocol::ChatCompletions,
        Protocol::GenerateContent,
    ] {
        stream::Assembly::new(std::time::Instant::now())
            .event(&input(), protocol, json!({"error":null}))
            .unwrap();
    }
    for (event, code, status) in [
        (
            json!({"type":"error","code":"server_error"}),
            "server_error",
            Some(503),
        ),
        (
            json!({"type":"error","error":{"type":"overloaded_error"}}),
            "overloaded_error",
            Some(503),
        ),
        (
            json!({"type":"response.failed","response":{"error":{"code":"server_error"}}}),
            "server_error",
            Some(503),
        ),
        (
            json!({"error":{"code":"rate_limit_exceeded"}}),
            "rate_limit_exceeded",
            Some(429),
        ),
        (
            json!({"error":{"code":"context_length_exceeded"}}),
            "context_length_exceeded",
            None,
        ),
        (
            json!({"error":{"type":"authentication_error"}}),
            "authentication_error",
            Some(401),
        ),
        (
            json!({"error":{"code":"private-token","message":"private prompt"}}),
            "provider_stream_error",
            None,
        ),
        (
            json!({"type":"error","error":null}),
            "provider_stream_error",
            None,
        ),
        (
            json!({"type":"response.incomplete"}),
            "response_incomplete",
            None,
        ),
    ] {
        let error = stream::Assembly::new(std::time::Instant::now())
            .event(&input(), Protocol::Responses, event)
            .unwrap_err();
        assert!(
            matches!(error, Error::Model { code: ref actual, status: actual_status } if actual == code && actual_status == status),
            "{error:?}"
        );
    }
}
struct Budget;
#[async_trait]
impl RequestBudget for Budget {
    async fn reserve(&self) -> Result<(), Error> {
        Ok(())
    }
}
fn input() -> ModelInput {
    ModelInput {
        root_id: "root".into(),
        agent_id: "root".into(),
        model: "fixture".into(),
        reasoning: None,
        messages: Arc::new(vec![
            Message::text(Role::System, "instructions"),
            Message::text(Role::User, "task"),
        ]),
        tools: Arc::new(Tools::from([(
            "edit".into(),
            ToolDefinition {
                description: "Edit".into(),
                parameters: json!({"type":"object"}),
                category: ToolCategory::Edit,
            },
        )])),
        purpose: RequestPurpose::Agent,
        retry_index: 0,
        cancel: CancellationToken::new(),
        text: Arc::new(|_| {}),
        thinking: Arc::new(|_| {}),
        busy: Arc::new(|| {}),
        budget: Arc::new(Budget),
        report: Arc::new(|_| {}),
    }
}
async fn fixture(
    protocol: Protocol,
    events: Vec<Value>,
    end: bool,
) -> (Credential, oneshot::Receiver<Value>) {
    authenticated_fixture(
        protocol,
        events,
        end,
        Authentication::ProtocolDefault,
        Vec::new(),
    )
    .await
}
async fn authenticated_fixture(
    protocol: Protocol,
    events: Vec<Value>,
    end: bool,
    authentication: Authentication,
    betas: Vec<String>,
) -> (Credential, oneshot::Receiver<Value>) {
    encoded_fixture(protocol, events, end, authentication, betas, false).await
}
async fn encoded_fixture(
    protocol: Protocol,
    events: Vec<Value>,
    end: bool,
    authentication: Authentication,
    betas: Vec<String>,
    gzip: bool,
) -> (Credential, oneshot::Receiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let (tx, rx) = oneshot::channel();
    let expected_betas = if authentication == Authentication::AnthropicOauth {
        let mut flags = vec!["claude-code-20250219", "oauth-2025-04-20"];
        for beta in &betas {
            if !flags.contains(&beta.as_str()) {
                flags.push(beta);
            }
        }
        flags.join(",")
    } else {
        betas.join(",")
    };
    let token = if authentication == Authentication::CodexOauth {
        use base64::Engine as _;
        format!("header.{}.signature", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&json!({"https://api.openai.com/auth":{"chatgpt_account_id":"workspace-fixture"}})).unwrap()))
    } else {
        "fixture-token".into()
    };
    let expected_token = token.to_ascii_lowercase();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 4096];
        let boundary = loop {
            let n = socket.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(i) = bytes.windows(4).position(|p| p == b"\r\n\r\n") {
                break i + 4;
            }
        };
        let headers = String::from_utf8(bytes[..boundary].to_vec()).unwrap();
        let lower = headers.to_ascii_lowercase();
        if gzip {
            assert!(
                lower
                    .lines()
                    .any(|line| line.starts_with("accept-encoding:") && line.contains("gzip"))
            );
        }
        if authentication != Authentication::ProtocolDefault
            || matches!(protocol, Protocol::Responses | Protocol::ChatCompletions)
        {
            assert!(lower.contains(&format!("authorization: bearer {expected_token}\r\n")));
            if authentication == Authentication::CodexOauth {
                assert!(lower.contains("chatgpt-account-id: workspace-fixture\r\n"));
                assert!(lower.contains("originator: zuse\r\n"));
            }
            assert!(!lower.contains("x-api-key:"));
            assert!(!lower.contains("x-goog-api-key:"));
        } else if protocol == Protocol::Messages {
            assert!(lower.contains("x-api-key: fixture-token\r\n"));
            assert!(!lower.contains("authorization:"));
        } else {
            assert!(lower.contains("x-goog-api-key: fixture-token\r\n"));
        }
        if !expected_betas.is_empty() {
            assert!(lower.contains(&format!("anthropic-beta: {expected_betas}\r\n")));
        }
        if authentication == Authentication::GrokOauth {
            assert!(lower.contains("x-xai-token-auth: xai-grok-cli\r\n"));
            assert!(lower.contains("x-grok-model-override: fixture\r\n"));
            // Without it the Grok login endpoint answers 426.
            assert!(lower.contains(&format!(
                "x-grok-client-version: {GROK_CLIENT_VERSION_FALLBACK}\r\n"
            )));
        } else {
            assert!(!lower.contains("x-grok-client-version:"));
        }
        let length = headers
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|s| s.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        while bytes.len() - boundary < length {
            let n = socket.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&chunk[..n]);
        }
        tx.send(serde_json::from_slice(&bytes[boundary..boundary + length]).unwrap())
            .unwrap();
        let hold = events.iter().any(|e| e["fixtureHold"] == true);
        let mut body = events
            .iter()
            .filter(|e| e["fixtureHold"] != true)
            .map(|e| format!("data: {e}\r\n\r\n"))
            .collect::<String>();
        if end {
            body.push_str("data: [DONE]\r\n\r\n");
        }
        let encoded = if gzip {
            use std::io::Write;
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(body.as_bytes()).unwrap();
            if hold {
                // Deliver a real incremental gzip stream without EOF/trailer.
                // First text and cancellation must work before it finishes.
                encoder.flush().unwrap();
                encoder.get_ref().clone()
            } else {
                encoder.finish().unwrap()
            }
        } else {
            body.as_bytes().to_vec()
        };
        if gzip && body.len() > 1024 {
            assert!(encoded.len() < body.len() / 2);
        }
        let encoding = if gzip {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        };
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{encoding}Content-Length: {}\r\nConnection: close\r\n\r\n",encoded.len()+usize::from(hold)).as_bytes()).await.unwrap();
        // Fragment inside compressed blocks, JSON, delimiters and UTF-8.
        for part in encoded.chunks(7) {
            if socket.write_all(part).await.is_err() {
                break;
            }
        }
        if hold {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                socket.read(&mut [0u8; 1]),
            )
            .await;
        }
    });
    (
        Credential {
            connection_id: "account".into(),
            access_token: token,
            authorization_generation: 0,
            route: Route {
                endpoint,
                protocol,
                subscription: matches!(
                    authentication,
                    Authentication::CodexOauth | Authentication::GrokOauth
                ),
                authentication,
                betas,
                capabilities: Capabilities {
                    images: true,
                    tools: true,
                    reasoning: true,
                    prompt_cache: true,
                },
                max_output_tokens: 4096,
                allowed_reasoning: None,
                tool_namespace: None,
                include_encrypted_reasoning: false,
                websocket: false,
                client_version: None,
            },
        },
        rx,
    )
}
#[tokio::test]
async fn responses_streams_text_tools_usage_and_preserves_same_account_reasoning() {
    let events = vec![
        json!({"type":"response.output_text.delta","delta":"héllo"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"héllo"}]}}),
        json!({"type":"response.output_item.done","output_index":1,"item":{"type":"reasoning","id":"r1","encrypted_content":"private"}}),
        json!({"type":"response.output_item.done","output_index":2,"item":{"type":"function_call","call_id":"call1","name":"edit","arguments":"{\"path\":\"a\"}"}}),
        json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":100,"output_tokens":10,"input_tokens_details":{"cached_tokens":80},"output_tokens_details":{"reasoning_tokens":4}}}}),
    ];
    let (c, body) = fixture(Protocol::Responses, events, false).await;
    let transport = NativeTransport::new().unwrap();
    let route = c.route.clone();
    let mut request = input();
    let output = transport.request(request.clone(), c).await.unwrap();
    assert_eq!(output.text, "héllo");
    assert_eq!(output.calls[0].input, json!({"path":"a"}));
    assert_eq!(output.usage.cached_tokens, Some(80));
    assert_eq!(output.usage.uncached_input_tokens, Some(20));
    assert_eq!(output.usage.reasoning_tokens, Some(4));
    assert!(output.usage.request_id.is_some());
    let body = body.await.unwrap();
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert!(body["reasoning"]["summary"].is_null());
    let key = body["prompt_cache_key"].clone();
    Arc::make_mut(&mut request.messages).extend(output.messages);
    let c = Credential {
        connection_id: "account".into(),
        access_token: "unused".into(),
        authorization_generation: 0,
        route,
    };
    let resumed = request::body(&request, &c).unwrap();
    assert_eq!(resumed["prompt_cache_key"], key);
    assert!(
        resumed["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["encrypted_content"] == "private")
    );
    let subscription = Credential {
        connection_id: "account".into(),
        access_token: "unused".into(),
        authorization_generation: 0,
        route: Route::subscription("chatgpt").unwrap(),
    };
    let subscription_body = request::body(&input(), &subscription).unwrap();
    assert_eq!(subscription_body["tools"][0]["type"], "namespace");
    assert!(subscription_body.get("max_output_tokens").is_none());
    let c = Credential {
        connection_id: "other".into(),
        access_token: "unused".into(),
        authorization_generation: 0,
        route: c.route,
    };
    let switched = request::body(&request, &c).unwrap();
    assert!(!switched.to_string().contains("private"));
}
#[tokio::test]
async fn messages_streams_tool_arguments_signatures_and_disjoint_cache_counters() {
    let events = vec![
        json!({"type":"message_start","message":{"id":"m1","usage":{"input_tokens":7,"cache_read_input_tokens":80,"cache_creation_input_tokens":13}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"thought"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed"}}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"c1","name":"edit","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"a\"}"}}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":5,"output_tokens_details":{"thinking_tokens":2}}}),
        json!({"type":"message_stop"}),
    ];
    let (c, body) = fixture(Protocol::Messages, events, false).await;
    let output = NativeTransport::new()
        .unwrap()
        .request(input(), c)
        .await
        .unwrap();
    assert_eq!(output.calls[0].input, json!({"path":"a"}));
    assert_eq!(output.usage.input_tokens, 100);
    assert_eq!(output.usage.uncached_input_tokens, Some(7));
    assert_eq!(output.usage.cache_write_tokens, Some(13));
    assert_eq!(output.usage.reasoning_tokens, Some(2));
    assert_eq!(output.usage.output_tokens, 5);
    assert!(output.messages[0].content.to_string().contains("signed"));
    let body = body.await.unwrap();
    assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
}
#[tokio::test]
async fn incomplete_streams_and_capability_mismatches_fail_closed() {
    let (c, body) = fixture(
        Protocol::Responses,
        vec![json!({"type":"response.output_text.delta","delta":"partial"})],
        false,
    )
    .await;
    assert!(
        NativeTransport::new()
            .unwrap()
            .request(input(), c)
            .await
            .is_err()
    );
    body.await.unwrap();
    let mut c = Credential {
        connection_id: "account".into(),
        access_token: "unused".into(),
        authorization_generation: 0,
        route: Route::subscription("chatgpt").unwrap(),
    };
    c.route.capabilities.reasoning = false;
    let mut request = input();
    request.reasoning = Some("high".into());
    assert!(request::body(&request, &c).is_err());
    let mut decoder = stream::Sse::default();
    assert!(decoder.push(&vec![b'a'; stream::FRAME_LIMIT + 1]).is_err());
    let t = NativeTransport::new().unwrap();
    t.close().await;
    assert!(matches!(
        t.request(request, c).await,
        Err(Error::Interrupted)
    ));
}

/// The standing instructions go with every request, whatever the protocol.
#[test]
fn every_protocol_sends_the_standing_instructions() {
    let mut request = input();
    let rule = Message::text(Role::System, "the standing rule");
    Arc::make_mut(&mut request.messages)[0] = rule;
    for protocol in [
        Protocol::Responses,
        Protocol::Messages,
        Protocol::ChatCompletions,
        Protocol::GenerateContent,
    ] {
        let mut route = Route::subscription("chatgpt").unwrap();
        route.protocol = protocol;
        let credential = Credential {
            connection_id: "account".into(),
            access_token: "unused".into(),
            authorization_generation: 0,
            route,
        };
        let body = request::body(&request, &credential).unwrap().to_string();
        assert_eq!(body.matches("the standing rule").count(), 1, "{body}");
    }
}

/// SILENT-15: a response that ends properly without text or a call is no
/// error, on any protocol. It is counted, and leaves no message a provider
/// could refuse later. One that breaks its own promise of a call, or never
/// ends, still fails.
#[tokio::test]
async fn a_finished_response_without_words_is_no_failure_and_leaves_no_message() {
    let responses = |output: Value| {
        vec![
            json!({"type":"response.completed","response":{"status":"completed","output":output,"usage":{"input_tokens":30,"output_tokens":2}}}),
        ]
    };
    let messages = |blocks: Vec<Value>, stop: &str| {
        let mut events =
            vec![json!({"type":"message_start","message":{"usage":{"input_tokens":30}}})];
        for (index, block) in blocks.into_iter().enumerate() {
            events.push(json!({"type":"content_block_start","index":index,"content_block":block}));
        }
        events.push(json!({"type":"message_delta","delta":{"stop_reason":stop},"usage":{"output_tokens":2}}));
        events.push(json!({"type":"message_stop"}));
        events
    };
    let generated = |parts: Value| {
        vec![
            json!({"candidates":[{"content":{"parts":parts},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":30,"candidatesTokenCount":2}}),
        ]
    };
    let chat = |delta: Value, reason: &str| {
        vec![
            json!({"choices":[{"delta":delta}]}),
            json!({"choices":[{"delta":{},"finish_reason":reason}],"usage":{"prompt_tokens":30,"completion_tokens":2}}),
        ]
    };
    let blank = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":" \n"}]});
    let reasoning = json!({"type":"reasoning","id":"r1","encrypted_content":"private"});
    let thinking = json!({"type":"thinking","thinking":"private","signature":"signed"});
    let cases = [
        (Protocol::Responses, responses(json!([]))),
        (Protocol::Responses, responses(json!([reasoning]))),
        (Protocol::Responses, responses(json!([blank]))),
        (Protocol::Messages, messages(vec![], "end_turn")),
        (Protocol::Messages, messages(vec![thinking], "end_turn")),
        (
            Protocol::Messages,
            messages(vec![json!({"type":"text","text":""})], "end_turn"),
        ),
        (Protocol::GenerateContent, generated(json!([]))),
        (Protocol::GenerateContent, generated(json!([{"text":""}]))),
        (
            Protocol::GenerateContent,
            generated(json!([{"text":"private","thought":true}])),
        ),
        (Protocol::ChatCompletions, chat(json!({}), "stop")),
        (
            Protocol::ChatCompletions,
            chat(
                json!({"content":" \n","reasoning_content":"private"}),
                "stop",
            ),
        ),
    ];
    let send = async |protocol, events: Vec<Value>, request: ModelInput| {
        let (credential, body) =
            fixture(protocol, events, protocol == Protocol::ChatCompletions).await;
        let output = NativeTransport::new()
            .unwrap()
            .request(request, credential)
            .await;
        (output, body.await.unwrap())
    };
    for (protocol, events) in cases {
        let case = format!("{protocol:?} {events:?}");
        let (output, _) = send(protocol, events.clone(), input()).await;
        let output = output.unwrap_or_else(|error| panic!("{case}: {error:?}"));
        assert!(output.messages.is_empty(), "{case}");
        assert!(output.calls.is_empty() && output.text.is_empty(), "{case}");
        assert_eq!(output.usage.input_tokens, 30, "{case}");
        assert_eq!(output.usage.output_tokens, 2, "{case}");
        let mut next = input();
        Arc::make_mut(&mut next.messages).extend(output.messages);
        let (_, body) = send(protocol, events, next).await;
        let body = body.to_string();
        for trace in ["private", "\"role\":\"assistant\"", "\"role\":\"model\""] {
            assert!(!body.contains(trace), "{case}: {body}");
        }
    }
    for (protocol, events, reason) in [
        (
            Protocol::Messages,
            messages(vec![], "tool_use"),
            "empty_model_response",
        ),
        (
            Protocol::ChatCompletions,
            chat(json!({}), "tool_calls"),
            "empty_model_response",
        ),
        (Protocol::Responses, vec![], "stream_incomplete"),
        (Protocol::Messages, vec![], "stream_incomplete"),
        (Protocol::GenerateContent, vec![], "stream_incomplete"),
    ] {
        let (output, _) = send(protocol, events, input()).await;
        assert!(
            matches!(&output, Err(Error::Model { code, .. }) if code == reason),
            "{protocol:?}: {output:?}"
        );
    }
}

#[tokio::test]
async fn physical_request_metering_and_partial_usage_survive_errors() {
    let directory = tempfile::tempdir().unwrap();
    let ledger =
        crate::evaluation::RequestLedger::new(directory.path().join("requests"), 1).unwrap();
    let attempts = Arc::new(std::sync::Mutex::new(Vec::new()));
    let reports = attempts.clone();
    let transport = NativeTransport::new()
        .unwrap()
        .with_budget(Arc::new(ledger))
        .with_observer(Arc::new(move |attempt| {
            reports.lock().unwrap().push(attempt)
        }));
    let (credential,body)=fixture(Protocol::Messages,vec![json!({"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":20}}}),json!({"type":"error","error":{"type":"overloaded_error"}})],false).await;
    assert!(transport.request(input(), credential).await.is_err());
    body.await.unwrap();
    let credential = Credential {
        connection_id: "account".into(),
        access_token: "unused".into(),
        authorization_generation: 0,
        route: Route::subscription("chatgpt").unwrap(),
    };
    assert!(
        matches!(transport.request(input(),credential).await,Err(Error::Model{code,..})if code=="evaluation_budget_exhausted")
    );
    let reports = attempts.lock().unwrap();
    assert_eq!(reports.len(), 2);
    assert!(reports[0].dispatched);
    assert_eq!(reports[0].usage.as_ref().unwrap().cached_tokens, Some(20));
    assert_eq!(reports[0].usage.as_ref().unwrap().input_tokens, 30);
    assert!(!reports[1].dispatched);
    assert_eq!(
        reports[1].error_code.as_deref(),
        Some("evaluation_budget_exhausted")
    );
}
#[test]
fn subscription_oauth_requires_its_exact_protocol_and_preserves_attribution_without_system_text() {
    let mut route = Route::subscription("chatgpt").unwrap();
    route.authentication = Authentication::AnthropicOauth;
    assert!(route.validate_authentication().is_err());
    route.protocol = Protocol::Messages;
    route.subscription = false;
    assert!(route.validate_authentication().is_err());
    route.subscription = true;
    assert!(route.validate_authentication().is_ok());
    let mut request = input();
    Arc::make_mut(&mut request.messages).retain(|m| m.role != Role::System);
    let credential = Credential {
        connection_id: "fixture".into(),
        access_token: "unused".into(),
        authorization_generation: 0,
        route,
    };
    let fingerprint = request::fingerprint(&request, &credential);
    let body = request::body(&request, &credential).unwrap();
    assert_eq!(body["system"].as_array().unwrap().len(), 1);
    assert!(
        body["system"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("x-anthropic-billing-header:")
    );
    Arc::make_mut(&mut request.messages).push(Message::text(Role::User, "next turn"));
    assert_eq!(request::fingerprint(&request, &credential), fingerprint);
}

#[test]
fn sse_line_endings_are_independent_of_chunk_boundaries() {
    for ending in ["\n\n", "\r\n\r\n", "\r\r", "\n\r\n", "\r\n\n"] {
        let wire = format!("data: {{\"type\":\"response.completed\"}}{ending}");
        for size in 1..=wire.len() {
            let mut decoder = stream::Sse::default();
            let frames: Vec<_> = wire
                .as_bytes()
                .chunks(size)
                .flat_map(|c| decoder.push(c).unwrap())
                .collect();
            assert_eq!(frames, vec![b"{\"type\":\"response.completed\"}".to_vec()]);
            assert!(decoder.complete());
        }
    }
}

#[tokio::test]
async fn completed_response_does_not_wait_for_transport_eof() {
    let events = vec![
        json!({"type":"response.output_text.delta","delta":"done"}),
        json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}]}}),
        json!({"fixtureHold":true}),
    ];
    let (credential, body) = fixture(Protocol::Responses, events, false).await;
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        NativeTransport::new().unwrap().request(input(), credential),
    )
    .await
    .expect("completion must not wait for EOF")
    .unwrap();
    assert_eq!(output.text, "done");
    body.await.unwrap();
}

#[tokio::test]
async fn generated_content_preserves_usage_trailer_and_finishes_held_connections() {
    for trailer in [false, true] {
        let mut events = vec![
            json!({"candidates":[{"content":{"parts":[{"text":"done"}]},"finishReason":"STOP"}]}),
        ];
        if trailer {
            events.push(json!({"usageMetadata":{"promptTokenCount":17,"candidatesTokenCount":9}}));
        }
        events.push(json!({"fixtureHold":true}));
        let (credential, body) = fixture(Protocol::GenerateContent, events, false).await;
        let attempts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let reports = attempts.clone();
        let transport = NativeTransport::new()
            .unwrap()
            .with_observer(Arc::new(move |attempt| {
                reports.lock().unwrap().push(attempt);
            }));
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            transport.request(input(), credential),
        )
        .await
        .expect("completion must not wait for EOF")
        .unwrap();
        body.await.unwrap();
        assert_eq!(output.text, "done");
        if trailer {
            assert_eq!(output.usage.input_tokens, 17);
            assert_eq!(output.usage.output_tokens, 9);
            let attempts = attempts.lock().unwrap();
            let usage = attempts[0].usage.as_ref().unwrap();
            assert_eq!(usage.input_tokens, 17);
            assert_eq!(usage.output_tokens, 9);
        }
    }
}

#[test]
fn grok_client_version_is_the_installed_cli_or_the_pinned_fallback() {
    let route = |version: Option<&str>| Route {
        client_version: version.map(str::to_owned),
        ..Route::subscription("supergrok").unwrap()
    };
    assert_eq!(route(Some("1.0.71")).grok_client_version(), "1.0.71");
    assert_eq!(
        route(Some("1.1.0-beta.2+abc")).grok_client_version(),
        "1.1.0-beta.2+abc"
    );
    for unusable in [
        None,
        Some(""),
        Some("grok 1.0.70"),
        Some("1.0.70\r\nx: y"),
        Some("v1.0.70"),
    ] {
        assert_eq!(
            route(unusable).grok_client_version(),
            GROK_CLIENT_VERSION_FALLBACK,
            "{unusable:?}"
        );
    }
    // The endpoint accepts 1.0.13 or later.
    let fallback: Vec<u32> = GROK_CLIENT_VERSION_FALLBACK
        .split('.')
        .map(|part| part.parse().unwrap())
        .collect();
    assert!(fallback >= vec![1, 0, 13]);
}

#[tokio::test]
async fn responses_websocket_reuses_connection_and_sends_incremental_previous_response_id() {
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_requests = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let accepted_connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen_clone = seen_requests.clone();
    let acc_clone = accepted_connections.clone();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        acc_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

        // Turn 1: full request -> returns function_call with response id "resp_1"
        let msg1 = ws.next().await.unwrap().unwrap();
        let req1: Value = serde_json::from_str(msg1.to_text().unwrap()).unwrap();
        seen_clone.lock().unwrap().push(req1);
        for ev in [
            json!({"type":"response.created","response":{"id":"resp_1"}}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"c1","name":"read_file","arguments":"{\"path\":\"a.txt\"}"}}),
            json!({"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[{"type":"function_call","call_id":"c1","name":"read_file","arguments":"{\"path\":\"a.txt\"}"}],"usage":{"input_tokens":10,"output_tokens":5}}}),
        ] {
            ws.send(WsMessage::Text(ev.to_string())).await.unwrap();
        }

        // Turn 2 on SAME socket: should carry previous_response_id="resp_1" and only the tool output!
        let msg2 = ws.next().await.unwrap().unwrap();
        let req2: Value = serde_json::from_str(msg2.to_text().unwrap()).unwrap();
        seen_clone.lock().unwrap().push(req2);
        for ev in [
            json!({"type":"response.created","response":{"id":"resp_2"}}),
            json!({"type":"response.output_text.delta","delta":"all done"}),
            json!({"type":"response.completed","response":{"id":"resp_2","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"all done"}]}],"usage":{"input_tokens":12,"output_tokens":3}}}),
        ] {
            ws.send(WsMessage::Text(ev.to_string())).await.unwrap();
        }
    });

    let transport = NativeTransport::new().unwrap();
    let make_cred = || Credential {
        connection_id: "conn-ws".into(),
        access_token: "token".into(),
        authorization_generation: 1,
        route: Route {
            endpoint: format!("http://{addr}/v1/responses"),
            protocol: Protocol::Responses,
            subscription: false,
            authentication: Authentication::ProtocolDefault,
            betas: vec![],
            capabilities: Capabilities {
                images: true,
                tools: true,
                reasoning: false,
                prompt_cache: true,
            },
            max_output_tokens: 1024,
            allowed_reasoning: None,
            tool_namespace: None,
            include_encrypted_reasoning: false,
            websocket: true,
            client_version: None,
        },
    };

    let mut turn1 = input();
    let mut tools = Tools::new();
    tools.insert(
        "read_file".into(),
        ToolDefinition {
            description: "Read file".into(),
            parameters: json!({"type":"object","properties":{"path":{"type":"string"}}}),
            category: ToolCategory::Read,
        },
    );
    turn1.tools = Arc::new(tools);
    let out1 = transport.request(turn1.clone(), make_cred()).await.unwrap();
    assert_eq!(out1.calls.len(), 1);

    // Append assistant turn 1 output + tool result for turn 2.
    let mut msgs = (*turn1.messages).clone();
    msgs.extend(out1.messages);
    msgs.push(Message::tool(
        &out1.calls[0],
        &crate::ToolOutput::Text("file contents".into()),
    ));
    turn1.messages = Arc::new(msgs);

    let out2 = transport.request(turn1, make_cred()).await.unwrap();
    assert_eq!(out2.text, "all done");

    server.await.unwrap();
    transport.close().await;

    assert_eq!(
        accepted_connections.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "Turn 2 must reuse the persistent WebSocket connection"
    );
    let reqs = seen_requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["type"], "response.create");
    assert!(reqs[0].get("previous_response_id").is_none());
    assert_eq!(reqs[1]["type"], "response.create");
    assert_eq!(reqs[1]["previous_response_id"], "resp_1");
    assert_eq!(
        reqs[1]["input"].as_array().unwrap().len(),
        1,
        "Incremental WS turn should send only the new function_call_output item"
    );
    assert_eq!(reqs[1]["input"][0]["type"], "function_call_output");
}

#[tokio::test]
async fn responses_websocket_falls_back_to_http_sse_when_upgrade_is_rejected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        // Connection 1: reject WebSocket upgrade.
        let (mut ws_attempt, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = ws_attempt.read(&mut buf).await;
        ws_attempt
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        drop(ws_attempt);

        // Connection 2: serve HTTP POST SSE fallback.
        let (mut http_conn, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 4096];
        let _ = http_conn.read(&mut req_buf).await;
        let events = [
            json!({"type":"response.created","response":{"id":"resp_http"}}),
            json!({"type":"response.output_text.delta","delta":"via http"}),
            json!({"type":"response.completed","response":{"id":"resp_http","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"via http"}]}],"usage":{"input_tokens":5,"output_tokens":2}}}),
        ];
        let mut sse = String::new();
        for ev in events {
            sse.push_str(&format!("data: {ev}\n\n"));
        }
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sse.len(),
            sse
        );
        http_conn.write_all(resp.as_bytes()).await.unwrap();
    });

    let credential = Credential {
        connection_id: "conn-fallback".into(),
        access_token: "token".into(),
        authorization_generation: 1,
        route: Route {
            endpoint: format!("http://{addr}/v1/responses"),
            protocol: Protocol::Responses,
            subscription: false,
            authentication: Authentication::ProtocolDefault,
            betas: vec![],
            capabilities: Capabilities {
                images: true,
                tools: true,
                reasoning: false,
                prompt_cache: true,
            },
            max_output_tokens: 1024,
            allowed_reasoning: None,
            tool_namespace: None,
            include_encrypted_reasoning: false,
            websocket: true,
            client_version: None,
        },
    };
    let transport = NativeTransport::new().unwrap();
    let out = transport.request(input(), credential).await.unwrap();
    assert_eq!(out.text, "via http");
    server.await.unwrap();
    transport.close().await;
}
/// ZUSE-303: an image in the history of a route that cannot view images
/// failed the image turn and every later turn (`unsupported_images`). Each
/// image now reaches the model as a short note, in every protocol.
#[test]
fn images_reach_a_route_without_vision_as_a_note_not_a_failure() {
    let image = |path: Option<&str>| {
        let mut part = json!({"type":"image","image":"aW1hZ2U=","mediaType":"image/png"});
        if let Some(path) = path {
            part["path"] = json!(path);
        }
        part
    };
    let user = |parts: Vec<Value>| Message {
        role: Role::User,
        content: Value::Array(parts).into(),
        metadata: Default::default(),
    };
    let mut request = input();
    request.messages = Arc::new(vec![
        Message::text(Role::System, "instructions"),
        // The earlier image turn, still in the durable history.
        user(vec![
            json!({"type":"text","text":"What is in this?"}),
            image(Some("/uploads/Image_1.png")),
        ]),
        Message {
            role: Role::Assistant,
            content: json!([{"type":"tool-call","toolCallId":"call_1","toolName":"read_image","input":{"path":"/uploads/b.png"}}]).into(),
            metadata: Default::default(),
        },
        Message {
            role: Role::Tool,
            content: json!([{"type":"tool-result","toolCallId":"call_1","toolName":"read_image","output":{"type":"content","value":[{"type":"text","text":"Read /uploads/b.png"},{"type":"image","data":{"type":"data","data":"aW1hZ2U="},"mediaType":"image/png"}]}}]).into(),
            metadata: Default::default(),
        },
        // The next turn: text only.
        user(vec![json!({"type":"text","text":"And now?"}), image(None)]),
    ]);
    for protocol in [
        Protocol::Responses,
        Protocol::Messages,
        Protocol::ChatCompletions,
        Protocol::GenerateContent,
    ] {
        let mut route = Route::subscription("chatgpt").unwrap();
        route.protocol = protocol;
        route.capabilities.images = false;
        let credential = Credential {
            connection_id: "account".into(),
            access_token: "unused".into(),
            authorization_generation: 0,
            route,
        };
        let body = request::body(&request, &credential).expect("no unsupported_images");
        let wire = body.to_string();
        assert!(!wire.contains("aW1hZ2U="), "{protocol:?}: image bytes sent");
        assert!(!wire.contains("input_image") && !wire.contains("\"base64\""));
        assert!(wire.contains(
            "[Image not shown: fixture can't view images. Saved at /uploads/Image_1.png. Tell the user you couldn't see it.]"
        ));
        assert!(wire.contains("Read /uploads/b.png"), "tool text kept");
        assert_eq!(wire.matches("Image not shown").count(), 3, "{protocol:?}");
    }
    // A route that views images still receives them.
    let credential = Credential {
        connection_id: "account".into(),
        access_token: "unused".into(),
        authorization_generation: 0,
        route: Route::subscription("chatgpt").unwrap(),
    };
    assert!(credential.route.capabilities.images);
    let wire = request::body(&request, &credential).unwrap().to_string();
    assert!(wire.contains("data:image/png;base64,aW1hZ2U="));
    assert!(!wire.contains("Image not shown"));
}

/// The history repeats every picture. The credits server refuses a request over
/// its limit, so a few photos would fail every later message of the chat.
#[test]
fn a_credit_request_carries_only_the_newest_pictures_that_fit() {
    let data = |mark: &str| mark.repeat(2 * 1024 * 1024 / mark.len());
    let photo = |mark: &str| {
        Message {
        role: Role::User,
        content: json!([
            {"type":"text","text":format!("photo {mark}")},
            {"type":"image","image":data(mark),"mediaType":"image/jpeg","path":format!("/uploads/{mark}.jpg")}
        ])
        .into(),
        metadata: Default::default(),
    }
    };
    let opened = |mark: &str| {
        [
            Message {
                role: Role::Assistant,
                content: json!([{"type":"tool-call","toolCallId":mark,"toolName":"read_image","input":{}}]).into(),
                metadata: Default::default(),
            },
            Message {
                role: Role::Tool,
                content: json!([{"type":"tool-result","toolCallId":mark,"toolName":"read_image","output":{"type":"content","value":[{"type":"file","data":{"type":"data","data":data(mark)},"mediaType":"image/jpeg"}]}}]).into(),
                metadata: Default::default(),
            },
        ]
    };
    let wire = |messages: Vec<Message>, authentication| {
        let mut request = input();
        request.messages = Arc::new(messages);
        let mut route = Route::subscription("chatgpt").unwrap();
        route.authentication = authentication;
        let credential = Credential {
            connection_id: "account".into(),
            access_token: "unused".into(),
            authorization_generation: 0,
            route,
        };
        request::body(&request, &credential).unwrap().to_string()
    };
    let own = Route::subscription("chatgpt").unwrap().authentication;
    let mut history = vec![photo("AAAA"), photo("BBBB")];
    history.extend(opened("CCCC"));
    history.push(photo("DDDD"));

    let sent = wire(history.clone(), Authentication::ManagedInference);
    let has = |mark: &str| sent.contains(&mark.repeat(8));
    assert_eq!(
        ["AAAA", "BBBB", "CCCC", "DDDD"].map(has),
        [false, false, true, true]
    );
    assert!(sent.len() < 6 * 1024 * 1024, "{}", sent.len());
    assert!(sent.contains("photo AAAA"), "the words stay");
    assert!(sent.contains("Saved at /uploads/AAAA.jpg."));
    assert_eq!(sent.matches("Picture left out").count(), 2);

    // All of them fit, or the request goes to the person's own account.
    let few = wire(history[4..].to_vec(), Authentication::ManagedInference);
    assert!(!few.contains("Picture left out"));
    assert!(!wire(history, own).contains("Picture left out"));
}

/// The note of a stopped turn keeps its place, behind the results of the calls
/// and before the next message, and leaves the standing instructions alone.
#[test]
fn the_note_of_a_stopped_turn_keeps_its_place_in_every_protocol() {
    let mut stopped = input();
    let said = |role, part| Message {
        role,
        content: json!([part]).into(),
        metadata: Default::default(),
    };
    Arc::make_mut(&mut stopped.messages).extend([
        said(
            Role::Assistant,
            json!({"type":"tool-call","toolCallId":"call_1","toolName":"edit","input":{}}),
        ),
        said(
            Role::Tool,
            json!({"type":"tool-result","toolCallId":"call_1","toolName":"edit","output":{"type":"text","value":"the result"}}),
        ),
    ]);
    let before = stopped.messages.clone();
    Arc::make_mut(&mut stopped.messages).extend([
        Message::cut("half an ans"),
        Message::called_off(),
        Message::text(Role::User, "the next"),
    ]);
    let note = Message::called_off().plain();
    for (protocol, history, roles) in [
        (Protocol::Responses, "input", "user - - assistant user user"),
        (
            Protocol::Messages,
            "messages",
            "user assistant user assistant user",
        ),
        (
            Protocol::GenerateContent,
            "contents",
            "user model user model user user",
        ),
        (
            Protocol::ChatCompletions,
            "messages",
            "system user assistant tool assistant user user",
        ),
    ] {
        let mut route = Route::subscription("chatgpt").unwrap();
        route.protocol = protocol;
        let credential = Credential {
            connection_id: "account".into(),
            access_token: "unused".into(),
            authorization_generation: 0,
            route,
        };
        let body = request::body(&stopped, &credential).unwrap();
        let sent = body[history].as_array().unwrap();
        let sent_roles = sent.iter().map(|m| m["role"].as_str().unwrap_or("-"));
        assert_eq!(
            sent_roles.collect::<Vec<_>>().join(" "),
            roles,
            "{protocol:?}"
        );
        for mark in ["zuseStopped", "zuseCut"] {
            assert!(!body.to_string().contains(mark), "{protocol:?}");
        }
        let wire = body[history].to_string();
        let place = |text: &str| wire.find(text).expect(text);
        assert!(place("the result") < place("half an ans"), "{protocol:?}");
        assert!(place("half an ans") < place(&note), "{protocol:?}");
        assert!(place(&note) < place("the next"), "{protocol:?}");
        let earlier = ModelInput {
            messages: before.clone(),
            ..stopped.clone()
        };
        assert_eq!(
            request::fingerprint(&earlier, &credential),
            request::fingerprint(&stopped, &credential)
        );
    }
}

#[test]
fn an_attempt_says_until_when_its_conversation_is_cached() {
    let minutes = |protocol, model: &str| {
        let mut route = Route::subscription("chatgpt").unwrap();
        route.protocol = protocol;
        diagnostics::keeps(&route, model).map(|keeps| keeps.as_secs() / 60)
    };
    for (protocol, model, kept) in [
        (Protocol::Messages, "claude-opus-5-6", Some(5)),
        (Protocol::Responses, "claude-sonnet-5.6", Some(5)),
        (Protocol::Responses, "openai/gpt-6-luna", Some(30)),
        (Protocol::Responses, "gpt-5.5", None),
        (Protocol::Responses, "qwen4-35b-a3b", None),
        (Protocol::ChatCompletions, "gpt-6-luna", None),
    ] {
        assert_eq!(minutes(protocol, model), kept, "{model}");
    }
}

#[tokio::test]
async fn only_a_conversation_that_was_kept_has_a_time() {
    for (details, error, kept) in [
        (json!({"cached_tokens":80}), false, true),
        (json!({"cache_write_tokens":80}), false, true),
        (json!({"cached_tokens":0}), false, false),
        (json!({"cached_tokens":80}), true, false),
    ] {
        let status = if error { "failed" } else { "completed" };
        let answer = json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hi"}]}});
        let ended = json!({"type":format!("response.{status}"),"response":{"status":status,"usage":{"input_tokens":100,"output_tokens":10,"input_tokens_details":details}}});
        let (credential, _body) = fixture(Protocol::Responses, vec![answer, ended], false).await;
        let reports = Arc::new(std::sync::Mutex::new(vec![]));
        let seen = reports.clone();
        let mut request = input();
        request.model = "gpt-6-luna".into();
        request.report = Arc::new(move |attempt| seen.lock().unwrap().push(attempt));
        let before = std::time::SystemTime::now();
        let result = NativeTransport::new()
            .unwrap()
            .request(request, credential)
            .await;
        assert_eq!(result.is_err(), error, "{details}");
        let reports = reports.lock().unwrap();
        let until = reports.last().unwrap().cached_until;
        assert_eq!(until.is_some(), kept, "{details} {error}");
        if let Some(until) = until {
            let asked = before
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            assert!((0..60_000).contains(&(until - asked - 30 * 60_000)));
        }
    }
}

/// GPT-6.2 and later read `instructions` after the conversation, where no
/// cached text can cover them.
#[test]
fn instructions_stand_where_the_model_can_read_them_from_the_cache() {
    let wire = |model: &str, subscription| {
        let mut request = input();
        request.model = model.into();
        request.messages = Arc::new(vec![
            Message::text(Role::System, "Be kind"),
            Message::text(Role::User, "Hello"),
        ]);
        let mut route = Route::subscription("chatgpt").unwrap();
        route.subscription = subscription;
        let credential = Credential {
            connection_id: "account".into(),
            access_token: "unused".into(),
            authorization_generation: 0,
            route,
        };
        request::body(&request, &credential).unwrap()
    };
    let new = wire("gpt-6.2-sol", false);
    assert!(new.get("instructions").is_none());
    assert_eq!(
        new["input"][0],
        json!({"role":"developer","content":[{"type":"input_text","text":"Be kind"}]})
    );
    assert_eq!(new["input"].as_array().unwrap().len(), 2);
    for unchanged in [wire("gpt-6-luna", false), wire("gpt-6.2-sol", true)] {
        assert_eq!(unchanged["instructions"], "Be kind");
        assert_eq!(unchanged["input"].as_array().unwrap().len(), 1);
    }
}
