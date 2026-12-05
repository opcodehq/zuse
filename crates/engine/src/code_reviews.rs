//! Durable device-local orchestration of the separately installed proprietary reviewer.
//! Never link its crates into this workspace or give reviewed source shell access here.
//! The reviewer publishes to GitHub through the device's `gh` login; Zuse keeps run state
//! and the live progress lines it prints (`review-stage:`, `review-step:`, `review-posted:`).
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt},
    process::Command,
    sync::Semaphore,
};
use tokio_util::sync::CancellationToken;
use zuse_protocol::code_review::*;

#[derive(Clone)]
pub struct CodeReviews(Arc<Inner>);
struct Inner {
    root: PathBuf,
    runs: Mutex<Vec<ReviewRun>>,
    cancel: Mutex<HashMap<String, CancellationToken>>,
    slots: Semaphore,
    executable: PathBuf,
}
/// Runs kept per device; the oldest finished runs are pruned automatically.
const HISTORY: usize = 60;
/// Progress lines kept on a run while it is active.
const ACTIVITY: usize = 6;
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
fn save(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    use std::io::Write;
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing artifact directory")?)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
pub fn canonical_pr(input: &str) -> Result<String> {
    let text = input.trim();
    ensure!(text.len() <= 300, "Pull request URL is too long");
    let (repository, number) = if let Some(path) = text.strip_prefix("https://github.com/") {
        let parts: Vec<_> = path.trim_end_matches('/').split('/').collect();
        ensure!(
            parts.len() == 4 && parts[2] == "pull",
            "Use a GitHub pull request URL or owner/repo#123"
        );
        (format!("{}/{}", parts[0], parts[1]), parts[3])
    } else {
        let (r, n) = text
            .split_once('#')
            .context("Use a GitHub pull request URL or owner/repo#123")?;
        (r.to_owned(), n)
    };
    let parts: Vec<_> = repository.split('/').collect();
    ensure!(
        parts.len() == 2
            && parts.iter().all(|p| !p.is_empty()
                && !p.starts_with('-')
                && *p != "."
                && *p != ".."
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))),
        "Invalid GitHub repository"
    );
    let number: u64 = number.parse().context("Invalid pull request number")?;
    ensure!(number > 0, "Invalid pull request number");
    Ok(format!("https://github.com/{repository}/pull/{number}"))
}
impl CodeReviews {
    pub fn new(data: &Path) -> Self {
        let executable = std::env::var_os("ZUSE_REVIEW_EXECUTABLE")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".cargo/bin/zuse-review"))
                    .filter(|p| p.is_file())
            })
            .unwrap_or_else(|| PathBuf::from("zuse-review"));
        Self::with_executable(data, executable)
    }
    fn with_executable(data: &Path, executable: PathBuf) -> Self {
        let root = data.join("code-reviews");
        let mut runs = vec![];
        if private_dir(&root).is_ok()
            && let Ok(entries) = std::fs::read_dir(&root)
        {
            for entry in entries.flatten().take(500) {
                let path = entry.path().join("run.json");
                if std::fs::metadata(&path).is_ok_and(|m| m.len() < 64_000)
                    && let Ok(bytes) = std::fs::read(&path)
                    && let Ok(mut run) = serde_json::from_slice::<ReviewRun>(&bytes)
                {
                    if uuid::Uuid::parse_str(&run.id).is_err() {
                        continue;
                    }
                    if run.stage.active() {
                        run.stage = ReviewStage::Incomplete;
                        run.error = Some("Zuse restarted before the review finished.".into());
                        run.activity.clear();
                        run.updated_at = now();
                        let _ = save(&path, &run);
                    }
                    runs.push(run);
                }
            }
        }
        runs.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        runs.truncate(HISTORY);
        Self(Arc::new(Inner {
            root,
            runs: Mutex::new(runs),
            cancel: Mutex::new(HashMap::new()),
            slots: Semaphore::new(1),
            executable,
        }))
    }
    pub async fn setup(&self) -> Value {
        let probe = async {
            let mut child = Command::new(&self.0.executable)
                .arg("--version")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()?;
            let mut bytes = vec![];
            child
                .stdout
                .take()
                .unwrap()
                .take(4096)
                .read_to_end(&mut bytes)
                .await?;
            let status = child.wait().await?;
            Ok::<_, std::io::Error>((
                status.success(),
                String::from_utf8_lossy(&bytes)
                    .trim()
                    .chars()
                    .take(120)
                    .collect::<String>(),
            ))
        };
        match tokio::time::timeout(std::time::Duration::from_secs(5), probe).await {
            Ok(Ok((true, version)))
                if version
                    .strip_prefix("zuse-review ")
                    .and_then(zuse_protocol::version_triple)
                    .is_some_and(|v| v >= (0, 3, 0)) =>
            {
                json!({"installed":true,"version":version})
            }
            _ => {
                json!({"installed":false,"version":null,"message":"Zuse Review isn't installed on this device yet."})
            }
        }
    }
    fn dir(&self, id: &str) -> Result<PathBuf> {
        ensure!(uuid::Uuid::parse_str(id).is_ok(), "Invalid review ID");
        Ok(self.0.root.join(id))
    }
    pub fn list(&self) -> Vec<ReviewRun> {
        self.0.runs.lock().unwrap().clone()
    }
    pub fn get(&self, id: &str) -> Result<Value> {
        let run = self
            .list()
            .into_iter()
            .find(|r| r.id == id)
            .context("Review not found")?;
        let path = self.dir(id)?.join("report.json");
        let report = if matches!(run.stage, ReviewStage::Complete | ReviewStage::Incomplete)
            && std::fs::metadata(&path).is_ok_and(|m| m.len() <= 4_000_000)
        {
            Some(serde_json::from_slice::<Value>(&std::fs::read(path)?)?)
        } else {
            None
        };
        Ok(json!({"run":run,"report":report}))
    }
    fn update(&self, id: &str, change: impl FnOnce(&mut ReviewRun)) -> Result<()> {
        let mut runs = self.0.runs.lock().unwrap();
        let run = runs
            .iter_mut()
            .find(|r| r.id == id)
            .context("Review not found")?;
        let mut next = run.clone();
        change(&mut next);
        next.updated_at = now();
        if let Err(error) = save(&self.dir(id)?.join("run.json"), &next) {
            next.stage = ReviewStage::Incomplete;
            next.error=Some("The latest review state could not be saved. Check device storage before rerunning.".into());
            *run = next;
            return Err(error);
        }
        *run = next;
        Ok(())
    }
    pub fn cancel(&self, id: &str) -> Result<()> {
        self.update(id, |r| {
            if r.stage.active() {
                r.stage = ReviewStage::Cancelled;
                r.error = None;
                r.activity.clear();
            }
        })?;
        if let Some(token) = self.0.cancel.lock().unwrap().get(id) {
            token.cancel();
        }
        Ok(())
    }
    pub fn existing(&self, request: &StartReview) -> Result<Option<ReviewRun>> {
        ensure!(
            uuid::Uuid::parse_str(&request.request_id).is_ok(),
            "Invalid request ID"
        );
        if let Some(r) = self.list().into_iter().find(|r| r.id == request.request_id) {
            ensure!(
                &r.request == request,
                "Request ID already belongs to another review"
            );
            return Ok(Some(r));
        }
        Ok(None)
    }
    pub fn start(&self, mut request: StartReview, home: PathBuf) -> Result<ReviewRun> {
        request.url = canonical_pr(&request.url)?;
        ensure!(
            request.model.as_ref().is_none_or(|m| !m.is_empty()
                && !m.starts_with('-')
                && m.len() <= 120
                && !m.chars().any(char::is_control)),
            "Invalid model selection"
        );
        if let Some(r) = self.existing(&request)? {
            return Ok(r);
        }
        let id = request.request_id.clone();
        let token = CancellationToken::new();
        let run = ReviewRun {
            id: id.clone(),
            request,
            stage: ReviewStage::Queued,
            created_at: now(),
            updated_at: now(),
            head: None,
            summary: None,
            findings: 0,
            error: None,
            activity: vec![],
            review_url: None,
        };
        {
            let mut runs = self.0.runs.lock().unwrap();
            if let Some(existing) = runs.iter().find(|r| r.id == id) {
                ensure!(
                    existing.request == run.request,
                    "Request ID already belongs to another review"
                );
                return Ok(existing.clone());
            }
            ensure!(
                runs.iter().filter(|r| r.stage.active()).count() < 8,
                "Review queue is full. Wait for a running review to finish."
            );
            while runs.len() >= HISTORY {
                let Some(index) = runs.iter().rposition(|r| !r.stage.active()) else {
                    break;
                };
                let old = runs.remove(index);
                if let Ok(dir) = self.dir(&old.id) {
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
            private_dir(&self.dir(&id)?)?;
            save(&self.dir(&id)?.join("run.json"), &run)?;
            self.0
                .cancel
                .lock()
                .unwrap()
                .insert(id.clone(), token.clone());
            runs.insert(0, run.clone());
        }
        let admitted = run.clone();
        let service = self.clone();
        tokio::spawn(async move {
            let result = service.execute(&run, home, token).await;
            if let Err(error) = result {
                let _ = service.update(&id, |r| {
                    if r.stage.active() {
                        r.stage = ReviewStage::Failed;
                        r.error = Some(error.to_string());
                        r.activity.clear();
                    }
                });
            }
            service.0.cancel.lock().unwrap().remove(&id);
        });
        Ok(admitted)
    }
    async fn execute(
        &self,
        run: &ReviewRun,
        home: PathBuf,
        cancel: CancellationToken,
    ) -> Result<()> {
        let _slot =
            tokio::select! {slot=self.0.slots.acquire()=>slot?,_=cancel.cancelled()=>return Ok(())};
        if cancel.is_cancelled() {
            return Ok(());
        }
        self.update(&run.id, |r| {
            if r.stage.active() {
                r.stage = ReviewStage::Fetching;
            }
        })?;
        let report = self.dir(&run.id)?.join("report.json");
        let cache = self.0.root.join("cache");
        let mut cmd = Command::new(&self.0.executable);
        cmd.current_dir(&self.0.root).env_clear();
        // Provider homes are resolved separately; engine credentials never enter the reviewer.
        for key in [
            "PATH",
            "HOME",
            "USER",
            "LOGNAME",
            "SHELL",
            "TMPDIR",
            "TEMP",
            "TMP",
            "LANG",
            "LC_ALL",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "SSH_AUTH_SOCK",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_HOST",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.args([
            "pr",
            &run.request.url,
            "--backend",
            run.request.backend.as_str(),
            "--format",
            "json",
            "--post",
            // Detection plus a fresh verifier per finding; large PRs need the room.
            "--agent-timeout-seconds",
            "1500",
            "--max-tool-calls",
            "48",
            "--account-home",
        ])
        .arg(home)
        .arg("--cache-dir")
        .arg(cache)
        .arg("--output")
        .arg(&report);
        if let Some(model) = &run.request.model {
            cmd.args(["--model", model]);
        }
        cmd.env_remove("REVIEW_BACKEND")
            .env_remove("REVIEW_MODEL")
            .env_remove("REVIEW_ENDPOINT")
            .env_remove("REVIEW_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY");
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .spawn()
            .context("Zuse Review isn't installed on this device.")?;
        let _group = ProcessGroup(child.id());
        let stderr = child
            .stderr
            .take()
            .context("Review progress channel unavailable")?;
        let service = self.clone();
        let id = run.id.clone();
        let last_error = Arc::new(Mutex::new(None::<String>));
        let error_sink = last_error.clone();
        let progress = async move {
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Some(line) = lines.next_line().await? {
                match parse_progress(&line) {
                    Some(Progress::Error(text)) => *error_sink.lock().unwrap() = Some(text),
                    Some(event) => {
                        let _ = service.update(&id, |r| {
                            if r.stage.active() {
                                apply_progress(r, event);
                            }
                        });
                    }
                    None => {}
                }
            }
            Ok::<_, std::io::Error>(())
        };
        let wait = async {
            let (status, progress) = tokio::join!(child.wait(), progress);
            progress?;
            Ok::<_, anyhow::Error>(status?)
        };
        let status = tokio::select! {result=tokio::time::timeout(std::time::Duration::from_secs(1800),wait)=>result.context("The review took too long and was stopped.")??, _=cancel.cancelled()=>{let _=child.kill().await;let _=child.wait().await;return Ok(());}};
        let reason = last_error.lock().unwrap().clone();
        let output = std::fs::metadata(&report)
            .ok()
            .filter(|m| m.len() <= 4_000_000)
            .and_then(|_| std::fs::read(&report).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let Some(output) = output else {
            anyhow::bail!(
                "{}",
                reason.unwrap_or_else(|| "The reviewer stopped without a result. Check `gh auth status` and your subscription login on this device.".into())
            );
        };
        validate_report(&output, status.code())?;
        let complete = output["status"] == "complete";
        self.update(&run.id, |r| {
            if !r.stage.active() {
                return;
            }
            r.activity.clear();
            r.head = output
                .pointer("/snapshot/head")
                .and_then(Value::as_str)
                .map(str::to_owned);
            r.summary = output["summary"].as_str().map(str::to_owned);
            r.findings = output["findings"].as_array().map_or(0, Vec::len);
            r.stage = if complete {
                ReviewStage::Complete
            } else {
                ReviewStage::Incomplete
            };
            r.error =
                if !complete {
                    Some(reason.clone().unwrap_or_else(|| {
                        "The review didn't finish, so nothing was posted.".into()
                    }))
                } else if status.code() != Some(0) {
                    Some(format!(
                        "Reviewed, but couldn't post to GitHub: {}",
                        reason.clone().unwrap_or_else(|| "unknown error".into())
                    ))
                } else {
                    None
                };
        })?;
        Ok(())
    }
}
enum Progress {
    Stage(ReviewStage),
    Step(String),
    Posted(String),
    Error(String),
}
fn bounded(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}
fn parse_progress(line: &str) -> Option<Progress> {
    if let Some(stage) = line.strip_prefix("review-stage: ") {
        return Some(Progress::Stage(match stage.trim() {
            "fetching" => ReviewStage::Fetching,
            "reviewing" => ReviewStage::Reviewing,
            "verifying" => ReviewStage::Verifying,
            "posting" => ReviewStage::Posting,
            _ => return None,
        }));
    }
    if let Some(text) = line.strip_prefix("review-step: ") {
        let text = bounded(text, 200);
        return (!text.is_empty()).then_some(Progress::Step(text));
    }
    if let Some(url) = line.strip_prefix("review-posted: ") {
        let url = url.trim();
        return (url.starts_with("https://github.com/")
            && url.len() <= 300
            && !url.chars().any(|c| c.is_whitespace() || c.is_control()))
        .then(|| Progress::Posted(url.to_owned()));
    }
    line.strip_prefix("error: ")
        .map(|text| Progress::Error(bounded(text, 300)))
}
fn apply_progress(run: &mut ReviewRun, event: Progress) {
    match event {
        Progress::Stage(stage) => run.stage = stage,
        Progress::Step(text) => {
            if run.activity.last() != Some(&text) {
                run.activity.push(text);
            }
            let excess = run.activity.len().saturating_sub(ACTIVITY);
            run.activity.drain(..excess);
        }
        Progress::Posted(url) => run.review_url = Some(url),
        Progress::Error(_) => {}
    }
}
/// Exit 0: complete and posted. Exit 2: incomplete. Any other exit with a complete
/// report means the review finished but publishing failed.
fn validate_report(output: &Value, code: Option<i32>) -> Result<()> {
    ensure!(
        output["schema_version"] == 1
            && output["mode"] == "live"
            && output["summary"].is_string()
            && output["findings"].is_array(),
        "The reviewer returned a report this version of Zuse can't read. Update Zuse Review."
    );
    let complete = match output["status"].as_str() {
        Some("complete") => true,
        Some("incomplete") => false,
        _ => anyhow::bail!("Review report has no completion state"),
    };
    ensure!(
        match code {
            Some(0) => complete,
            Some(2) => !complete,
            _ => true,
        },
        "Review completion disagrees with the reviewer's exit status"
    );
    ensure!(
        !complete || output.pointer("/quality/complete") == Some(&json!(true)),
        "The reviewer didn't finish verifying its findings"
    );
    Ok(())
}
struct ProcessGroup(Option<u32>);
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(id) = self.0 {
            unsafe {
                libc::kill(-(id as i32), libc::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> StartReview {
        StartReview {
            request_id: uuid::Uuid::new_v4().to_string(),
            url: "owner/repo#7".into(),
            backend: ReviewBackend::Codex,
            account_id: None,
            model: None,
        }
    }
    #[test]
    fn urls_are_canonical_and_reject_command_options_and_external_hosts() {
        assert_eq!(
            canonical_pr("owner/repo#7").unwrap(),
            "https://github.com/owner/repo/pull/7"
        );
        for value in [
            "https://evil.test/o/r/pull/7",
            "--post",
            "owner/../repo#1",
            "https://github.com/o/r/pull/7?token=secret",
            "https://github.com/o/r/pull/0",
        ] {
            assert!(canonical_pr(value).is_err(), "{value}");
        }
    }
    #[test]
    fn report_completion_requires_a_live_verified_report_and_matching_exit() {
        let mut output = json!({"schema_version":1,"mode":"live","summary":"Review","status":"complete","findings":[],"quality":{"complete":true}});
        validate_report(&output, Some(0)).unwrap();
        // Complete but publishing failed.
        validate_report(&output, Some(1)).unwrap();
        assert!(validate_report(&output, Some(2)).is_err());
        output["quality"]["complete"] = false.into();
        assert!(validate_report(&output, Some(0)).is_err());
        output["mode"] = "replay".into();
        assert!(validate_report(&output, Some(2)).is_err());
    }
    #[test]
    fn progress_lines_update_stage_activity_and_review_link() {
        let mut run = ReviewRun {
            id: "x".into(),
            request: request(),
            stage: ReviewStage::Fetching,
            created_at: 0,
            updated_at: 0,
            head: None,
            summary: None,
            findings: 0,
            error: None,
            activity: vec![],
            review_url: None,
        };
        for line in [
            "review-stage: reviewing",
            "review-step: Reading src/lib.rs",
            "review-step: Reading src/lib.rs",
            "review: Codex subscription turn 1",
            "review-posted: https://github.com/o/r/pull/7#pullrequestreview-1",
            "review-posted: https://evil.test/x",
        ] {
            if let Some(event) = parse_progress(line) {
                apply_progress(&mut run, event);
            }
        }
        assert_eq!(run.stage, ReviewStage::Reviewing);
        assert_eq!(run.activity, vec!["Reading src/lib.rs".to_owned()]);
        assert_eq!(
            run.review_url.as_deref(),
            Some("https://github.com/o/r/pull/7#pullrequestreview-1")
        );
        for i in 0..20 {
            apply_progress(&mut run, Progress::Step(format!("step {i}")));
        }
        assert_eq!(run.activity.len(), ACTIVITY);
        assert_eq!(run.activity.last().unwrap(), "step 19");
        assert!(matches!(parse_progress("error: no gh"), Some(Progress::Error(e)) if e == "no gh"));
    }
    #[cfg(unix)]
    fn fixture(root: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let file = root.join("review-fixture");
        std::fs::write(&file, format!("#!/usr/bin/env python3\n{body}")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        file
    }
    async fn finished(service: &CodeReviews, id: &str) -> ReviewRun {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let run = service.list().into_iter().find(|r| r.id == id).unwrap();
                if !run.stage.active() {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn runs_are_idempotent_persisted_and_use_the_explicit_subscription_profile() {
        let temp = tempfile::tempdir().unwrap();
        let program = fixture(
            temp.path(),
            r#"import sys,json
args=sys.argv
assert '--post' in args and args[args.index('--backend')+1]=='codex'
assert args[args.index('--account-home')+1].endswith('account-profile')
path=args[args.index('--output')+1]
print('review-stage: reviewing\nreview-step: Reading a.rs',file=sys.stderr,flush=True)
json.dump({'schema_version':1,'mode':'live','summary':'Checked source','status':'complete','snapshot':{'head':'a'*40},'findings':[],'quality':{'complete':True}},open(path,'w'))
print('review-posted: https://github.com/owner/repo/pull/7#pullrequestreview-9',file=sys.stderr,flush=True)
"#,
        );
        let service = CodeReviews::with_executable(temp.path(), program);
        let mut req = request();
        let home = temp.path().join("account-profile");
        let run = service.start(req.clone(), home.clone()).unwrap();
        req.url = canonical_pr(&req.url).unwrap();
        assert_eq!(service.start(req.clone(), home.clone()).unwrap().id, run.id);
        assert_eq!(service.list().len(), 1);
        let completed = finished(&service, &run.id).await;
        assert_eq!(completed.stage, ReviewStage::Complete);
        assert_eq!(completed.head, Some("a".repeat(40)));
        assert_eq!(completed.error, None);
        assert!(completed.activity.is_empty());
        assert_eq!(
            completed.review_url.as_deref(),
            Some("https://github.com/owner/repo/pull/7#pullrequestreview-9")
        );
        req.backend = ReviewBackend::Claude;
        assert!(service.start(req, home).is_err());
        let restored = CodeReviews::with_executable(temp.path(), "unused".into());
        assert_eq!(restored.list().len(), 1);
        assert_eq!(
            restored.get(&run.id).unwrap()["report"]["summary"],
            "Checked source"
        );
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn a_finished_review_that_could_not_post_reports_why() {
        let temp = tempfile::tempdir().unwrap();
        let program = fixture(
            temp.path(),
            r#"import sys,json
args=sys.argv
path=args[args.index('--output')+1]
json.dump({'schema_version':1,'mode':'live','summary':'Checked','status':'complete','snapshot':{'head':'b'*40},'findings':[{}],'quality':{'complete':True}},open(path,'w'))
print('error: GitHub request failed (HTTP 403)',file=sys.stderr,flush=True)
sys.exit(1)
"#,
        );
        let service = CodeReviews::with_executable(temp.path(), program);
        let run = service.start(request(), temp.path().to_owned()).unwrap();
        let done = finished(&service, &run.id).await;
        assert_eq!(done.stage, ReviewStage::Complete);
        assert_eq!(done.findings, 1);
        assert_eq!(done.review_url, None);
        assert!(done.error.unwrap().contains("HTTP 403"));
        let program = fixture(
            temp.path(),
            "import sys\nprint('error: gh is not logged in',file=sys.stderr)\nsys.exit(1)\n",
        );
        let service = CodeReviews::with_executable(&temp.path().join("other"), program);
        let run = service.start(request(), temp.path().to_owned()).unwrap();
        let done = finished(&service, &run.id).await;
        assert_eq!(done.stage, ReviewStage::Failed);
        assert_eq!(done.error.as_deref(), Some("gh is not logged in"));
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_and_restart_never_become_completed_reviews() {
        let temp = tempfile::tempdir().unwrap();
        let program = fixture(
            temp.path(),
            &format!(
                "import time,os\nopen({:?},'w').write(str(os.getpid()))\ntime.sleep(60)\n",
                temp.path().join("pid").to_string_lossy()
            ),
        );
        let service = CodeReviews::with_executable(temp.path(), program);
        let first = service.start(request(), temp.path().to_owned()).unwrap();
        let second = service.start(request(), temp.path().to_owned()).unwrap();
        service.cancel(&second.id).unwrap();
        assert_eq!(
            service.get(&second.id).unwrap()["run"]["stage"],
            "cancelled"
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !temp.path().join("pid").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pid: i32 = std::fs::read_to_string(temp.path().join("pid"))
            .unwrap()
            .parse()
            .unwrap();
        let restored = CodeReviews::with_executable(temp.path(), "unused".into());
        assert_eq!(
            restored.get(&first.id).unwrap()["run"]["stage"],
            "incomplete"
        );
        service.cancel(&first.id).unwrap();
        finished(&service, &first.id).await;
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(service.get(&first.id).unwrap()["run"]["stage"], "cancelled");
    }
}
