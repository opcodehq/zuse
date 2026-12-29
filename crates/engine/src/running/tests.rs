use super::processes::{self, Process};
use super::sorted::{Known, Server, sorted};
use super::*;
use zuse_protocol::HarnessId;

const ZUSE: u32 = 100;

fn process(pid: u32, parent: u32, line: &str) -> Process {
    Process {
        pid,
        parent,
        started: 1_000 + u64::from(pid),
        name: line.split(' ').next().unwrap_or_default().into(),
        args: line.split(' ').map(Into::into).collect(),
        cpu_ms: 0,
        cpu: 1.0,
        memory: 10,
    }
}

fn known(pid: u32, kind: Kind, id: &str, name: &str, chat: Option<&str>) -> Known {
    Known {
        pid,
        kind,
        id: id.into(),
        agent: (kind == Kind::Agent).then_some(HarnessId::Codex),
        name: name.into(),
        chat: chat.map(|id| ChatName {
            id: id.into(),
            title: Some(format!("Chat {id}")),
        }),
    }
}

/// Each item as "kind name <- what started it", with how many processes it has.
fn lines(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|item| {
            let parent = item.parent.as_deref().unwrap_or("-");
            let count = item.memory_bytes / 10;
            format!("{:?} {} <- {parent} x{count}", item.kind, item.name)
        })
        .collect()
}

fn one_of_each() -> (Vec<Process>, Vec<Known>, HashMap<u32, Server>) {
    let all = vec![
        process(1, 0, "init"),
        process(ZUSE, 1, "/opt/zuse"),
        process(101, ZUSE, "git status"),
        // An agent whose launcher starts the program itself.
        process(
            200,
            ZUSE,
            "node /usr/lib/node_modules/codex/bin/codex.js app-server",
        ),
        process(201, 200, "/usr/lib/vendor/codex app-server"),
        process(210, 201, "npm exec @acme/docs-mcp@1.2.0"),
        process(
            211,
            210,
            "node /cache/node_modules/@acme/docs-mcp/dist/index.js",
        ),
        process(220, 201, "/bin/zsh -c cargo\u{a0}build"),
        process(221, 220, "cargo --offline build --config token=s3cret"),
        process(222, 221, "/toolchain/bin/rustc --crate-name secret_project"),
        process(230, 201, "/bin/zsh -c npm\u{a0}run\u{a0}dev"),
        process(231, 230, "npm run dev"),
        process(232, 231, "node /work/app/node_modules/vite/bin/vite.js"),
        // A terminal that does nothing, and one that runs something.
        process(300, ZUSE, "-zsh"),
        process(310, ZUSE, "-zsh"),
        process(311, 310, "vim notes-about-payroll.txt"),
        // Not Zuse's.
        process(900, 1, "node /elsewhere/server.js"),
    ];
    let known = vec![
        known(200, Kind::Agent, "agent:a", "Codex", Some("a")),
        known(300, Kind::Terminal, "terminal:t1", "zsh", Some("a")),
        known(310, Kind::Terminal, "terminal:t2", "zsh", None),
        known(777, Kind::Agent, "agent:ended", "Codex", Some("ended")),
    ];
    let server = Server {
        name: "Vite".into(),
        port: 5173,
    };
    (all, known, HashMap::from([(232, server)]))
}

#[test]
fn every_process_is_in_the_one_item_it_belongs_to() {
    let (all, known, servers) = one_of_each();
    let (items, busy) = sorted(ZUSE, &all, &known, &servers);
    assert_eq!(
        lines(&items),
        [
            "Zuse Zuse <- - x2",
            "Agent Codex <- - x2",
            "McpServer @acme/docs-mcp <- agent:a x2",
            "Tool cargo build <- agent:a x3",
            "DevServer Vite <- agent:a x3",
            "Terminal zsh <- - x1",
            "Terminal zsh <- - x2",
        ]
    );
    assert_eq!(items[1].agent.as_deref(), Some("codex"));
    assert_eq!(items[4].port, Some(5173));
    assert_eq!(items[3].chat, items[1].chat);
    assert_eq!(busy.into_iter().collect::<Vec<_>>(), ["terminal:t2"]);
    let shown = serde_json::to_string(&items).unwrap();
    for private in ["s3cret", "secret_project", "payroll", "/work", "elsewhere"] {
        assert!(!shown.contains(private), "{private}: {shown}");
    }
}

