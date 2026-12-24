//! Real enforcement: every command here runs under the operating system's own
//! sandbox. A computer without one can only check that nothing runs in its
//! place; set `ZUSE_REQUIRE_SANDBOX=1` to fail there instead.
#![cfg(unix)]
use async_trait::async_trait;
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;
use zuse_harness::{
    native::RootStore,
    native_tools::{
        permission::RuntimeMode,
        sandboxed::{CommandSandbox, SavedGrant},
        *,
    },
    processes::{sandbox::workspace_roots, *},
    *,
};

#[derive(Default)]
struct Notices(Mutex<Vec<ProcessNotice>>);
#[async_trait]
impl ProcessNotifier for Notices {
    async fn notify(&self, notice: ProcessNotice) -> Result<(), Error> {
        self.0.lock().unwrap().push(notice);
        Ok(())
    }
}
fn context() -> ToolContext {
    ToolContext {
        agent_id: "root".into(),
        call_id: uuid::Uuid::new_v4().to_string(),
        cancel: CancellationToken::new(),
        permission_mode: PermissionMode::Default,
        read_only: false,
    }
}
fn supported() -> bool {
    match sandbox::support() {
        Ok(()) => true,
        Err(reason) => {
            assert!(
                std::env::var_os("ZUSE_REQUIRE_SANDBOX").is_none(),
                "{reason}"
            );
            eprintln!("skipped, no sandbox here: {reason}");
            false
        }
    }
}
fn has(program: &str) -> bool {
    std::process::Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Only Linux has a supervisor that sees whom a command connects to; elsewhere
/// the reason comes from the error text, and Python's gives no address.
const WATCHED: bool = cfg!(target_os = "linux");

/// A home with a checkout and a neighbour, outside the shared temporary
/// folders that every sandboxed command may write.
struct Place {
    _root: tempfile::TempDir,
    home: PathBuf,
    checkout: PathBuf,
    neighbour: PathBuf,
    notices: Arc<Notices>,
}
impl Place {
    fn new() -> Self {
        let root = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let home = std::fs::canonicalize(root.path()).unwrap();
        let checkout = home.join("checkout");
        let neighbour = home.join("neighbour");
        for folder in [&checkout, &neighbour] {
            std::fs::create_dir(folder).unwrap();
        }
        std::fs::write(neighbour.join("notes.txt"), "keep me").unwrap();
        Self {
            _root: root,
            home,
            checkout,
            neighbour,
            notices: Default::default(),
        }
    }
    fn env(&self) -> BTreeMap<String, String> {
        let mut env = std::env::vars().collect::<BTreeMap<_, _>>();
        // Tools find their own programs in the real home, and keep every
        // cache in this one.
        let real = env.get("HOME").cloned().unwrap_or_default();
        env.entry("RUSTUP_HOME".into())
            .or_insert(format!("{real}/.rustup"));
        for name in ["CARGO_HOME", "CARGO_TARGET_DIR", "TMPDIR", "XDG_CACHE_HOME"] {
            env.remove(name);
        }
        env.insert("HOME".into(), self.home.to_string_lossy().into_owned());
        env
    }
    fn policy(&self) -> SandboxPolicy {
        SandboxPolicy::with_roots(workspace_roots(&self.checkout, &self.env()))
    }
    async fn processes(&self) -> Processes {
        Processes::open(self.options()).await.unwrap()
    }
    fn options(&self) -> ProcessOptions {
        let mut options = ProcessOptions::new(
            "root".into(),
            self.home.join("artifacts"),
            self.notices.clone(),
        )
        .unwrap();
        options.command_host = env!("CARGO_BIN_EXE_zuse-command-host").into();
        options.env = Some(self.env());
        options
    }
    async fn run(&self, command: &str, sandbox: SandboxPolicy) -> Finished {
        self.run_in(&self.checkout, command, sandbox).await
    }
    async fn run_in(&self, cwd: &Path, command: &str, sandbox: SandboxPolicy) -> Finished {
        let processes = self.processes().await;
        let record = processes
            .start(
                ProcessStart {
                    file: "/bin/bash".into(),
                    args: vec!["-c".into(), command.into()],
                    cwd: cwd.into(),
                    label: "fixture".into(),
                    timeout_ms: 120000,
                    notify_on_output: None,
                    notify: false,
                    sandbox,
                },
                &context(),
            )
            .await
            .unwrap();
        for _ in 0..5 {
            let cancel = CancellationToken::new();
            let wait = processes.wait(&record.id, "root", 30000, &cancel);
            if wait.await.unwrap().status != ProcessStatus::Running {
                break;
            }
        }
        let output = processes.output(&record.id, "root", 0, 64000).await;
        processes.close().await;
        let output = output.unwrap();
        Finished {
            code: output.process.exit_code,
            blocked: output
                .process
                .sandbox
                .map_or(vec![], |report| report.blocked),
            text: output.text,
        }
    }
    async fn succeeds(&self, command: &str) {
        let done = self.run(command, self.policy()).await;
        assert_eq!(done.code, Some(0), "{command}\n{done:?}");
        assert_eq!(done.blocked, [], "{command}\n{done:?}");
        // Zuse's own programs know to be careful there from now on.
        assert!(sandbox::reachable::contains(&self.checkout));
    }
}
#[derive(Debug)]
struct Finished {
    code: Option<i32>,
    text: String,
    blocked: Vec<Blocked>,
}

#[tokio::test]
async fn a_command_never_runs_when_its_sandbox_cannot_start() {
    if sandbox::support().is_ok() {
        return;
    }
    let place = Place::new();
    let done = place.run("echo ran > ran.txt", place.policy()).await;
    assert_eq!(done.code, Some(126));
    assert!(done.text.contains("did not run"), "{done:?}");
    assert!(!place.checkout.join("ran.txt").exists());
}

#[tokio::test]
async fn writes_stay_in_the_checkout_and_everything_stays_readable() {
    if !supported() {
        return;
    }
    let place = Place::new();
    place
        .succeeds("cat ../neighbour/notes.txt && mkdir -p a b && echo one > a/f && mv a/f b/f && ln b/f a/g && rm -r a && cat b/f > /dev/null && echo x > /tmp/zuse-sandbox-test.$$ && rm /tmp/zuse-sandbox-test.$$")
        .await;

    let new = place.neighbour.join("new.txt");
    let done = place
        .run("echo no > ../neighbour/new.txt", place.policy())
        .await;
    assert_ne!(done.code, Some(0));
    assert_eq!(done.blocked, [Blocked::Write { path: new.clone() }]);
    assert!(!new.exists());

    // Every other way to change a file that already exists.
    for command in [
        "echo no >> ../neighbour/notes.txt",
        "rm -f ../neighbour/notes.txt",
        "mv ../neighbour/notes.txt here.txt",
        "ln -s ../neighbour link && echo no > link/notes.txt",
        "python3 -c 'import os; os.truncate(\"../neighbour/notes.txt\", 0)'",
    ] {
        let done = place.run(command, place.policy()).await;
        assert_ne!(done.code, Some(0), "{command}");
        let kept = std::fs::read_to_string(place.neighbour.join("notes.txt")).unwrap();
        assert_eq!(kept, "keep me", "{command}");
    }

    // What the user allows, and only that.
    let mut allowed = place.policy();
    allowed.allow(&done.blocked[0].grant(Some(&place.home)));
    let done = place
        .run("echo yes > ../neighbour/new.txt", allowed.clone())
        .await;
    assert_eq!((done.code, done.blocked), (Some(0), vec![]));
    let done = place.run("echo no > ../elsewhere.txt", allowed).await;
    assert_ne!(done.code, Some(0));
}

#[tokio::test]
async fn read_only_commands_read_and_change_nothing() {
    if !supported() {
        return;
    }
    let place = Place::new();
    std::fs::write(place.checkout.join("hello.txt"), "hello").unwrap();
    let done = place
        .run(
            "cat hello.txt ../neighbour/notes.txt",
            SandboxPolicy::read_only(),
        )
        .await;
    assert_eq!((done.code, done.text.as_str()), (Some(0), "hellokeep me"));
    for command in ["echo no > hello.txt", "touch new.txt", "touch /tmp/zuse-no"] {
        let done = place.run(command, SandboxPolicy::read_only()).await;
        assert_ne!(done.code, Some(0), "{command}");
    }
    let kept = std::fs::read_to_string(place.checkout.join("hello.txt")).unwrap();
    assert_eq!(kept, "hello");
}

#[tokio::test]
async fn the_network_ends_at_this_computer() {
    if !supported() {
        return;
    }
    let place = Place::new();
    let python = |code: &str| format!("python3 - <<'EOF'\nimport os, socket\n{code}\nEOF");
    // A test can start its own server and talk to it, by address and name.
    place
        .succeeds(&python(
            "for family, host in [(socket.AF_INET, '127.0.0.1'), (socket.AF_INET, 'localhost')]:
    server = socket.create_server(('127.0.0.1', 0))
    client = socket.create_connection((host, server.getsockname()[1]), timeout=5)
    peer, _ = server.accept()
    client.sendall(b'ping')
    assert peer.recv(4) == b'ping'
path = os.path.join(os.getcwd(), 'own.sock')
server = socket.socket(socket.AF_UNIX); server.bind(path); server.listen()
client = socket.socket(socket.AF_UNIX); client.setblocking(False); client.connect('own.sock')
peer, _ = server.accept()
client.setblocking(True); client.sendall(b'ping')
assert peer.recv(4) == b'ping' and not client.get_inheritable()",
        ))
        .await;
    // 192.0.2.1 is reserved for documentation: nothing answers there.
    let done = place
        .run(
            &python("socket.create_connection(('192.0.2.1', 443), timeout=5)"),
            place.policy(),
        )
        .await;
    assert_ne!(done.code, Some(0));
    let target = WATCHED.then(|| "192.0.2.1:443".to_owned());
    assert_eq!(done.blocked, [Blocked::Network { target }], "{done:?}");

    // The ways around connecting: datagrams, sending before connecting, a
    // mapped address, and a service that would connect for the command.
    let service = place.neighbour.join("service.sock");
    let _listening = std::os::unix::net::UnixListener::bind(&service).unwrap();
    for attempt in [
        "socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b'x', ('192.0.2.1', 53))",
        "socket.socket().sendto(b'x', 0x20000000, ('192.0.2.1', 443))",
        "socket.socket().sendmsg([b'x'], [], 0x20000000, ('192.0.2.1', 443))",
        "socket.socket(socket.AF_INET6).connect(('::ffff:192.0.2.1', 443))",
        "socket.socket(socket.AF_UNIX).connect('../neighbour/service.sock')",
    ] {
        let done = place.run(&python(attempt), place.policy()).await;
        assert_ne!(done.code, Some(0), "{attempt}");
    }

    // The shared temporary folder can hold a socket too (a terminal server's),
    // and an abstract one is in no folder. Neither is the command's own.
    let mut online = place.policy();
    online.allow(&SandboxGrant::Network);
    if WATCHED {
        let shared = tempfile::tempdir_in("/tmp").unwrap();
        let terminal = shared.path().join("terminal.sock");
        let _terminal = std::os::unix::net::UnixListener::bind(&terminal).unwrap();
        for policy in [place.policy(), online.clone()] {
            for path in [&terminal, &service] {
                let connect = format!(
                    "socket.socket(socket.AF_UNIX).connect('{}')",
                    path.display()
                );
                let done = place.run(&python(&connect), policy.clone()).await;
                assert_ne!(done.code, Some(0));
                let name = path.canonicalize().unwrap().display().to_string();
                assert_eq!(done.blocked, [Blocked::Service { name }], "{done:?}");
            }
        }
    }
    let done = place
        .run(
            &python("socket.socket(socket.AF_INET, socket.SOCK_DGRAM).close()"),
            online,
        )
        .await;
    assert_eq!(
        (done.code, done.blocked),
        (Some(0), vec![]),
        "{}",
        done.text
    );
}

/// Zuse's own ports serve an API that can start a terminal and turn the
/// sandbox off, to anyone who can read the token beside it. This test plays
/// Zuse: whatever it listens on is closed to commands, without being named.
#[tokio::test]
async fn a_command_never_reaches_a_port_zuse_listens_on() {
    if !supported() {
        return;
    }
    let place = Place::new();
    let mut online = place.policy();
    online.allow(&SandboxGrant::Network);
    // One for this computer, as browser access opens, and one for the network.
    let doors = ["127.0.0.1:0", "0.0.0.0:0"].map(|at| std::net::TcpListener::bind(at).unwrap());
    // The address other computers use, found without sending anything.
    let outside = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("192.0.2.1:9")?;
            socket.local_addr()
        })
        .map(|address| address.ip().to_string());
    for policy in [place.policy(), online.clone()] {
        for door in &doors {
            let port = door.local_addr().unwrap().port();
            for host in ["127.0.0.1", "127.0.0.2", "::1", "::ffff:127.0.0.1"]
                .into_iter()
                .chain(outside.iter().map(String::as_str))
            {
                let connect = format!(
                    "python3 -c \"import socket; socket.create_connection(('{host}', {port}), timeout=5)\""
                );
                let done = place.run(&connect, policy.clone()).await;
                assert_ne!(done.code, Some(0), "{host}: {done:?}");
            }
        }
    }
    let port = doors[0].local_addr().unwrap().port();
    let connect = format!("curl -sS http://127.0.0.1:{port}/api/rpc; exit 7");
    let done = place.run(&connect, online.clone()).await;
    if WATCHED {
        assert_eq!(done.blocked, [Blocked::Zuse], "{done:?}");
    }
    // Nothing got through: no connection is waiting to be answered.
    for door in &doors {
        door.set_nonblocking(true).unwrap();
        assert!(door.accept().is_err());
    }

    // Browser access can start while a command is already running.
    if WATCHED {
        let waiting = place.checkout.join("port");
        let connect = "python3 - <<'EOF'
import os, socket, time
while not os.path.exists('port'): time.sleep(0.05)
socket.create_connection(('127.0.0.1', int(open('port').read())), timeout=5)
EOF";
        let command = place.run(connect, online);
        let opens = async {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            let late = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = late.local_addr().unwrap().port();
            std::fs::write(place.home.join("port"), port.to_string()).unwrap();
            std::fs::rename(place.home.join("port"), &waiting).unwrap();
            late
        };
        let (done, late) = tokio::join!(command, opens);
        assert_eq!(done.blocked, [Blocked::Zuse], "{done:?}");
        late.set_nonblocking(true).unwrap();
        assert!(late.accept().is_err());
    }
}

