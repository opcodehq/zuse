//! Durable device-local orchestration of the proprietary reviewer, which release packages
//! ship as its own executable beside Zuse's (see `bundled_reviewer`). Never link its crates
//! into this workspace or give reviewed source shell access here.
//! The reviewer runs on the user's subscription and reads the PR through the device's `gh`
//! login, then writes the verified GitHub review to a plan file instead of posting it. Zuse
//! posts that plan through Zuse Cloud, which writes it as the Zuse GitHub App. Zuse keeps
//! run state and the live progress lines the reviewer prints (`review-stage:`, `review-step:`).
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError, Weak},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt},
    process::Command,
    sync::Semaphore,
};
use tokio_util::sync::CancellationToken;
use zuse_protocol::code_review::{plan::ReviewPlan, *};

pub mod publish;
pub use publish::{NotPosted, Publisher};
/// Largest plan the reviewer may hand over (50 comments of at most 16 KiB plus the body).
const PLAN_LIMIT: u64 = 2_000_000;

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
/// The reviewer release packages ship beside Zuse's own executables
/// (`scripts/package.py`): `Zuse.app/Contents/MacOS` and Linux `libexec/` hold
/// it next to `zuse` and `zuse-server`; on Windows `zuse.exe` sits at the top
/// with helpers in `libexec\`.
fn bundled_reviewer(exe: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "zuse-review.exe"
    } else {
        "zuse-review"
    };
    let dir = exe.parent()?;
    [dir.join(name), dir.join("libexec").join(name)]
        .into_iter()
        .find(|p| p.is_file())
}

/// Live services by root. Opening a service recovers interrupted runs, so a root
/// must never be opened again while a service in this process still owns it.
static OPEN: LazyLock<Mutex<HashMap<PathBuf, Weak<Inner>>>> = LazyLock::new(Default::default);

