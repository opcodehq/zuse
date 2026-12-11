//! Explicit, bounded output snapshots uploaded with renewable runtime authority.
use crate::Authority;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
};
use tokio::sync::watch;
use zuse_protocol::{cloud::CloudRuntimeBootstrap, publications as wire};

pub const PUBLISH: &str = "PublishOutput";
pub const LIST: &str = "ListPublications";
pub const UNPUBLISH: &str = "UnpublishOutput";
pub const LIST_PREVIEWS: &str = "ListPreviews";
pub const CONFIGURE_PREVIEW: &str = "ConfigurePreview";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublishRequest {
    pub selected_path: String,
    pub publication_id: String,
    pub request_id: String,
    pub name: String,
}
#[derive(Clone)]
pub struct RuntimePublisher {
    authority: Authority,
    credentials: watch::Receiver<CloudRuntimeBootstrap>,
    identity: (String, String, i64),
    checkout: PathBuf,
}
impl RuntimePublisher {
    pub fn new(
        authority: Authority,
        credentials: watch::Receiver<CloudRuntimeBootstrap>,
        checkout: PathBuf,
    ) -> Self {
        let boot = credentials.borrow().clone();
        Self {
            authority,
            credentials,
            identity: (
                boot.workspace_id,
                boot.zuse_account_id,
                boot.runtime_generation,
            ),
            checkout,
        }
    }
    async fn post(&self, suffix: &[&str], body: &Value) -> Result<Value> {
        let boot = self.bootstrap()?;
        self.authority
            .post(&boot.workspace_id, suffix, &boot.runtime_credential, body)
            .await
            .map_err(explain)
    }
    fn bootstrap(&self) -> Result<CloudRuntimeBootstrap> {
        ensure!(
            self.credentials.has_changed().is_ok(),
            "Publication supervisor closed; reconnect the computer"
        );
        let boot = self.credentials.borrow().clone();
        ensure!(
            (
                boot.workspace_id.clone(),
                boot.zuse_account_id.clone(),
                boot.runtime_generation
            ) == self.identity
                && boot.runtime_credential_expires_at > crate::now_ms(),
            "Publication runtime identity expired; reconnect the computer"
        );
        Ok(boot)
    }
    pub async fn handle(&self, method: &str, params: Value) -> Result<Value> {
        match method {
            LIST_PREVIEWS => {
                let boot = self.bootstrap()?;
                self.authority
                    .get(
                        &boot.workspace_id,
                        &["runtime", "previews", "startup"],
                        &boot.runtime_credential,
                    )
                    .await
                    .map_err(explain)
            }
            CONFIGURE_PREVIEW => {
                self.post(&["runtime", "previews", "configure"], &params)
                    .await
            }
            LIST => {
                let boot = self.bootstrap()?;
                self.authority
                    .get(
                        &boot.workspace_id,
                        &["runtime", "publications"],
                        &boot.runtime_credential,
                    )
                    .await
                    .map_err(explain)
            }
            UNPUBLISH => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Request {
                    publication_id: String,
                    request_id: String,
                    expected_revision: i64,
                }
                let request: Request = serde_json::from_value(params)?;
                ensure!(
                    !request.publication_id.is_empty() && !request.request_id.is_empty(),
                    "Publication and request IDs are required"
                );
                self.post(&["runtime", "publications", &request.publication_id, "unpublish"], &json!({"requestId":request.request_id,"expectedRevision":request.expected_revision})).await
            }
            PUBLISH => self.publish(serde_json::from_value(params)?).await,
            _ => anyhow::bail!("Unknown publication operation"),
        }
    }
    pub async fn publish(&self, request: PublishRequest) -> Result<Value> {
        ensure!(
            !request.request_id.is_empty()
                && !request.publication_id.is_empty()
                && !request.name.trim().is_empty(),
            "Publication name, publicationId and stable requestId are required"
        );
        let checkout = self.checkout.clone();
        let selected = request.selected_path.clone();
        let snapshot =
            tokio::task::spawn_blocking(move || Snapshot::capture(&checkout, &selected)).await??;
        let file_count = snapshot.files.len();
        let size_bytes: u64 = snapshot.files.iter().map(|file| file.spec.size).sum();
        let begin = wire::BeginRequest {
            publication_id: request.publication_id.clone(),
            request_id: request.request_id.clone(),
            name: request.name,
            files: snapshot.files.iter().map(|f| f.spec.clone()).collect(),
        };
        let response: wire::BeginResponse = serde_json::from_value(
            self.post(
                &["runtime", "publications", "begin"],
                &serde_json::to_value(begin)?,
            )
            .await?,
        )?;
        ensure!(
            response.publication.id == request.publication_id
                && response.publication.source_workspace_id == self.identity.0
                && !response.version_id.is_empty(),
            "Publication response identity mismatch"
        );
        ensure!(
            response.publication.visibility == wire::Visibility::Private,
            "Make this publication private in account sharing controls before publishing replacement output"
        );
        let mut uploaded = BTreeSet::new();
        for upload in response.uploads {
            ensure!(
                uploaded.insert(upload.path.clone()),
                "Publication upload manifest contains duplicates"
            );
            let file = snapshot
                .files
                .iter()
                .find(|f| f.spec.path == upload.path)
                .context("Publication upload manifest contains an unknown file")?;
            let url = reqwest::Url::parse(&upload.url).context("Invalid publication upload URL")?;
            let loopback = url.host_str().is_some_and(|h| {
                h == "localhost"
                    || h.parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            });
            ensure!(
                (url.scheme() == "https" || (url.scheme() == "http" && loopback))
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none(),
                "Invalid publication upload URL"
            );
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(120))
                .build()?;
            let mut put = client.put(url);
            for (name, value) in upload.headers {
                ensure!(
                    matches!(
                        name.to_ascii_lowercase().as_str(),
                        "content-type"
                            | "content-length"
                            | "if-none-match"
                            | "x-amz-checksum-sha256"
                            | "x-amz-content-sha256"
                    ),
                    "Unexpected publication upload header"
                );
                if name.eq_ignore_ascii_case("content-length") {
                    ensure!(
                        value == file.bytes.len().to_string(),
                        "Publication upload length mismatch"
                    );
                }
                if name.eq_ignore_ascii_case("if-none-match") {
                    ensure!(value == "*", "Publication uploads must be immutable");
                    continue;
                }
                put = put.header(name, value);
            }
            let status = put
                .header(reqwest::header::IF_NONE_MATCH, "*")
                .body(file.bytes.clone())
                .send()
                .await
                .map_err(|_| {
                    anyhow::anyhow!(
                        "Publication upload interrupted; retry with the same requestId to resume"
                    )
                })?
                .status();
            ensure!(
                status.is_success() || status == reqwest::StatusCode::PRECONDITION_FAILED,
                "Publication upload failed ({status}) after {} of {file_count} files; retry with the same requestId",
                uploaded.len() - 1
            );
        }
        // Uploads always use captured bytes. Refuse to commit if the selected output changed.
        tokio::task::spawn_blocking(move || snapshot.verify()).await??;
        let mut result = self
            .post(
                &["runtime", "publications", "commit"],
                &serde_json::to_value(wire::CommitRequest {
                    publication_id: request.publication_id,
                    version_id: response.version_id,
                    request_id: request.request_id,
                })?,
            )
            .await?;
        if let Some(object) = result.as_object_mut() {
            object.insert(
                "progress".into(),
                json!({"phase":"published","files":file_count,"sizeBytes":size_bytes}),
            );
        }
        Ok(result)
    }
}
fn explain(error: anyhow::Error) -> anyhow::Error {
    let code = error.to_string();
    let hint = match code.as_str() {
        "invalid_preview_request_id" => "Preview serviceId and requestId must be lowercase UUIDs",
        "invalid_preview_configuration" => {
            "Use a foreground startup command of at most 4096 characters and a relative checkout directory without traversal"
        }
        "preview_service_not_found" => {
            "Start the app, wait for preview discovery and call list_previews to choose its serviceId"
        }
        "preview_revision_conflict" => {
            "Preview settings changed; call list_previews and retry with its current revision and a new requestId"
        }
        "preview_idempotency_conflict" => {
            "This requestId belongs to different preview settings; use a new UUID requestId"
        }
        "publications_disabled" | "publications_unavailable" => {
            "Durable publishing is unavailable on this server; contact the account administrator"
        }
        "invalid_publication_id" => {
            "publicationId and requestId must be lowercase UUIDs; generate unique UUIDs and retry"
        }
        "publication_private_required" | "publication_public_update_requires_private" => {
            "Use account sharing controls to make this publication private before publishing a replacement"
        }
        "publication_idempotency_conflict" => {
            "This requestId already belongs to different output; use a new UUID requestId for a new snapshot"
        }
        "publication_revision_conflict" => {
            "The publication changed; list publications and retry with its current revision and a new requestId"
        }
        "publication_quota_exceeded" => {
            "Publication storage quota exceeded; remove unused publications or choose a smaller output"
        }
        "publication_size_limit" => {
            "Choose an output with at most 128 files, 32 MiB per file and 256 MiB total"
        }
        "publication_verification_busy" => {
            "Publication verification is busy; retry shortly with the same publicationId and requestId"
        }
        "publication_upload_incomplete" => {
            "Upload is incomplete; retry with the same requestId to resume"
        }
        "publication_upload_checksum_mismatch" => {
            "Uploaded output failed verification; rebuild and publish using a new requestId"
        }
        "publication_manifest_invalid" | "invalid_publication_manifest" => {
            "Publication manifest was rejected; use UUID publicationId/requestId and a regular output file or directory"
        }
        "publication_workspace_mismatch" => "This publication belongs to another cloud computer",
        "publication_edit_required" => "Publication access requires edit permission",
        _ => return error,
    };
    anyhow::anyhow!("{hint}")
}
struct Snapshot {
    root: PathBuf,
    selected: String,
    files: Vec<SnapshotFile>,
}
struct SnapshotFile {
    source: PathBuf,
    spec: wire::FileSpec,
    bytes: Vec<u8>,
}
fn excluded(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with('.')
        || matches!(
            lower.as_str(),
            "node_modules"
                | "env"
                | "__pycache__"
                | "target"
                | "secrets"
                | "credentials"
                | "private"
                | "bun.lock"
                | "bun.lockb"
                | "cargo.lock"
                | "package-lock.json"
                | "pnpm-lock.yaml"
        )
        || lower.starts_with("env.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".map")
        || lower.ends_with(".tsbuildinfo")
        || lower.contains("secret")
        || lower.contains("credential")
}
fn checked_relative(selected: &str) -> Result<PathBuf> {
    let path = Path::new(selected);
    ensure!(
        !selected.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_))),
        "Select an explicit file or output directory relative to the checkout; traversal and the checkout root are not allowed"
    );
    ensure!(
        path.components()
            .all(|c| !excluded(&c.as_os_str().to_string_lossy())),
        "Selected output contains a private or metadata path"
    );
    Ok(path.to_path_buf())
}
#[cfg(unix)]
pub(crate) fn open_beneath(root: &Path, relative: &Path) -> Result<File> {
    use std::{
        ffi::CString,
        os::fd::{AsRawFd, FromRawFd},
        os::unix::fs::OpenOptionsExt,
    };
    let mut parent = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)?;
    let components: Vec<_> = relative.components().collect();
    for (i, component) in components.iter().enumerate() {
        let name = CString::new(component.as_os_str().as_encoded_bytes())?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK
                    | if i + 1 < components.len() {
                        libc::O_DIRECTORY
                    } else {
                        0
                    },
            )
        };
        ensure!(
            fd >= 0,
            "Output changed or contains a symlink; rebuild and retry"
        );
        parent = unsafe { File::from_raw_fd(fd) };
    }
    Ok(parent)
}
#[cfg(not(unix))]
fn open_beneath(_: &Path, _: &Path) -> Result<File> {
    anyhow::bail!("Publishing requires a cloud computer")
}
impl Snapshot {
    fn capture(root: &Path, selected: &str) -> Result<Self> {
        let selected_path = checked_relative(selected)?;
        let root = root.canonicalize()?;
        let mut snapshot = Self {
            root,
            selected: selected.into(),
            files: Vec::new(),
        };
        let file = open_beneath(&snapshot.root, &selected_path)?;
        let is_dir = file.metadata()?.is_dir();
        let prefix = if is_dir {
            selected_path.clone()
        } else {
            selected_path
                .parent()
                .unwrap_or(Path::new(""))
                .to_path_buf()
        };
        let mut queue = vec![selected_path];
        let mut total = 0u64;
        while let Some(relative) = queue.pop() {
            let mut file = open_beneath(&snapshot.root, &relative)?;
            let metadata = file.metadata()?;
            if metadata.is_dir() {
                for entry in std::fs::read_dir(snapshot.root.join(&relative))? {
                    let entry = entry?;
                    if !excluded(&entry.file_name().to_string_lossy()) {
                        queue.push(relative.join(entry.file_name()));
                        ensure!(
                            queue.len() + snapshot.files.len() <= 512,
                            "Output has too many entries; select a smaller output directory"
                        );
                    }
                }
                ensure!(
                    queue.len() + snapshot.files.len() <= 512,
                    "Output has too many entries; select a smaller output directory"
                );
                continue;
            }
            ensure!(
                metadata.is_file(),
                "Output contains a special file; only regular files can be published"
            );
            ensure!(
                snapshot.files.len() < 128 && metadata.len() <= 32 * 1024 * 1024,
                "Publication exceeds 128 files or 32 MiB per file"
            );
            let mut bytes = Vec::new();
            file.by_ref()
                .take(32 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            total += bytes.len() as u64;
            ensure!(
                bytes.len() <= 32 * 1024 * 1024 && total <= 256 * 1024 * 1024,
                "Publication exceeds 32 MiB per file or 256 MiB total"
            );
            let path = relative
                .strip_prefix(&prefix)?
                .to_str()
                .context("Output filenames must be UTF-8")?
                .to_owned();
            ensure!(
                path.len() <= 512
                    && !path.contains(['\\', '%', '?', '#'])
                    && !path.chars().any(char::is_control),
                "Output filenames must be at most 512 bytes and cannot contain control characters, backslashes, %, ? or #"
            );
            let content_type = match Path::new(&path).extension().and_then(|e| e.to_str()) {
                Some("html") => "text/html; charset=utf-8",
                Some("css") => "text/css",
                Some("js" | "mjs") => "text/javascript",
                Some("json") => "application/json",
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                Some("jpg" | "jpeg") => "image/jpeg",
                Some("txt") => "text/plain; charset=utf-8",
                Some("pdf") => "application/pdf",
                _ => "application/octet-stream",
            }
            .into();
            snapshot.files.push(SnapshotFile {
                source: relative,
                spec: wire::FileSpec {
                    path,
                    sha256: format!("{:x}", Sha256::digest(&bytes)),
                    size: bytes.len() as u64,
                    content_type,
                },
                bytes,
            });
        }
        ensure!(
            !snapshot.files.is_empty(),
            "Selected output has no publishable files"
        );
        snapshot.files.sort_by(|a, b| a.spec.path.cmp(&b.spec.path));
        Ok(snapshot)
    }
    fn verify(&self) -> Result<()> {
        let latest = Self::capture(&self.root, &self.selected)?;
        ensure!(
            latest.files.len() == self.files.len()
                && latest
                    .files
                    .iter()
                    .zip(&self.files)
                    .all(|(a, b)| a.source == b.source && a.spec.sha256 == b.spec.sha256),
            "Output changed during upload; rebuild and publish with a new requestId"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_rejects_root_traversal_and_symlinks_and_excludes_private_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("dist")).unwrap();
        std::fs::write(root.path().join("dist/index.html"), b"hello").unwrap();
        std::fs::write(root.path().join("dist/.env"), b"TOKEN=secret").unwrap();
        std::fs::write(root.path().join("dist/key.pem"), b"secret").unwrap();
        for selection in ["", ".", "dist/../dist", "/tmp", "dist/.env"] {
            assert!(
                Snapshot::capture(root.path(), selection).is_err(),
                "{selection}"
            );
        }
        let snapshot = Snapshot::capture(root.path(), "dist").unwrap();
        assert_eq!(snapshot.files.len(), 1);
        assert_eq!(snapshot.files[0].spec.path, "index.html");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("index.html", root.path().join("dist/link.html")).unwrap();
            assert!(Snapshot::capture(root.path(), "dist").is_err());
        }
    }
    #[test]
    fn oversized_file_and_many_file_outputs_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        File::create(root.path().join("large.bin"))
            .unwrap()
            .set_len(32 * 1024 * 1024 + 1)
            .unwrap();
        assert!(Snapshot::capture(root.path(), "large.bin").is_err());
        std::fs::create_dir(root.path().join("dist")).unwrap();
        for i in 0..129 {
            std::fs::write(root.path().join(format!("dist/{i}.txt")), b"small").unwrap();
        }
        assert!(Snapshot::capture(root.path(), "dist").is_err());
    }
    #[test]
    fn mutation_or_added_files_after_snapshot_prevents_commit() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("dist")).unwrap();
        let file = root.path().join("dist/index.html");
        std::fs::write(&file, b"first").unwrap();
        let snapshot = Snapshot::capture(root.path(), "dist").unwrap();
        std::fs::write(&file, b"other").unwrap();
        assert_eq!(snapshot.files[0].bytes, b"first");
        assert!(snapshot.verify().is_err());
        std::fs::write(&file, b"first").unwrap();
        std::fs::write(root.path().join("dist/new.html"), b"new").unwrap();
        assert!(snapshot.verify().is_err());
    }
    #[tokio::test]
    async fn transport_snapshots_conditional_uploads_and_uses_renewed_credentials() {
        use axum::{
            Json, Router,
            extract::State,
            http::{HeaderMap, StatusCode},
            routing::{post, put},
        };
        use std::sync::{Arc, Mutex};
        #[derive(Clone)]
        struct Api {
            origin: String,
            source: PathBuf,
            mutate: bool,
            redirect: bool,
            calls: Arc<Mutex<Vec<String>>>,
        }
        async fn begin(
            State(api): State<Api>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) -> Json<Value> {
            assert_eq!(headers["authorization"], "Bearer renewed");
            assert_eq!(body["files"][0]["path"], "index.html");
            api.calls.lock().unwrap().push("begin".into());
            Json(
                json!({"publication":{"id":"site","name":"Site","url":"https://site.example","visibility":"private","state":"uploading","revision":1,"versionId":null,"sourceWorkspaceId":"workspace"},"versionId":"version","uploads":[{"path":"index.html","url":format!("{}/object",api.origin),"headers":{"content-type":"text/html","content-length":"8","if-none-match":"*"}}]}),
            )
        }
        async fn upload(
            State(api): State<Api>,
            headers: HeaderMap,
            body: axum::body::Bytes,
        ) -> axum::response::Response {
            use axum::response::IntoResponse;
            assert_eq!(headers["if-none-match"], "*");
            assert_eq!(headers.get_all("if-none-match").iter().count(), 1);
            assert!(!headers.contains_key("authorization"));
            assert_eq!(&body[..], b"snapshot");
            api.calls.lock().unwrap().push("put".into());
            if api.mutate {
                std::fs::write(&api.source, b"modified").unwrap();
            }
            if api.redirect {
                return axum::response::Response::builder()
                    .status(StatusCode::TEMPORARY_REDIRECT)
                    .header("location", format!("{}/unexpected", api.origin))
                    .body(axum::body::Body::empty())
                    .unwrap();
            }
            StatusCode::PRECONDITION_FAILED.into_response()
        }
        async fn commit(
            State(api): State<Api>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) -> Json<Value> {
            assert_eq!(headers["authorization"], "Bearer renewed");
            assert_eq!(body["requestId"], "stable");
            api.calls.lock().unwrap().push("commit".into());
            Json(json!({"id":"site","url":"https://site.example","visibility":"private"}))
        }
        for (mutate, redirect) in [(false, false), (true, false), (false, true)] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("index.html");
            std::fs::write(&source, b"snapshot").unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let calls = Arc::new(Mutex::new(Vec::new()));
            let state = Api {
                origin: origin.clone(),
                source,
                mutate,
                redirect,
                calls: calls.clone(),
            };
            let app = Router::new()
                .route(
                    "/v1/cloud/workspaces/workspace/runtime/publications/begin",
                    post(begin),
                )
                .route(
                    "/v1/cloud/workspaces/workspace/runtime/publications/commit",
                    post(commit),
                )
                .route("/object", put(upload))
                .route(
                    "/unexpected",
                    put(|State(api): State<Api>| async move {
                        api.calls.lock().unwrap().push("redirected".into());
                        StatusCode::OK
                    }),
                )
                .with_state(state);
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let mut bootstrap: CloudRuntimeBootstrap = serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"chat","initialSessionId":"session","runtimeCredential":"first","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+60_000,"gatewayUrl":"wss://api.test.example","gatewayProtocol":"fixture","rpcProtocol":"zuse-rpc-v1","sealedTranscriptKey":"fixture"})).unwrap();
            bootstrap.workspace_id = "workspace".into();
            bootstrap.runtime_credential = "old".into();
            bootstrap.runtime_credential_expires_at = crate::now_ms() + 60_000;
            let (credentials, updates) = watch::channel(bootstrap.clone());
            let publisher = RuntimePublisher::new(
                Authority::new(&origin).unwrap(),
                updates,
                root.path().to_path_buf(),
            );
            bootstrap.runtime_credential = "renewed".into();
            credentials.send_replace(bootstrap);
            let result = publisher.handle(PUBLISH, json!({"publicationId":"site","requestId":"stable","name":"Site","selectedPath":"index.html"})).await;
            assert_eq!(result.is_err(), mutate || redirect);
            assert_eq!(
                *calls.lock().unwrap(),
                if mutate || redirect {
                    vec!["begin", "put"]
                } else {
                    vec!["begin", "put", "commit"]
                }
            );
            server.abort();
        }
    }
}