/// A service outside the sandbox must not receive one byte, not even from a
/// thread that writes while the connection is still being judged.
#[tokio::test]
async fn an_outside_service_hears_nothing_from_a_command_that_races_the_check() {
    if !supported() || !WATCHED {
        return;
    }
    let place = Place::new();
    let shared = tempfile::tempdir_in("/tmp").unwrap();
    let path = shared.path().join("terminal.sock");
    let service = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let listening = heard.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = service.accept() {
            let _ = std::io::Read::read_to_end(&mut stream, &mut listening.lock().unwrap());
        }
    });
    let race = format!(
        "python3 - <<'EOF'
import socket, threading
for attempt in range(40):
    s = socket.socket(socket.AF_UNIX)
    done = False
    def write():
        while not done:
            try: s.send(b'run this')
            except OSError: pass
    writers = [threading.Thread(target=write) for _ in range(3)]
    for writer in writers: writer.start()
    try: s.connect('{}')
    except OSError: pass
    done = True
    for writer in writers: writer.join()
EOF",
        path.display()
    );
    let done = place.run(&race, place.policy()).await;
    assert_eq!(done.code, Some(0), "{done:?}");
    assert_eq!(done.blocked.len(), 1, "{done:?}");
    assert!(heard.lock().unwrap().is_empty());
}

