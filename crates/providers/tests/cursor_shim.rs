//! Execute the production JavaScript shim with a synthetic SDK. A shell shim
//! cannot catch Node dropping buffered stdout during process.exit().
use std::process::Stdio;

struct SessionFixture {
    dir: tempfile::TempDir,
}
impl SessionFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("node_modules/@cursor/sdk");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"type":"module","exports":"./index.mjs"}"#,
        )
        .unwrap();
        std::fs::write(
            package.join("index.mjs"),
            include_str!("fixtures/fake-cursor-sdk.mjs"),
        )
        .unwrap();
        let source = std::env::var_os("ZUSE_CURSOR_TEST_SHIM")
            .map(|path| std::fs::read_to_string(path).unwrap())
            .unwrap_or_else(|| include_str!("../src/cursor/shim.mjs").to_owned());
        std::fs::write(dir.path().join("shim.mjs"), source).unwrap();
        Self { dir }
    }
    async fn start(
        &self,
        prompt: &str,
        resume: bool,
    ) -> (
        tokio::process::Child,
        tokio::process::ChildStdin,
        tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    ) {
        self.start_with_mcp(prompt, resume, serde_json::Value::Null)
            .await
    }
    async fn start_with_mcp(
        &self,
        prompt: &str,
        resume: bool,
        mcp: serde_json::Value,
    ) -> (
        tokio::process::Child,
        tokio::process::ChildStdin,
        tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    ) {
        self.spawn(prompt, resume, mcp, false).await
    }
    async fn spawn(
        &self,
        prompt: &str,
        resume: bool,
        mcp: serde_json::Value,
        native_only: bool,
    ) -> (
        tokio::process::Child,
        tokio::process::ChildStdin,
        tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    ) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let mut child = tokio::process::Command::new("node")
            .arg(self.dir.path().join("shim.mjs"))
            .env("ZUSE_CURSOR_STATE_DIR", self.dir.path().join("state"))
            .env(
                "ZUSE_CURSOR_NATIVE_STEER_ONLY",
                if native_only { "1" } else { "0" },
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let frame = serde_json::json!({"op":"run","prompt":prompt,"cwd":self.dir.path(),"resume":resume.then_some("agent-fixture"),"mcp":mcp});
        stdin
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .unwrap();
        (child, stdin, lines)
    }
}
async fn frame(
    lines: &mut tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
) -> serde_json::Value {
    let line = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
        .await
        .expect("bounded frame")
        .unwrap()
        .expect("shim closed early");
    serde_json::from_str(&line).unwrap()
}
async fn finish(child: &mut tokio::process::Child, stdin: tokio::process::ChildStdin) {
    drop(stdin);
    tokio::time::timeout(std::time::Duration::from_secs(4), child.wait())
        .await
        .expect("bounded teardown")
        .unwrap();
}

#[tokio::test]
async fn recovery_refuses_to_modify_a_store_with_a_live_owner() {
    let fixture = SessionFixture::new();
    let (mut first, stdin, mut lines) = fixture.start("hang", false).await;
    assert_eq!(frame(&mut lines).await["ev"], "ready");
    assert_eq!(frame(&mut lines).await["ev"], "text");
    let (mut second, second_stdin, mut second_lines) = fixture.start("normal", true).await;
    let rejected = frame(&mut second_lines).await;
    assert_eq!(rejected["ev"], "fatal");
    assert!(
        rejected["message"]
            .as_str()
            .unwrap()
            .contains("still running in another process")
    );
    finish(&mut second, second_stdin).await;
    finish(&mut first, stdin).await;
    let (mut recovered, stdin, mut lines) = fixture.start("normal", true).await;
    assert_eq!(frame(&mut lines).await["ev"], "ready");
    assert_eq!(
        frame(&mut lines).await["text"],
        "retained-conversation-history"
    );
    assert_eq!(frame(&mut lines).await["status"], "finished");
    finish(&mut recovered, stdin).await;
}

#[tokio::test]
async fn uncheckpointed_user_text_survives_resume_without_replaying_the_turn() {
    let fixture = SessionFixture::new();
    let original = "uncheckpointed-remember TOKEN and append once to a file";
    let (mut child, stdin, mut lines) = fixture.start(original, false).await;
    assert_eq!(frame(&mut lines).await["ev"], "ready");
    assert_eq!(frame(&mut lines).await["status"], "error");
    finish(&mut child, stdin).await;
    let (mut child, stdin, mut lines) = fixture.start("what was my last token?", true).await;
    assert_eq!(frame(&mut lines).await["ev"], "ready");
    assert_eq!(frame(&mut lines).await["ev"], "text");
    assert_eq!(frame(&mut lines).await["status"], "finished");
    finish(&mut child, stdin).await;
    let (mut child, stdin, mut lines) = fixture.start("next explicit message", true).await;
    assert_eq!(frame(&mut lines).await["ev"], "ready");
    assert_eq!(frame(&mut lines).await["ev"], "text");
    assert_eq!(frame(&mut lines).await["status"], "finished");
    finish(&mut child, stdin).await;
    let store =
        std::fs::read_to_string(fixture.dir.path().join("state/by-agent/agent-fixture")).unwrap();
    let log =
        std::fs::read_to_string(std::path::Path::new(store.trim()).join("prompts.ndjson")).unwrap();
    let prompts: Vec<String> = log
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(prompts.len(), 3, "no automatic prompt replay");
    assert_eq!(prompts[0], original);
    assert!(prompts[1].contains(original));
    assert!(prompts[1].contains("do not rerun their tools or side effects"));
    assert!(prompts[1].contains("what was my last token?"));
    assert_eq!(
        prompts[2], "next explicit message",
        "already checkpointed context must not be duplicated"
    );
}

#[tokio::test]
async fn corrupt_interrupted_receipt_fails_before_sending_a_contextless_prompt() {
    let fixture = SessionFixture::new();
    let (mut child, stdin, mut lines) = fixture.start("normal", false).await;
    assert_eq!(frame(&mut lines).await["ev"], "ready");
    assert_eq!(frame(&mut lines).await["ev"], "text");
    assert_eq!(frame(&mut lines).await["status"], "finished");
    finish(&mut child, stdin).await;
    let store =
        std::fs::read_to_string(fixture.dir.path().join("state/by-agent/agent-fixture")).unwrap();
    let root = std::path::Path::new(store.trim());
    std::fs::write(root.join(".zuse-user-receipt.json"), "{\"version\":999}").unwrap();
    let (mut child, stdin, mut lines) = fixture.start("must not send", true).await;
    let error = frame(&mut lines).await;
    assert_eq!(error["status"], "error");
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("receipt is invalid")
    );
    finish(&mut child, stdin).await;
    assert_eq!(
        std::fs::read_to_string(root.join("prompts.ndjson"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}