impl CodeReviews {
    /// The one service for `data`. Every request and every open workspace on this
    /// device shares it; running reviews keep it alive.
    pub fn shared(data: &Path) -> Self {
        let key = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(inner) = open.get(&key).and_then(Weak::upgrade) {
            return Self(inner);
        }
        open.retain(|_, inner| inner.strong_count() > 0);
        let service = Self::open(data);
        open.insert(key, Arc::downgrade(&service.0));
        service
    }
    fn open(data: &Path) -> Self {
        let executable = std::env::var_os("ZUSE_REVIEW_EXECUTABLE")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| bundled_reviewer(&exe))
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".cargo/bin/zuse-review"))
                    .filter(|p| p.is_file())
            })
            .unwrap_or_else(|| PathBuf::from("zuse-review"));
        Self::with_executable(data, executable)
    }
    pub(crate) fn with_executable(data: &Path, executable: PathBuf) -> Self {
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
    /// A run with its findings decided here, so clients render them without reading the report.
    pub fn get(&self, id: &str) -> Result<ReviewDetail> {
        let run = self
            .list()
            .into_iter()
            .find(|r| r.id == id)
            .context("Review not found")?;
        let path = self.dir(id)?.join("report.json");
        let findings = if matches!(run.stage, ReviewStage::Complete | ReviewStage::Incomplete)
            && std::fs::metadata(&path).is_ok_and(|m| m.len() <= 4_000_000)
        {
            let report = serde_json::from_slice::<Value>(&std::fs::read(path)?)?;
            report_findings(&report, run.posted_findings.as_deref())
        } else {
            vec![]
        };
        Ok(ReviewDetail {
            headline: headline(run.summary.as_deref().unwrap_or_default()),
            findings,
            run,
        })
    }
    /// The reviewer's own words for each finding, keyed by ID, for the agent that fixes
    /// them. Untrusted text: quote it as data.
    pub(crate) fn candidates(&self, id: &str) -> HashMap<String, Value> {
        let report = self
            .dir(id)
            .ok()
            .map(|dir| dir.join("report.json"))
            .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.len() <= 4_000_000))
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_default();
        report["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| Some((f["id"].as_str()?.to_owned(), f["candidate"].clone())))
            .collect()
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
    pub fn start(
        &self,
        request: StartReview,
        home: PathBuf,
        publish: Publisher,
    ) -> Result<ReviewRun> {
        self.admit(request, home, publish, false)
    }
    /// [`Self::start`] for a review nobody asked for by hand.
    pub(crate) fn start_automatic(
        &self,
        request: StartReview,
        home: PathBuf,
        publish: Publisher,
    ) -> Result<ReviewRun> {
        self.admit(request, home, publish, true)
    }
    fn admit(
        &self,
        mut request: StartReview,
        home: PathBuf,
        publish: Publisher,
        automatic: bool,
    ) -> Result<ReviewRun> {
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
            unresolved: 0,
            error: None,
            activity: vec![],
            review_url: None,
            posted_findings: None,
            review_key: None,
            automatic,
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
                !runs
                    .iter()
                    .any(|r| r.stage.active()
                        && r.request.url.eq_ignore_ascii_case(&run.request.url)),
                "This pull request is already being reviewed."
            );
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
            let result = service.execute(&run, home, publish, token).await;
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
        publish: Publisher,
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
        let plan = self.dir(&run.id)?.join("plan.json");
        let _ = std::fs::remove_file(&plan);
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
        .arg(&report)
        .arg("--publish-plan")
        .arg(&plan);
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
        // Exit 0 with a complete report: the review is verified and ready to post.
        let posted = if complete && status.code() == Some(0) {
            let ready = std::fs::metadata(&plan)
                .ok()
                .filter(|m| m.len() <= PLAN_LIMIT)
                .and_then(|_| std::fs::read(&plan).ok())
                .and_then(|bytes| serde_json::from_slice::<ReviewPlan>(&bytes).ok())
                // The contract Zuse Cloud enforces too; a plan that breaks it isn't posted.
                .filter(|ready| ready.validate().is_ok());
            // Record what goes to GitHub before the plan is gone: it decides which findings
            // can have a thread and the issue count, the same number the check reports.
            let recorded = ready.as_ref().map(|ready| {
                let ids = ready.posted_findings().map(str::to_owned).collect();
                let key = ready.key.clone();
                self.update(&run.id, |r| {
                    if r.stage.active() {
                        r.stage = ReviewStage::Posting;
                        r.posted_findings = Some(ids);
                        r.review_key = Some(key);
                        apply_progress(r, Progress::Step("Posting as the Zuse GitHub app".into()));
                    }
                })
            });
            let _ = std::fs::remove_file(&plan);
            recorded.transpose()?;
            match ready {
                Some(ready) => Some(tokio::select! {
                    result = publish(ready) => result,
                    _ = cancel.cancelled() => return Ok(()),
                }),
                None => Some(Err(NotPosted::NoPlan)),
            }
        } else if complete {
            // Complete, but the reviewer couldn't prepare it to post.
            Some(Err(NotPosted::Unprepared(reason.clone())))
        } else {
            None
        };
        self.update(&run.id, |r| {
            if !r.stage.active() {
                return;
            }
            r.activity.clear();
            r.head = output
                .pointer("/snapshot/head")
                .and_then(Value::as_str)
                .map(str::to_owned);
            r.unresolved = output["scorecard"]["unresolved"]
                .as_u64()
                .unwrap_or_default() as usize;
            r.summary = output["summary"].as_str().map(str::to_owned);
            if !complete {
                // An incomplete review posts nothing.
                r.posted_findings = Some(vec![]);
            }
            r.findings = match &r.posted_findings {
                Some(ids) => ids.len(),
                None => report_findings(&output, None)
                    .iter()
                    .filter(|f| f.posted)
                    .count(),
            };
            r.stage = if complete {
                ReviewStage::Complete
            } else {
                ReviewStage::Incomplete
            };
            r.error =
                match &posted {
                    None => Some(reason.clone().unwrap_or_else(|| {
                        "The review didn't finish, so nothing was posted.".into()
                    })),
                    Some(Ok(url)) => {
                        r.review_url = Some(url.clone());
                        None
                    }
                    Some(Err(why)) => Some(why.to_string()),
                };
        })?;
        Ok(())
    }
}
/// The report's findings, worst first. `posted` is the run's record of the IDs handed to
/// GitHub; without one, Medium-or-worse counts as posted (the reviewer's rule).
fn report_findings(report: &Value, posted: Option<&[String]>) -> Vec<ReviewFinding> {
    let mut findings: Vec<ReviewFinding> = report["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let id = f["id"].as_str()?;
            let candidate = &f["candidate"];
            let location = &candidate["location"];
            let start_line = u32::try_from(location["start_line"].as_u64()?).ok()?;
            let end_line = location["end_line"]
                .as_u64()
                .and_then(|e| u32::try_from(e).ok())
                .unwrap_or(start_line)
                .max(start_line);
            let severity = FindingSeverity::parse(candidate["severity"].as_str().unwrap_or("low"));
            Some(ReviewFinding {
                id: id.to_owned(),
                title: candidate["title"].as_str().unwrap_or_default().to_owned(),
                severity,
                path: location["path"].as_str()?.to_owned(),
                side: if location["revision"] == "base" {
                    FindingSide::Old
                } else {
                    FindingSide::New
                },
                start_line,
                end_line,
                posted: match posted {
                    Some(ids) => ids.iter().any(|posted| posted == id),
                    None => severity <= FindingSeverity::Medium,
                },
            })
        })
        .collect();
    findings.sort_by_key(|f| f.severity);
    findings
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
        return publish::review_url(url.trim()).map(Progress::Posted);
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
/// Exit 0: complete, verified and the review plan written. Exit 2: incomplete. Any other
/// exit with a complete report means the review finished but couldn't be prepared to post.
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
    #[test]
    fn finds_the_reviewer_shipped_beside_zuse() {
        let name = if cfg!(windows) {
            "zuse-review.exe"
        } else {
            "zuse-review"
        };
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("zuse");
        assert_eq!(bundled_reviewer(&exe), None);
        // Windows: zuse.exe at the top, helpers in libexec.
        std::fs::create_dir(root.path().join("libexec")).unwrap();
        std::fs::write(root.path().join("libexec").join(name), b"").unwrap();
        assert_eq!(
            bundled_reviewer(&exe),
            Some(root.path().join("libexec").join(name))
        );
        // macOS and Linux: beside the executable, preferred.
        std::fs::write(root.path().join(name), b"").unwrap();
        assert_eq!(bundled_reviewer(&exe), Some(root.path().join(name)));
    }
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
            unresolved: 0,
            error: None,
            activity: vec![],
            review_url: None,
            posted_findings: None,
            review_key: None,
            automatic: false,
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
    /// A finished review: one finding per severity, one on the base side, one Medium the
    /// reviewer left out of the posted review (outside the diff), and one Low.
    fn sample_report() -> Value {
        let finding = |id: &str, severity: &str, revision: &str, start: u64, end: Value| {
            json!({"id":id,"candidate":{"title":format!("Title {id}"),"severity":severity,
                "location":{"path":"src/payments/retry.ts","start_line":start,"end_line":end,"revision":revision}}})
        };
        json!({"schema_version":1,"mode":"live","status":"complete","quality":{"complete":true},
        "summary":"Retries can double-charge customers.  The rest of the change is fine.",
        "snapshot":{"head":"d".repeat(40)},
        "findings":[
            finding("style-nit","low","head",9,json!(9)),
            finding("removed-guard","medium","base",4,json!(6)),
            finding("finding-retry","high","head",2,json!(3)),
            finding("outside-diff","medium","head",40,Value::Null),
            {"id":"no-location","candidate":{"title":"x","severity":"high"}},
        ]})
    }
    /// A valid review plan (the contract's golden fixture) with one inline comment per ID.
    fn plan_for(ids: &[&str]) -> Value {
        let mut plan: Value = serde_json::from_str(include_str!(
            "../../protocol/tests/fixtures/review-plan-v1.json"
        ))
        .unwrap();
        let comment = plan["review"]["comments"][1].clone();
        plan["review"]["comments"] = ids
            .iter()
            .map(|id| {
                let mut c = comment.clone();
                c["body"] = json!(format!("### Title\n\n{}", finding_marker_tag(id)));
                c
            })
            .collect();
        plan["check"]["findings"] = json!(ids.len());
        plan
    }
    /// The review the reviewer hands over: inline comments for the posted findings only.
    fn sample_plan() -> Value {
        plan_for(&["finding-retry", "removed-guard"])
    }
    /// Fake-runner lines that hand `plan` over at `--publish-plan`.
    fn hand_over(root: &Path, plan: &Value) -> String {
        let path = root.join("handed-plan.json");
        std::fs::write(&path, plan.to_string()).unwrap();
        format!(
            "import shutil,sys\nshutil.copy({:?},sys.argv[sys.argv.index('--publish-plan')+1])\n",
            path.to_string_lossy()
        )
    }
    #[test]
    fn findings_are_decided_from_the_report_and_the_posted_review() {
        let plan: ReviewPlan = serde_json::from_value(sample_plan()).unwrap();
        plan.validate().unwrap();
        let posted: Vec<String> = plan.posted_findings().map(str::to_owned).collect();
        assert_eq!(posted, ["finding-retry", "removed-guard"]);
        let found = report_findings(&sample_report(), Some(&posted));
        let rows: Vec<_> = found
            .iter()
            .map(|f| {
                (
                    f.id.as_str(),
                    f.severity,
                    f.side,
                    f.start_line,
                    f.end_line,
                    f.posted,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "finding-retry",
                    FindingSeverity::High,
                    FindingSide::New,
                    2,
                    3,
                    true
                ),
                (
                    "removed-guard",
                    FindingSeverity::Medium,
                    FindingSide::Old,
                    4,
                    6,
                    true
                ),
                // Medium, but the posted review has no comment for it: no thread on GitHub.
                (
                    "outside-diff",
                    FindingSeverity::Medium,
                    FindingSide::New,
                    40,
                    40,
                    false
                ),
                (
                    "style-nit",
                    FindingSeverity::Low,
                    FindingSide::New,
                    9,
                    9,
                    false
                ),
            ],
            "worst first; a finding without a location is dropped"
        );
        assert_eq!(found[0].title, "Title finding-retry");
        assert_eq!(found[0].path, "src/payments/retry.ts");
        // Runs from before the record: Medium-or-worse counts as posted, Low never does.
        let fallback: Vec<_> = report_findings(&sample_report(), None)
            .into_iter()
            .map(|f| (f.id, f.posted))
            .collect();
        assert_eq!(
            fallback,
            [
                ("finding-retry".to_owned(), true),
                ("removed-guard".to_owned(), true),
                ("outside-diff".to_owned(), true),
                ("style-nit".to_owned(), false),
            ]
        );
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn the_issue_count_is_what_was_posted_and_old_runs_fall_back_to_severity() {
        let temp = tempfile::tempdir().unwrap();
        let (report, plan) = (
            temp.path().join("sample-report"),
            temp.path().join("sample-plan"),
        );
        std::fs::write(&report, sample_report().to_string()).unwrap();
        std::fs::write(&plan, sample_plan().to_string()).unwrap();
        let program = fixture(
            temp.path(),
            &format!(
                "import sys,shutil\nargs=sys.argv\nshutil.copy({:?},args[args.index('--output')+1])\nshutil.copy({:?},args[args.index('--publish-plan')+1])\n",
                report.to_string_lossy(),
                plan.to_string_lossy()
            ),
        );
        let service = CodeReviews::with_executable(temp.path(), program);
        let (publish, plans) = publisher(Ok(
            "https://github.com/owner/repo/pull/7#pullrequestreview-3",
        ));
        let run = service
            .start(request(), temp.path().to_owned(), publish)
            .unwrap();
        let done = finished(&service, &run.id).await;
        assert_eq!(plans.lock().unwrap().len(), 1);
        assert_eq!(done.stage, ReviewStage::Complete);
        // Four findings in the report, two posted: the count matches the GitHub check.
        assert_eq!(done.findings, 2);
        assert_eq!(
            done.posted_findings.as_deref(),
            Some(&["finding-retry".to_owned(), "removed-guard".to_owned()][..])
        );
        let detail = service.get(&run.id).unwrap();
        assert_eq!(detail.headline, "Retries can double-charge customers.");
        assert_eq!(detail.findings.len(), 4);
        assert_eq!(
            detail.findings.iter().filter(|f| f.posted).count(),
            done.findings
        );
        let low = detail
            .findings
            .iter()
            .find(|f| f.id == "style-nit")
            .unwrap();
        assert!(!low.posted);
        // The wire shape the clients read.
        let wire = serde_json::to_value(&detail).unwrap();
        assert_eq!(
            wire["findings"][1],
            json!({"id":"removed-guard","title":"Title removed-guard","severity":"medium",
                "path":"src/payments/retry.ts","side":"old","startLine":4,"endLine":6,"posted":true})
        );
        assert!(
            wire.get("report").is_none(),
            "the raw report stays on the device"
        );

        // A run saved before the record existed reads with the severity rule.
        let path = service.dir(&run.id).unwrap().join("run.json");
        let mut saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        saved.as_object_mut().unwrap().remove("postedFindings");
        std::fs::write(&path, saved.to_string()).unwrap();
        let restored = CodeReviews::with_executable(temp.path(), "unused".into());
        let posted: Vec<_> = restored
            .get(&run.id)
            .unwrap()
            .findings
            .into_iter()
            .filter(|f| f.posted)
            .map(|f| f.id)
            .collect();
        assert_eq!(posted, ["finding-retry", "removed-guard", "outside-diff"]);
    }
    #[cfg(unix)]
    fn fixture(root: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let file = root.join("review-fixture");
        std::fs::write(&file, format!("#!/usr/bin/env python3\n{body}")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        file
    }
    /// Records each plan it is handed and answers with `result`.
    fn publisher(
        result: Result<&'static str, NotPosted>,
    ) -> (Publisher, Arc<Mutex<Vec<ReviewPlan>>>) {
        let plans = Arc::new(Mutex::new(Vec::new()));
        let seen = plans.clone();
        let publish: Publisher = Arc::new(move |plan| {
            seen.lock().unwrap().push(plan);
            let result = result.clone();
            Box::pin(async move { result.map(str::to_owned) })
        });
        (publish, plans)
    }
    fn unused() -> Publisher {
        Arc::new(|_| Box::pin(async { panic!("nothing should be posted") }))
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
            &(r#"import sys,json
args=sys.argv
assert '--post' not in args and args[args.index('--backend')+1]=='codex'
assert args[args.index('--account-home')+1].endswith('account-profile')
path=args[args.index('--output')+1]
print('review-stage: reviewing\nreview-step: Reading a.rs',file=sys.stderr,flush=True)
json.dump({'schema_version':1,'mode':'live','summary':'Checked source','status':'complete','snapshot':{'head':'a'*40},'findings':[],'quality':{'complete':True}},open(path,'w'))
"#
            .to_owned()
                + &hand_over(temp.path(), &plan_for(&[]))),
        );
        let service = CodeReviews::with_executable(temp.path(), program);
        let mut req = request();
        let home = temp.path().join("account-profile");
        let (publish, plans) = publisher(Ok(
            "https://github.com/owner/repo/pull/7#pullrequestreview-9",
        ));
        let run = service
            .start(req.clone(), home.clone(), publish.clone())
            .unwrap();
        req.url = canonical_pr(&req.url).unwrap();
        assert_eq!(
            service
                .start(req.clone(), home.clone(), publish.clone())
                .unwrap()
                .id,
            run.id
        );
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
        // The verified plan went to the App publisher, once, and isn't kept on disk.
        assert_eq!(
            *plans.lock().unwrap(),
            vec![serde_json::from_value::<ReviewPlan>(plan_for(&[])).unwrap()]
        );
        assert!(!service.dir(&run.id).unwrap().join("plan.json").exists());
        req.backend = ReviewBackend::Claude;
        assert!(service.start(req, home, publish).is_err());
        let restored = CodeReviews::with_executable(temp.path(), "unused".into());
        assert_eq!(restored.list().len(), 1);
        let detail = restored.get(&run.id).unwrap();
        assert_eq!(detail.headline, "Checked source");
        assert_eq!(detail.run.posted_findings, Some(vec![]));
        assert!(detail.findings.is_empty());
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
f=lambda i,s:{'id':i,'candidate':{'title':i,'severity':s,'location':{'path':'a.rs','start_line':1,'end_line':1,'revision':'head'}}}
json.dump({'schema_version':1,'mode':'live','summary':'Checked','status':'complete','snapshot':{'head':'b'*40},'findings':[f('m','medium'),f('l','low')],'quality':{'complete':True}},open(path,'w'))
print('error: GitHub request failed (HTTP 403)',file=sys.stderr,flush=True)
sys.exit(1)
"#,
        );
        let service = CodeReviews::with_executable(temp.path(), program);
        let run = service
            .start(request(), temp.path().to_owned(), unused())
            .unwrap();
        let done = finished(&service, &run.id).await;
        assert_eq!(done.stage, ReviewStage::Complete);
        // No plan was handed over, so the reviewer's rule decides: Medium counts, Low doesn't.
        assert_eq!(done.posted_findings, None);
        assert_eq!(done.findings, 1);
        assert_eq!(done.review_url, None);
        assert_eq!(
            done.error,
            Some(
                NotPosted::Unprepared(Some("GitHub request failed (HTTP 403)".into())).to_string()
            )
        );
        let program = fixture(
            temp.path(),
            "import sys\nprint('error: gh is not logged in',file=sys.stderr)\nsys.exit(1)\n",
        );
        let service = CodeReviews::with_executable(&temp.path().join("other"), program);
        let run = service
            .start(request(), temp.path().to_owned(), unused())
            .unwrap();
        let done = finished(&service, &run.id).await;
        assert_eq!(done.stage, ReviewStage::Failed);
        assert_eq!(done.error.as_deref(), Some("gh is not logged in"));
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn a_review_the_app_could_not_post_stays_complete_with_the_reason() {
        let temp = tempfile::tempdir().unwrap();
        let program = fixture(
            temp.path(),
            &(r#"import sys,json
args=sys.argv
f=lambda i:{'id':i,'candidate':{'title':i,'severity':'high','location':{'path':'a.rs','start_line':1}}}
json.dump({'schema_version':1,'mode':'live','summary':'Checked','status':'complete','snapshot':{'head':'c'*40},'findings':[f('a'),f('b')],'quality':{'complete':True}},open(args[args.index('--output')+1],'w'))
"#
            .to_owned()
                + &hand_over(temp.path(), &plan_for(&["a", "b"]))),
        );
        let service = CodeReviews::with_executable(temp.path(), program);
        let (publish, plans) = publisher(Err(NotPosted::NotInstalled));
        let run = service
            .start(request(), temp.path().to_owned(), publish)
            .unwrap();
        let done = finished(&service, &run.id).await;
        assert_eq!(plans.lock().unwrap().len(), 1);
        assert_eq!(done.stage, ReviewStage::Complete);
        assert_eq!(done.findings, 2);
        assert_eq!(done.review_url, None);
        assert_eq!(
            done.error.as_deref(),
            Some(NotPosted::NotInstalled.to_string().as_str())
        );
        assert!(done.error.unwrap().starts_with(
            "Reviewed, but couldn't post to GitHub: the Zuse GitHub app isn't installed"
        ));
        // A runner that exits cleanly without a plan is reported, not silently unposted.
        let program = fixture(
            temp.path(),
            "import sys,json\nargs=sys.argv\njson.dump({'schema_version':1,'mode':'live','summary':'S','status':'complete','findings':[],'quality':{'complete':True}},open(args[args.index('--output')+1],'w'))\n",
        );
        let service = CodeReviews::with_executable(&temp.path().join("old"), program);
        let run = service
            .start(request(), temp.path().to_owned(), unused())
            .unwrap();
        let done = finished(&service, &run.id).await;
        assert_eq!(done.stage, ReviewStage::Complete);
        assert_eq!(done.error, Some(NotPosted::NoPlan.to_string()));
        // So is a plan that breaks the contract: it never reaches the publisher.
        let program = fixture(
            temp.path(),
            &("import sys,json\nargs=sys.argv\njson.dump({'schema_version':1,'mode':'live','summary':'S','status':'complete','findings':[],'quality':{'complete':True}},open(args[args.index('--output')+1],'w'))\n".to_owned()
                + &hand_over(temp.path(), &json!({"version":1,"repository":"owner/repo","number":7}))),
        );
        let service = CodeReviews::with_executable(&temp.path().join("invalid"), program);
        let run = service
            .start(request(), temp.path().to_owned(), unused())
            .unwrap();
        let done = finished(&service, &run.id).await;
        assert_eq!(done.stage, ReviewStage::Complete);
        assert_eq!(done.posted_findings, None);
        assert_eq!(done.error, Some(NotPosted::NoPlan.to_string()));
    }
    /// Each request builds its own `EngineRpc`; that must not look like a restart.
    #[tokio::test]
    async fn requests_do_not_interrupt_a_running_review() {
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble(
            temp.path(),
            Arc::new(crate::HarnessRegistry::new()),
            zuse_protocol::HarnessId::Mock,
            None,
        )
        .unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let service = CodeReviews::shared(temp.path());
        let run = ReviewRun {
            id: id.clone(),
            request: request(),
            stage: ReviewStage::Reviewing,
            created_at: now(),
            updated_at: now(),
            head: None,
            summary: None,
            findings: 0,
            unresolved: 0,
            error: None,
            activity: vec![],
            review_url: None,
            posted_findings: None,
            review_key: None,
            automatic: false,
        };
        private_dir(&service.dir(&id).unwrap()).unwrap();
        let file = service.dir(&id).unwrap().join("run.json");
        save(&file, &run).unwrap();
        service.0.runs.lock().unwrap().push(run);
        drop(service);
        for _ in 0..2 {
            let reply = zuse_rpc::RpcService::handle(
                core.rpc_service().as_ref(),
                zuse_protocol::methods::LIST_CODE_REVIEWS,
                json!({}),
            )
            .await
            .unwrap();
            let zuse_rpc::RpcReply::Value(runs) = reply else {
                panic!("review list");
            };
            assert_eq!(runs[0]["stage"], "reviewing");
        }
        let saved: ReviewRun = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved.stage, ReviewStage::Reviewing);
        // Only a real restart, with no owner left, recovers the run.
        drop(core);
        let restarted = CodeReviews::shared(temp.path());
        assert_eq!(restarted.list()[0].stage, ReviewStage::Incomplete);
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
        let first = service
            .start(request(), temp.path().to_owned(), unused())
            .unwrap();
        // One review at a time per pull request.
        assert!(
            service
                .start(request(), temp.path().to_owned(), unused())
                .unwrap_err()
                .to_string()
                .contains("already being reviewed")
        );
        let second = service
            .start(
                StartReview {
                    url: "owner/repo#8".into(),
                    ..request()
                },
                temp.path().to_owned(),
                unused(),
            )
            .unwrap();
        service.cancel(&second.id).unwrap();
        assert_eq!(
            service.get(&second.id).unwrap().run.stage,
            ReviewStage::Cancelled
        );
        // The runner creates the file before writing its pid; wait for the number.
        let pid: i32 = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Ok(Ok(pid)) =
                    std::fs::read_to_string(temp.path().join("pid")).map(|text| text.parse())
                {
                    return pid;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let restored = CodeReviews::with_executable(temp.path(), "unused".into());
        assert_eq!(
            restored.get(&first.id).unwrap().run.stage,
            ReviewStage::Incomplete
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
        assert_eq!(
            service.get(&first.id).unwrap().run.stage,
            ReviewStage::Cancelled
        );
    }
}