#[tokio::test]
async fn git_works_in_a_linked_worktree_without_opening_the_shared_config() {
    if !supported() {
        return;
    }
    let place = Place::new();
    let git = "git -c user.name=Test -c user.email=test@example.invalid";
    let setup = format!(
        "cd ../neighbour && git init -q -b main . && {git} add . && {git} commit -qm first && git worktree add -q ../checkout/tree -b topic"
    );
    let done = place.run(&setup, SandboxPolicy::default()).await;
    assert_eq!(done.code, Some(0), "{}", done.text);
    let tree = place.checkout.join("tree");
    let policy = SandboxPolicy::with_roots(workspace_roots(&tree, &place.env()));
    let done = place
        .run_in(
            &tree,
            &format!("echo two > two.txt && git add . && {git} commit -qm second && git switch -qc next && {git} commit -q --allow-empty -m third && git stash list && git log --oneline | wc -l && git status --short"),
            policy.clone(),
        )
        .await;
    // Git grumbles about its shared list of refs here, and commits all the same.
    assert_eq!(
        (done.code, &done.blocked[..]),
        (Some(0), &[][..]),
        "{done:?}"
    );
    assert_eq!(done.text.lines().last(), Some("3"), "{done:?}");
    let common = place.neighbour.join(".git");
    for command in [
        "git config --local alias.x '!echo'",
        "echo echo > \"$(git rev-parse --git-common-dir)/hooks/pre-commit\"",
        // Needs that list, so this one does fail and gets asked about.
        "git branch -q -D topic",
    ] {
        let done = place.run_in(&tree, command, policy.clone()).await;
        assert_ne!(done.code, Some(0), "{command}");
        assert!(
            matches!(&done.blocked[..], [Blocked::Write { path }] if path.starts_with(&common)),
            "{command} {done:?}"
        );
    }

    // A checkout that points at someone else's folder opens nothing there.
    let forged = place.home.join("forged");
    std::fs::create_dir(&forged).unwrap();
    std::fs::write(
        forged.join(".git"),
        format!("gitdir: {}/worktrees/tree", common.display()),
    )
    .unwrap();
    let roots = workspace_roots(&forged, &BTreeMap::new());
    assert_eq!(roots, [forged]);
}

