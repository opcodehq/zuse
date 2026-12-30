use super::*;
use crate::{Call, ToolOutput};

fn call(id: &str, input: Value) -> Message {
    Message {
        role: Role::Assistant,
        content: json!([
            {"type":"reasoning","text":"private","providerOptions":{"signature":"s"}},
            {"type":"text","text":"I will look."},
            {"type":"tool-call","toolCallId":id,"toolName":"edit","input":input},
        ])
        .into(),
        metadata: Default::default(),
    }
}
fn result(id: &str, output: ToolOutput) -> Message {
    let call = Call {
        id: id.into(),
        name: "edit".into(),
        input: Value::Null,
    };
    Message::tool(&call, &output)
}
fn all(history: &[Message]) -> Trim {
    Trim {
        outputs: history.len(),
        thinking: history.len(),
    }
}

#[test]
fn an_older_output_keeps_both_ends_and_says_how_to_read_the_rest() {
    let long = format!("first ü{}last error", "é".repeat(4_000));
    let history = [
        Message::text(Role::User, "Do it"),
        call("a", json!({"path":"a.rs","content":"x".repeat(5_000)})),
        result("a", long.clone().into()),
        call("b", json!({"path":"b.rs"})),
        result("b", "short".to_owned().into()),
    ];
    let sent = render(&history, None, all(&history));
    let text = sent[2].content[0]["output"]["value"].as_str().unwrap();
    assert!(text.starts_with("first ü") && text.ends_with("last error"));
    assert!(text.contains("read_tool_output with call_id=a"));
    assert!(text.len() < LIGHT_BYTES);
    // The large argument is gone and named; the small one is as it was.
    let input = &sent[1].content[1]["input"];
    assert_eq!(input["path"], "a.rs");
    assert!(input.get("content").is_none());
    assert_eq!(
        input["left_out_of_this_older_call"][0],
        "content (5002 bytes)"
    );
    // Words stay, and so does what is short. Only the thinking goes.
    assert_eq!(sent[1].plain(), "I will look.");
    assert_eq!(sent[3].content[1], history[3].content[2]);
    assert_eq!(*sent[4].content, *history[4].content);
    assert!(!serde_json::to_string(&sent).unwrap().contains("private"));
    // The conversation itself is untouched, and so is one nobody trims.
    let whole = render(&history, None, Trim::default());
    assert_eq!(
        serde_json::to_value(&whole).unwrap(),
        serde_json::to_value(&history).unwrap()
    );
    assert!(estimate_context(&history, None, all(&history)) < estimate(&whole) / 5);
}

#[test]
fn older_pictures_become_a_line() {
    let picture =
        json!({"type":"file","mediaType":"image/png","data":{"type":"data","data":"AAAA"}});
    let shot = serde_json::from_value(json!({"type":"content","value":[picture]})).unwrap();
    let mixed = json!({"type":"mixed","parts":[{"type":"text","text":"Page 1"}, picture]});
    let attached = |path: Value| Message {
        role: Role::User,
        content: json!([{"type":"image","image":"AAAA","mediaType":"image/png","path":path}])
            .into(),
        metadata: Default::default(),
    };
    let history = [
        attached(json!("/tmp/a.png")),
        attached(Value::Null),
        result("a", shot),
        result("b", serde_json::from_value(mixed).unwrap()),
    ];
    let sent = render(&history, None, all(&history));
    let first = sent[0].content[0]["text"].as_str().unwrap();
    assert!(first.contains("/tmp/a.png"));
    assert_eq!(*sent[1].content, *history[1].content, "nowhere to open it");
    assert_eq!(sent[2].content[0]["output"]["value"], PICTURE);
    let words = sent[3].content[0]["output"]["value"].as_str().unwrap();
    assert_eq!(words, format!("Page 1\n{PICTURE}"));
}

#[test]
fn the_newest_outputs_stay_whole_and_the_point_never_moves_back() {
    let mut history = vec![Message::text(Role::User, "Do it")];
    for i in 0..10 {
        history.push(call(&i.to_string(), json!({})));
        history.push(result(&i.to_string(), "y".repeat(15_000).into()));
    }
    history.push(Message::text(Role::Assistant, "Done"));
    let answered = history.len();
    history.push(Message::text(Role::User, "And now?"));
    let next = trim(&history, Trim::default());
    // Three outputs of about 5,000 tokens fit in what is kept, not four.
    assert_eq!(next.outputs, 1 + 2 * 7);
    assert_eq!(next.thinking, answered);
    let further = Trim {
        outputs: next.outputs + 2,
        thinking: next.thinking,
    };
    assert_eq!(trim(&history, further), further);
}
