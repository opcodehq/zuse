use super::*;
use std::os::unix::fs::PermissionsExt;

const REFERENCE: &str = "op://Work/Kimi/credential";

/// A made-up `op`: `script` sees its arguments, and every run is counted.
struct Tool {
    dir: tempfile::TempDir,
    reader: Reader,
}

impl Tool {
    fn new(script: &str) -> Self {
        Self::with_timeout(script, Duration::from_secs(20))
    }
    fn with_timeout(script: &str, timeout: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("op");
        let reader = Reader::new(
            {
                let tool = tool.clone();
                move || tool.is_file().then(|| tool.clone())
            },
            timeout,
        );
        let this = Self { dir, reader };
        this.answers(script);
        this
    }
    fn answers(&self, script: &str) {
        let tool = self.dir.path().join("op");
        // A new file each time: one still running can't be overwritten.
        let next = self.dir.path().join("next");
        let runs = self.dir.path().join("runs");
        std::fs::write(
            &next,
            format!("#!/bin/sh\necho \"$@\" >> '{}'\n{script}\n", runs.display()),
        )
        .unwrap();
        std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(next, tool).unwrap();
    }
    fn runs(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("runs"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
    async fn read(&self, reference: &str) -> Result<String, SecretProblem> {
        let reference = secret_reference::parse(reference).unwrap()?;
        self.reader
            .read(reference, false)
            .await
            .map(|value| value.to_string())
    }
}

#[tokio::test]
async fn a_value_is_read_once_and_kept_as_it_is() {
    let tool = Tool::new("printf ' made up value '");
    assert_eq!(tool.read(REFERENCE).await.unwrap(), " made up value ");
    assert_eq!(tool.read(REFERENCE).await.unwrap(), " made up value ");
    assert_eq!(
        tool.runs(),
        ["read --cache=false --no-newline op://Work/Kimi/credential"]
    );
}

#[tokio::test]
async fn the_account_is_an_argument_and_not_part_of_the_reference() {
    let tool = Tool::new("printf value");
    tool.read("op://Work/Kimi/key?account=example.1password.com")
        .await
        .unwrap();
    assert_eq!(
        tool.runs(),
        ["read --cache=false --no-newline --account=example.1password.com op://Work/Kimi/key"]
    );
}

#[tokio::test]
async fn a_value_that_was_read_is_hidden_in_chats() {
    let tool = Tool::new("printf 'made-up-long-value\\n'");
    assert!(!tool.reader.seen.contains("made-up-long-value"));
    tool.read(REFERENCE).await.unwrap();
    assert!(tool.reader.seen.contains("made-up-long-value"));
}

#[tokio::test]
async fn a_failure_is_not_remembered() {
    let tool = Tool::new(
        "echo '[ERROR] error initializing client: authorization prompt dismissed' >&2; exit 1",
    );
    assert_eq!(tool.read(REFERENCE).await, Err(SecretProblem::Locked));
    tool.answers("printf unlocked");
    assert_eq!(tool.read(REFERENCE).await.unwrap(), "unlocked");
}

#[tokio::test]
async fn a_check_asks_again_and_replaces_the_held_value() {
    let tool = Tool::new("printf old");
    tool.read(REFERENCE).await.unwrap();
    tool.answers("printf new");
    let reference = secret_reference::parse(REFERENCE).unwrap().unwrap();
    tool.reader.read(reference, true).await.unwrap();
    assert_eq!(tool.read(REFERENCE).await.unwrap(), "new");
}

#[tokio::test]
async fn callers_waiting_for_one_unlock_share_its_answer() {
    let tool = Tool::new("sleep 0.2; printf shared");
    let (one, two) = tokio::join!(tool.read(REFERENCE), tool.read(REFERENCE));
    assert_eq!(
        (one.unwrap(), two.unwrap()),
        ("shared".into(), "shared".into())
    );
    assert_eq!(tool.runs().len(), 1);
}

#[tokio::test]
async fn a_caller_that_gives_up_does_not_cancel_the_approval() {
    let tool = Tool::new("sleep 0.3; printf approved");
    let gave_up = tokio::time::timeout(Duration::from_millis(50), tool.read(REFERENCE)).await;
    assert!(gave_up.is_err());
    assert_eq!(tool.read(REFERENCE).await.unwrap(), "approved");
    assert_eq!(tool.runs().len(), 1);
}

#[tokio::test]
async fn a_tool_that_hangs_times_out() {
    let tool = Tool::with_timeout("sleep 60", Duration::from_millis(200));
    assert_eq!(tool.read(REFERENCE).await, Err(SecretProblem::TimedOut));
}

#[tokio::test]
async fn a_missing_tool_and_an_empty_field_say_so() {
    let tool = Tool::new("printf ' '");
    assert_eq!(tool.read(REFERENCE).await, Err(SecretProblem::Empty));
    std::fs::remove_file(tool.dir.path().join("op")).unwrap();
    assert_eq!(tool.read(REFERENCE).await, Err(SecretProblem::NotInstalled));
}

#[test]
fn messages_tell_the_problems_apart() {
    use SecretProblem::*;
    for (message, problem) in [
        ("error initializing client: authorization timeout", Locked),
        (
            "error initializing client: connecting to desktop app timed out, make sure it is installed, running and CLI integration is enabled",
            Locked,
        ),
        (
            "error initializing client: cannot connect to 1Password app, make sure it is running",
            Locked,
        ),
        (
            "You are not currently signed in. Please run `op signin --help` for instructions",
            SignedOut,
        ),
        (
            "No accounts configured for use with 1Password CLI.",
            SignedOut,
        ),
        (
            "failed to re-initialize service account session - (401) (Unauthorized)",
            SignedOut,
        ),
        (
            "multiple accounts found. Use the `--account` flag or set the OP_ACCOUNT environment variable",
            SeveralAccounts,
        ),
        (
            "Authentication: (403) (Forbidden), You aren't authorized to access this resource.",
            NoAccess,
        ),
        (
            "could not read secret 'op://Work/Kimi/x': \"Kimi\" isn't an item in the \"Work\" vault",
            NotFound,
        ),
        (
            "\"Work\" isn't a vault in this account. Specify the vault with its ID or name.",
            NotFound,
        ),
        ("item 'Work/Kimi' does not have a field 'x'", NotFound),
        (
            "Unknown: (504) (Unknown), An unknown error occurred",
            Failed,
        ),
    ] {
        assert_eq!(
            problem_in(&format!("[ERROR] {message}")),
            problem,
            "{message}"
        );
    }
}