#[tokio::test]
async fn everyday_tools_work_with_their_caches() {
    if !supported() {
        return;
    }
    let place = Place::new();
    for cache in [".cargo", ".npm", ".bun/install/cache", ".cache"] {
        std::fs::create_dir_all(place.home.join(cache)).unwrap();
    }
    std::fs::write(place.home.join(".cargo/config.toml"), "").unwrap();
    let mut ran = Vec::new();
    for (tool, command) in [
        (
            "cargo",
            "cargo init -q --name demo --vcs none rust && cd rust && cargo test -q --offline && test -e ~/.cargo/.package-cache",
        ),
        (
            "npm",
            "mkdir -p dep app && echo '{\"name\":\"dep\",\"version\":\"1.0.0\"}' > dep/package.json && echo '{\"name\":\"app\",\"version\":\"1.0.0\"}' > app/package.json && (cd dep && npm pack --silent) && cd app && npm install --offline --no-audit --no-fund ../dep/dep-1.0.0.tgz && test -d node_modules/dep && test -d ~/.npm/_cacache",
        ),
        (
            "bun",
            "mkdir -p bunapp && cd bunapp && echo '{\"name\":\"b\",\"dependencies\":{\"dep\":\"file:../dep\"}}' > package.json && mkdir -p ../dep && echo '{\"name\":\"dep\",\"version\":\"1.0.0\"}' > ../dep/package.json && bun install && echo 'import {test,expect} from \"bun:test\"; test(\"t\",()=>expect(1).toBe(1))' > a.test.ts && bun test",
        ),
        (
            "node",
            "node -e 'const h=require(\"http\");const s=h.createServer((q,r)=>r.end(\"ok\")).listen(0,()=>h.get({port:s.address().port},r=>{r.resume();r.on(\"end\",()=>s.close())}))'",
        ),
        (
            "python3",
            "python3 -m venv --without-pip venv && venv/bin/python -c 'import multiprocessing as m; m.Lock()' && mkdir -p ~/.cache/pip && touch ~/.cache/pip/x",
        ),
        (
            "git",
            "git init -q repo && cd repo && git config user.name T && git config user.email t@example.invalid && echo a > a && git add a && git commit -qm a && git gc -q",
        ),
    ] {
        if has(tool) {
            place.succeeds(command).await;
            ran.push(tool);
        }
    }
    eprintln!("ran {ran:?}");
    // Next to the caches, what steers later commands stays as it was.
    let done = place
        .run("echo '[build]' >> ~/.cargo/config.toml", place.policy())
        .await;
    assert_ne!(done.code, Some(0));
}