#[test]
fn a_dev_server_in_a_terminal_is_an_item_of_its_own() {
    let all = vec![
        process(ZUSE, 1, "zuse"),
        process(300, ZUSE, "-bash"),
        process(301, 300, "next dev"),
    ];
    let known = [known(300, Kind::Terminal, "terminal:t", "bash", None)];
    let server = Server {
        name: "Next.js".into(),
        port: 3000,
    };
    let (items, busy) = sorted(ZUSE, &all, &known, &HashMap::from([(301, server)]));
    assert_eq!(
        lines(&items),
        [
            "Zuse Zuse <- - x1",
            "Terminal bash <- - x1",
            "DevServer Next.js <- terminal:t x1",
        ]
    );
    // Closing the terminal ends it too.
    assert!(busy.contains("terminal:t"));
}

#[test]
fn a_command_is_named_without_what_it_was_given() {
    for (line, name) in [
        (
            "/usr/bin/git push https://user:pw@example.com/x",
            "git push",
        ),
        ("python3 -c import\u{a0}os", "python3"),
        ("python3 -m pytest tests/test_payroll.py", "pytest"),
        ("node -e console.log(process.env)", "node"),
        ("node /work/tools/report/index.js --token abc", "report"),
        ("deploy --password=hunter2", "deploy"),
        (r"C:\tools\ninja.exe -j4", "ninja"),
    ] {
        let all = [
            process(ZUSE, 1, "zuse"),
            process(200, ZUSE, "claude"),
            process(201, 200, line),
        ];
        let known = [known(200, Kind::Agent, "agent:a", "Claude Code", None)];
        let (items, _) = sorted(ZUSE, &all, &known, &HashMap::new());
        assert_eq!(items[2].name, name, "{line}");
        assert_eq!(items[2].kind, Kind::Tool, "{line}");
    }
}

#[test]
fn an_mcp_server_is_named_by_its_package_or_address() {
    for (line, name) in [
        ("npx -y @acme/mcp@latest --key=abc", "@acme/mcp"),
        (
            "node /cache/mcp-server-files/dist/index.js /work",
            "mcp-server-files",
        ),
        ("uvx mcp-server-time", "mcp-server-time"),
        (
            "bridge https://mcp.example.com/sse?key=abc",
            "mcp.example.com",
        ),
        ("/opt/zuse mcp", "zuse mcp"),
    ] {
        let all = [
            process(ZUSE, 1, "zuse"),
            process(200, ZUSE, "claude"),
            process(201, 200, line),
        ];
        let known = [known(200, Kind::Agent, "agent:a", "Claude Code", None)];
        let (items, _) = sorted(ZUSE, &all, &known, &HashMap::new());
        assert_eq!(
            (items[2].kind, items[2].name.as_str()),
            (Kind::McpServer, name),
            "{line}"
        );
    }
}

#[test]
fn an_id_names_one_thing_to_stop() {
    assert_eq!(Target::read("agent:a:b"), Some(Target::Agent("a:b")));
    assert_eq!(Target::read("terminal:t"), Some(Target::Terminal("t")));
    let process = Target::Process {
        pid: 7,
        started: 1_000,
    };
    assert_eq!(Target::read("process:7:1000"), Some(process));
    for other in ["zuse", "process:7", "process:x:1", "window:1", ""] {
        assert_eq!(Target::read(other), None, "{other}");
    }
}

/// A program that uses a processor until it is stopped.
fn busy_child() -> std::process::Child {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("powershell");
        command.args(["-NoProfile", "-Command", "while ($true) {}"]);
        command
    } else {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "while :; do :; done & wait"]);
        command
    };
    command.spawn().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_process_is_measured_and_ended_with_what_it_started() {
    let mut child = busy_child();
    let mut found = None;
    for _ in 0..100 {
        let reading = processes::now().await.unwrap();
        assert!(reading.memory_total > 0);
        let tree = processes::below(child.id(), &reading.processes, |process| {
            (process.pid, process.parent)
        });
        let cpu: f32 = tree.iter().map(|process| process.cpu).sum();
        let ready = cpu > 5.0 && tree.iter().all(|process| process.memory > 0);
        if ready && (cfg!(windows) || tree.len() == 2) {
            found = Some((tree[0].started, tree.last().unwrap().pid));
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let (started, last) = found.expect("the busy program shows up with its processor use");

    // Another process that got the same id is left alone.
    let grace = Duration::from_secs(2);
    assert!(
        !processes::end(child.id(), started + 1, grace)
            .await
            .unwrap()
    );
    assert!(child.try_wait().unwrap().is_none());

    assert!(processes::end(child.id(), started, grace).await.unwrap());
    child.wait().unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let reading = processes::now().await.unwrap();
    assert!(reading.processes.iter().all(|process| process.pid != last));
}
