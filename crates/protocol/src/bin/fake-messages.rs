//! A fake of the three message routes, for the sender suite
//! (`fixtures/messages/sender-suite/README.md`). It keeps messages the way
//! the contract says a server does and misbehaves only as scripted.
//!
//! ```text
//! fake-messages [--port N]        prints "listening http://127.0.0.1:<port>"
//! POST /__fake/script  {"rules":[Rule]}   replace the script
//! POST /__fake/advance {"workspace","session","messageId","state"}
//! POST /__fake/reset
//! GET  /__fake/log                        what was asked, accepted, uploaded
//! PUT  /uploads/{name}                    stands in for a file upload
//! ```
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use zuse_protocol::messages_fake::Fake;
#[cfg(test)]
use {
    serde_json::{Value, json},
    zuse_protocol::messages_fake::Rule,
};

// ---------------------------------------------------------------- http

fn serve(stream: TcpStream, fake: &Fake) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut request = line.split_whitespace();
    let (Some(method), Some(target)) = (request.next(), request.next()) else {
        return Ok(());
    };
    let (method, target) = (method.to_owned(), target.to_owned());
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let mut stream = stream;
    const CORS: &str = "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: *\r\nAccess-Control-Allow-Methods: GET, POST, PUT, OPTIONS\r\n";
    if method == "OPTIONS" {
        return stream.write_all(
            format!(
                "HTTP/1.1 204 No Content\r\n{CORS}Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        );
    }
    let outcome = fake.request(&method, &target, &body);
    if outcome.delay_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(outcome.delay_ms));
    }
    let Some((status, body)) = &outcome.reply else {
        return stream.shutdown(std::net::Shutdown::Both);
    };
    let kind = if outcome.json {
        "application/json"
    } else {
        "text/html"
    };
    stream.write_all(
        format!(
            "HTTP/1.1 {status} Fake\r\n{CORS}Content-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )?;
    stream.flush()?;
    fake.written(&outcome);
    Ok(())
}

fn listen(port: u16) -> std::io::Result<(u16, std::thread::JoinHandle<()>)> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let port = listener.local_addr()?.port();
    let fake = Arc::new(Fake::new());
    let accept = std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let fake = fake.clone();
            std::thread::spawn(move || {
                let _ = serve(stream, &fake);
            });
        }
    });
    Ok((port, accept))
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut port = 0;
    while let Some(arg) = args.next() {
        if arg == "--port" {
            port = args.next().and_then(|port| port.parse().ok()).unwrap_or(0);
        }
    }
    let (port, accept) = listen(port)?;
    println!("listening http://127.0.0.1:{port}");
    std::io::stdout().flush()?;
    let _ = accept.join();
    Ok(())
}

// ---------------------------------------------------------------- scenarios