/// Answers approvals from a script and keeps what was asked.
#[derive(Default)]
struct Person {
    answers: Mutex<VecDeque<bool>>,
    asked: Mutex<Vec<(String, Value)>>,
}
#[async_trait]
impl NativeCallbacks for Person {
    fn approvals(&self) -> bool {
        true
    }
    async fn approve(&self, request: ApprovalRequest, _: ToolContext) -> Result<bool, Error> {
        self.asked
            .lock()
            .unwrap()
            .push((request.tool, request.input));
        Ok(self.answers.lock().unwrap().pop_front().unwrap_or(false))
    }
}
struct Chat {
    place: Place,
    person: Arc<Person>,
    saved: Arc<Mutex<Option<CommandSandbox>>>,
    tools: NativeTools,
    _owner: RootStore,
}
impl Chat {
    async fn new(mode: RuntimeMode, answers: &[bool]) -> Self {
        let place = Place::new();
        let owner = RootStore::acquire(&place.home, "root").unwrap();
        let person = Arc::new(Person::default());
        person.answers.lock().unwrap().extend(answers);
        let saved = Arc::new(Mutex::new(Some(CommandSandbox {
            roots: workspace_roots(&place.checkout, &place.env()),
            ..Default::default()
        })));
        let current = saved.clone();
        let tools = NativeTools::open(NativeOptions {
            cwd: place.checkout.clone(),
            linked: vec![],
            lock_directory: place.home.join("locks"),
            processes: place.options(),
            runtime_mode: Arc::new(move || mode),
            callbacks: Some(person.clone()),
            ripgrep: "rg".into(),
            extensions: None,
            sandbox: Arc::new(move || current.lock().unwrap().clone()),
        })
        .await
        .unwrap();
        Self {
            place,
            person,
            saved,
            tools,
            _owner: owner,
        }
    }
    async fn exec(&self, command: &str, yield_ms: u64) -> Result<Value, Error> {
        let input = serde_json::json!({"command": command, "yield_time_ms": yield_ms});
        let output = self.tools.execute("exec_command", input, context()).await?;
        let ToolOutput::Text(text) = output else {
            panic!("expected text")
        };
        Ok(serde_json::from_str(&text).unwrap())
    }
    fn asked(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.person.asked.lock().unwrap())
    }
}

#[tokio::test]
async fn a_blocked_command_asks_and_runs_again_once_allowed() {
    if !supported() {
        return;
    }
    let chat = Chat::new(RuntimeMode::ApprovalRequired, &[true, true, true, false]).await;
    let command = "echo saved > ../neighbour/new.txt";
    let output = chat.exec(command, 10000).await.unwrap();
    assert_eq!(output["process"]["exitCode"], 0, "{output}");
    assert!(output["process"].get("sandbox").is_none());
    // The agent hears that it ran twice, and what happened the first time.
    let earlier = output["earlier_run"].as_str();
    let earlier = earlier.expect("the first run");
    assert!(
        earlier.contains("again from the start") && earlier.contains("ermission denied"),
        "{earlier}"
    );
    let asked = chat.asked();
    assert_eq!(asked[0].0, "exec_command");
    assert_eq!(asked[1].0, "sandbox");
    assert_eq!(asked[1].1["allow"], "write");
    assert_eq!(asked[1].1["path"], chat.place.neighbour.to_str().unwrap());
    assert_eq!(asked[1].1["command"], command);
    let reason = asked[1].1["reason"].as_str().unwrap();
    assert!(reason.contains("new.txt"), "{reason}");
    assert_eq!(asked.len(), 2);

    // Once was once: the next command is blocked again, and a no is final.
    let output = chat.exec(command, 10000).await.unwrap();
    assert_ne!(output["process"]["exitCode"], 0);
    let message = output["process"]["sandbox"]["message"].as_str().unwrap();
    assert!(message.ends_with("It was not allowed."), "{message}");

    // A saved permission needs no question.
    chat.asked();
    chat.person.answers.lock().unwrap().extend([true]);
    chat.saved.lock().unwrap().as_mut().unwrap().allowed = vec![SavedGrant {
        grant: SandboxGrant::Write {
            path: chat.place.neighbour.clone(),
        },
        command: None,
    }];
    let output = chat.exec(command, 10000).await.unwrap();
    assert_eq!(output["process"]["exitCode"], 0, "{output}");
    assert_eq!(chat.asked().len(), 1, "only the command itself");
}