/// One sender-suite scenario file. Drivers read the same shape.
#[cfg(test)]
#[allow(dead_code)]
mod scenario {
    use super::Rule;
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct Scenario {
        pub name: String,
        pub about: String,
        pub invariants: Vec<String>,
        #[serde(default)]
        pub kill_at_each_step: bool,
        pub timing: Timing,
        #[serde(default)]
        pub server: Vec<Rule>,
        pub client: Vec<Step>,
        pub expect: Expect,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct Timing {
        pub attempt_ms: u64,
        pub backoff_ms: Vec<u64>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct File {
        pub name: String,
        pub bytes: usize,
    }
    #[derive(Deserialize)]
    #[serde(
        tag = "step",
        rename_all = "kebab-case",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    pub enum Step {
        Send {
            label: String,
            text: String,
            #[serde(default)]
            workspace: Option<String>,
            #[serde(default)]
            session: Option<String>,
            #[serde(default)]
            files: Vec<File>,
            #[serde(default)]
            intent: Option<String>,
        },
        Act {
            label: String,
            verb: String,
            #[serde(default)]
            text: Option<String>,
            #[serde(default)]
            to_index: Option<usize>,
            #[serde(default)]
            stale: bool,
            #[serde(default)]
            discard: bool,
        },
        SendDraft {
            label: String,
            of: String,
            text: String,
        },
        Kill,
        Restart,
        Offline,
        Online,
        OpenWorkspace {
            workspace: String,
        },
        Settle,
        WaitRequests {
            route: String,
            count: usize,
        },
        Advance {
            label: String,
            state: String,
        },
        Script {
            server: Vec<Rule>,
        },
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub struct Expect {
        pub accepted: Vec<String>,
        #[serde(default)]
        pub cancelled_unseen: Vec<String>,
        #[serde(default)]
        pub states: BTreeMap<String, String>,
        pub client: BTreeMap<String, String>,
        #[serde(default)]
        pub uploads: BTreeMap<String, u64>,
        #[serde(default)]
        pub uploads_at_most: BTreeMap<String, u64>,
        #[serde(default)]
        pub requests_at_least: BTreeMap<String, usize>,
        #[serde(default)]
        pub requests_exactly: BTreeMap<String, usize>,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(port: u16, method: &str, path: &str, body: &str) -> Option<(u16, Value)> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: fake\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).ok()?;
        let (head, body) = reply.split_once("\r\n\r\n")?;
        let status = head.split_whitespace().nth(1)?.parse().ok()?;
        Some((status, serde_json::from_str(body).unwrap_or(Value::Null)))
    }
    const BASE: &str = "/v1/cloud/workspaces/ws-1/conversations/s-1/messages";
    fn submit(id: &str, text: &str) -> String {
        json!({"messageId":id,"content":{"text":text},"intent":"run"}).to_string()
    }
    fn script(port: u16, rules: Value) {
        let reply = call(
            port,
            "POST",
            "/__fake/script",
            &json!({"rules":rules}).to_string(),
        );
        assert_eq!(reply.unwrap().0, 200);
    }
    fn log(port: u16) -> Value {
        call(port, "GET", "/__fake/log", "").unwrap().1
    }

    /// The socket is only a wrapper: the same requests, asked directly, get
    /// the same statuses, bodies and dropped connections.
    #[test]
    fn a_direct_call_answers_as_the_socket_does() {
        let (port, _) = listen(0).unwrap();
        let direct = Fake::new();
        let rules = json!({"rules":[
            {"on":{"route":"submit","text":"Lost"},"nth":[1],"do":"apply-then-drop"},
            {"on":{"route":"submit","text":"Slow"},"nth":[1],"do":"delay","ms":5},
            {"on":{"route":"submit","text":"Odd"},"nth":[1],"do":"garbage"},
        ]})
        .to_string();
        let asks = [
            ("POST", "/__fake/script".to_owned(), rules),
            ("POST", BASE.to_owned(), submit("m-1", "One")),
            ("POST", BASE.to_owned(), submit("m-2", "Lost")),
            ("POST", BASE.to_owned(), submit("m-2", "Lost")),
            ("POST", BASE.to_owned(), submit("m-3", "Slow")),
            ("POST", BASE.to_owned(), submit("m-4", "Odd")),
            ("GET", "/v1/unknown".to_owned(), String::new()),
            ("GET", BASE.to_owned(), String::new()),
            ("GET", "/__fake/log".to_owned(), String::new()),
        ];
        for (method, path, body) in &asks {
            let socket = call(port, method, path, body);
            let outcome = direct.request(method, path, body.as_bytes());
            direct.written(&outcome);
            let called = outcome
                .reply
                .map(|(status, body)| (status, serde_json::from_str(&body).unwrap_or(Value::Null)));
            assert_eq!(socket, called, "{method} {path} {body}");
        }
        assert_eq!(log(port)["violations"], json!([]));
    }

    #[test]
    fn a_repeat_is_the_same_message_whatever_was_lost_or_sent_twice() {
        let (port, _) = listen(0).unwrap();
        script(
            port,
            json!([
                {"on":{"route":"submit","text":"One"},"nth":[1],"do":"apply-then-drop"},
                {"on":{"route":"submit","text":"One"},"nth":[2],"do":"status","status":503},
                {"on":{"route":"submit","text":"One"},"nth":[3],"do":"bare-404"},
                {"on":{"route":"submit","text":"One"},"nth":[4],"do":"duplicate"},
                {"on":{"route":"submit","text":"Two"},"nth":[1],"do":"drop"},
                {"on":{"route":"submit","text":"Three"},"do":"refuse","reason":"file-missing"}
            ]),
        );
        let one = submit("m1", "One");
        assert_eq!(call(port, "POST", BASE, &one), None);
        assert_eq!(call(port, "POST", BASE, &one).unwrap().0, 503);
        let bare = call(port, "POST", BASE, &one).unwrap();
        assert_eq!(bare, (404, Value::Null));
        let (status, receipt) = call(port, "POST", BASE, &one).unwrap();
        assert_eq!((status, &receipt["state"]), (200, &json!("accepted")));
        assert_eq!(call(port, "POST", BASE, &one).unwrap().1, receipt);
        assert_eq!(call(port, "POST", BASE, &submit("m2", "Two")), None);
        // Another conversation is not held up by this one's unanswered message.
        let other = BASE.replace("s-1", "s-2");
        let (status, refused) = call(port, "POST", &other, &submit("m3", "Three")).unwrap();
        assert_eq!((status, &refused["reason"]), (409, &json!("file-missing")));
        let log = log(port);
        assert_eq!(log["accepted"].as_array().unwrap().len(), 1);
        assert_eq!(log["accepted"][0]["messageId"], "m1");
        // m2 was sent only after m1's receipt, so the order held.
        assert_eq!(log["violations"], json!([]));
        assert_eq!(log["requests"].as_array().unwrap().len(), 7);
    }

    #[test]
    fn it_notices_a_sender_that_breaks_order_or_changes_its_bytes() {
        let (port, _) = listen(0).unwrap();
        script(
            port,
            json!([{"on":{"route":"submit","text":"One"},"nth":[1],"do":"apply-then-drop"}]),
        );
        assert_eq!(call(port, "POST", BASE, &submit("m1", "One")), None);
        call(port, "POST", BASE, &submit("m2", "Two")).unwrap();
        let other = json!({"messageId":"m1","content":{"text":"One"},"intent":"queue"});
        let (_, receipt) = call(port, "POST", BASE, &other.to_string()).unwrap();
        assert_eq!(receipt["state"], "accepted");
        let violations = log(port)["violations"].clone();
        assert_eq!(violations.as_array().unwrap().len(), 2, "{violations}");
        assert!(violations[0].as_str().unwrap().starts_with("order: m2"));
        assert!(violations[1].as_str().unwrap().starts_with("bytes: m1"));
    }

    #[test]
    fn a_cancel_is_always_a_receipt_and_a_cancelled_id_never_runs() {
        let (port, _) = listen(0).unwrap();
        let act = |id: &str, body: Value| {
            call(port, "POST", &format!("{BASE}/{id}/act"), &body.to_string()).unwrap()
        };
        // Before its submit arrived.
        let (status, early) = act("m1", json!({"verb":"cancel"}));
        assert_eq!((status, &early["state"]), (200, &json!("cancelled")));
        let late = call(port, "POST", BASE, &submit("m1", "One")).unwrap().1;
        assert_eq!(late["state"], "cancelled");
        // Waiting.
        call(port, "POST", BASE, &submit("m2", "Two")).unwrap();
        assert_eq!(act("m2", json!({"verb":"cancel"})).1["state"], "cancelled");
        assert_eq!(act("m2", json!({"verb":"cancel"})).1["state"], "cancelled");
        // Started: the record stands.
        call(port, "POST", BASE, &submit("m3", "Three")).unwrap();
        let advance =
            json!({"workspace":"ws-1","session":"s-1","messageId":"m3","state":"started"});
        call(port, "POST", "/__fake/advance", &advance.to_string()).unwrap();
        assert_eq!(act("m3", json!({"verb":"cancel"})).1["state"], "started");
        // Other acts on a message nobody has are refused, for good.
        let (status, refused) = act("m9", json!({"verb":"retry"}));
        assert_eq!(
            (status, &refused["reason"]),
            (409, &json!("message-changed"))
        );
        let log = log(port);
        assert_eq!(log["cancelledUnseen"], json!(["m1"]));
        let states: Vec<&str> = log["accepted"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["state"].as_str().unwrap())
            .collect();
        assert_eq!(states, ["cancelled", "started"]);
    }

    #[test]
    fn a_read_since_a_revision_is_what_changed_in_pages() {
        let (port, _) = listen(0).unwrap();
        for index in 0..5 {
            let id = format!("m{index}");
            call(port, "POST", BASE, &submit(&id, &id)).unwrap();
        }
        let first = call(port, "GET", BASE, "").unwrap().1;
        assert_eq!(first["records"].as_array().unwrap().len(), 5);
        assert_eq!(
            (&first["revision"], &first["more"]),
            (&json!(5), &json!(false))
        );
        let page = call(port, "GET", &format!("{BASE}?since=1&limit=2"), "")
            .unwrap()
            .1;
        assert_eq!(page["more"], true);
        assert_eq!(page["revision"], 3);
        let rest = call(port, "GET", &format!("{BASE}?since=3"), "").unwrap().1;
        assert_eq!(rest["records"].as_array().unwrap().len(), 2);
        assert_eq!(rest["more"], false);
        let named = call(port, "GET", &format!("{BASE}?ids=m0,m4"), "")
            .unwrap()
            .1;
        assert_eq!(named["records"].as_array().unwrap().len(), 2);
        // An edit with the revision the person saw, and again after it took.
        let edit = json!({"verb":"edit","content":{"text":"Changed"},"revision":5});
        let path = format!("{BASE}/m4/act");
        let (_, taken) = call(port, "POST", &path, &edit.to_string()).unwrap();
        assert_eq!(taken["revision"], 6);
        let (status, again) = call(port, "POST", &path, &edit.to_string()).unwrap();
        assert_eq!((status, &again["revision"]), (200, &json!(6)));
        let stale = json!({"verb":"edit","content":{"text":"Other"},"revision":5});
        let (status, refused) = call(port, "POST", &path, &stale.to_string()).unwrap();
        assert_eq!(
            (status, &refused["reason"]),
            (409, &json!("message-changed"))
        );
    }

    #[test]
    fn every_scenario_reads_and_names_what_it_proves() {
        let directory = format!(
            "{}/fixtures/messages/sender-suite",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut seen = 0;
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let read: scenario::Scenario = serde_json::from_str(&text)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            assert_eq!(
                Some(read.name.as_str()),
                path.file_stem().and_then(|stem| stem.to_str())
            );
            assert!(!read.about.is_empty() && !read.invariants.is_empty());
            assert!(read.timing.attempt_ms > 0 && !read.timing.backoff_ms.is_empty());
            let labels: Vec<&str> = read
                .client
                .iter()
                .filter_map(|step| match step {
                    scenario::Step::Send { label, .. }
                    | scenario::Step::SendDraft { label, .. } => Some(label.as_str()),
                    _ => None,
                })
                .collect();
            for label in read
                .expect
                .accepted
                .iter()
                .chain(&read.expect.cancelled_unseen)
                .chain(read.expect.client.keys())
                .chain(read.expect.states.keys())
            {
                assert!(labels.contains(&label.as_str()), "{}: {label}", read.name);
            }
            // I2: a record or a draft, never both, never neither.
            for (label, end) in &read.expect.client {
                assert!(
                    matches!(end.as_str(), "record" | "draft" | "discarded" | "sending"),
                    "{}: {end}",
                    read.name
                );
                let cancelled =
                    read.expect.states.get(label).map(String::as_str) == Some("cancelled");
                let stands = read.expect.accepted.contains(label) && !cancelled;
                match end.as_str() {
                    "record" => assert!(stands, "{}: {label}", read.name),
                    "draft" | "discarded" => assert!(!stands, "{}: {label}", read.name),
                    _ => {}
                }
            }
            assert_eq!(read.expect.client.len(), labels.len(), "{}", read.name);
            seen += 1;
        }
        assert!(seen >= 15, "{seen} scenarios");
    }
}