#[tokio::test]
async fn a_command_blocked_after_its_call_returned_is_asked_about_next_time() {
    if !supported() {
        return;
    }
    let chat = Chat::new(RuntimeMode::ApprovalRequired, &[true, true, true]).await;
    let command = "sleep 1; echo late > ../neighbour/late.txt";
    let output = chat.exec(command, 0).await.unwrap();
    assert_eq!(output["process"]["status"], "running");
    // The agent hears why when the command ends, not only that it did.
    let mut heard = None;
    for _ in 0..200 {
        heard = chat.place.notices.0.lock().unwrap().pop();
        if heard.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let why = heard.expect("a notice").blocked.expect("a reason");
    assert!(
        why.contains("late.txt") && why.contains("Run the same command again"),
        "{why}"
    );
    let id = output["process"]["id"].clone();
    let input = serde_json::json!({"process_id": id, "timeout_ms": 10000});
    let output = chat.tools.execute("wait_process", input, context()).await;
    let ToolOutput::Text(text) = output.unwrap() else {
        panic!("expected text")
    };
    assert!(text.contains("Run the same command again"), "{text}");
    assert_eq!(chat.asked().len(), 1);
    let output = chat.exec(command, 10000).await.unwrap();
    assert_eq!(output["process"]["exitCode"], 0, "{output}");
    let tools: Vec<_> = chat.asked().into_iter().map(|(tool, _)| tool).collect();
    assert_eq!(tools, ["exec_command", "sandbox"]);
}

#[tokio::test]
async fn full_access_and_a_switched_off_sandbox_run_as_before() {
    let full = Chat::new(RuntimeMode::FullAccess, &[]).await;
    let off = Chat::new(RuntimeMode::ApprovalRequired, &[true]).await;
    *off.saved.lock().unwrap() = None;
    for (chat, questions) in [(full, 0), (off, 1)] {
        let command = "echo free > ../neighbour/free.txt";
        let output = chat.exec(command, 10000).await.unwrap();
        assert_eq!(output["process"]["exitCode"], 0, "{output}");
        assert_eq!(chat.asked().len(), questions);
    }
}
