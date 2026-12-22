//! Preview settings and explicit, bounded output snapshots, served by the cloud
//! API with renewable runtime authority.
use crate::{Authority, authority::Pinned};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use tokio::sync::watch;
use zuse_protocol::{cloud::CloudRuntimeBootstrap, publications as wire};
use zuse_rpc::{RpcError, RpcReply, RpcService, methods};

const MAX_FILE: u64 = 32 * 1024 * 1024;

/// The name of the Intern a chat belongs to, if any, for "Made public by".
pub type InternNames = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub struct PublicationRpc {
    inner: Arc<dyn RpcService>,
    api: Pinned,
    checkout: PathBuf,
    interns: InternNames,
}
impl PublicationRpc {
    pub fn new(
        inner: Arc<dyn RpcService>,
        authority: Authority,
        credentials: watch::Receiver<CloudRuntimeBootstrap>,
        checkout: PathBuf,
        interns: InternNames,
    ) -> Arc<dyn RpcService> {
        Arc::new(Self {
            inner,
            api: Pinned::new(authority, credentials),
            checkout,
            interns,
        })
    }
    async fn call(&self, method: &str, mut params: Value) -> Result<Value> {
        let actor = params["chatId"]
            .as_str()
            .and_then(|chat| (self.interns)(chat));
        if let Some(object) = params.as_object_mut() {
            object.remove("targetDeviceId");
            object.remove("chatId");
        }
        match method {
            methods::LIST_PREVIEWS => {
                self.api
                    .call(&["runtime", "previews", "startup"], None)
                    .await
            }
            methods::CONFIGURE_PREVIEW => {
                self.api
                    .call(&["runtime", "previews", "configure"], Some(&params))
                    .await
            }
            methods::LIST_PUBLICATIONS => self.api.call(&["runtime", "publications"], None).await,
            methods::UNPUBLISH_OUTPUT => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Request {
                    publication_id: uuid::Uuid,
                    request_id: String,
                    expected_revision: i64,
                }
                let request: Request = serde_json::from_value(params)?;
                let id = request.publication_id.to_string();
                self.api
                    .call(
                        &["runtime", "publications", &id, "unpublish"],
                        Some(&json!({"requestId":request.request_id,"expectedRevision":request.expected_revision})),
                    )
                    .await
            }
            methods::SET_OUTPUT_VISIBILITY => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Request {
                    publication_id: uuid::Uuid,
                    request_id: String,
                    expected_revision: i64,
                    visibility: wire::Visibility,
                }
                let request: Request = serde_json::from_value(params)?;
                self.set_visibility(
                    &request.publication_id.to_string(),
                    wire::RuntimeVisibilityRequest {
                        request_id: request.request_id,
                        expected_revision: request.expected_revision,
                        visibility: request.visibility,
                        actor_name: actor,
                    },
                )
                .await
            }
            _ => self.publish(serde_json::from_value(params)?, actor).await,
        }
        .map_err(explain)
    }
    /// Switches one of this computer's publications through the server's
    /// shared visibility change, which also updates its Access policy.
    async fn set_visibility(
        &self,
        id: &str,
        request: wire::RuntimeVisibilityRequest,
    ) -> Result<Value> {
        self.api
            .call(
                &["runtime", "publications", id, "visibility"],
                Some(&serde_json::to_value(request)?),
            )
            .await
    }
    async fn publish(&self, request: PublishRequest, actor: Option<String>) -> Result<Value> {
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
            self.api
                .call(
                    &["runtime", "publications", "begin"],
                    Some(&serde_json::to_value(begin)?),
                )
                .await?,
        )?;
        ensure!(
            response.publication.id == request.publication_id
                && response.publication.source_workspace_id == self.api.workspace_id()
                && !response.version_id.is_empty(),
            "Publication response identity mismatch"
        );
        ensure!(
            response.publication.visibility == wire::Visibility::Private,
            "This publication is public; make it private with set_output_visibility before publishing replacement output"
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
            ensure!(
                crate::authority::secure_endpoint(&url) && url.fragment().is_none(),
                "Invalid publication upload URL"
            );
            // The runtime client never follows redirects or sends the runtime credential.
            let mut put = self
                .api
                .http()
                .put(url)
                .timeout(std::time::Duration::from_secs(120));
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
            .api
            .call(
                &["runtime", "publications", "commit"],
                Some(&serde_json::to_value(wire::CommitRequest {
                    publication_id: request.publication_id.clone(),
                    version_id: response.version_id,
                    request_id: request.request_id.clone(),
                })?),
            )
            .await?;
        // Every version is committed private; going public is a second,
        // separately receipted change. Its request ID follows from the
        // publish request's, so retrying the publish replays it.
        if request.visibility == Some(wire::Visibility::Public) {
            let committed: wire::Publication = serde_json::from_value(result.clone())?;
            if committed.visibility != wire::Visibility::Public {
                let request_id = uuid::Uuid::new_v5(
                    &uuid::Uuid::NAMESPACE_OID,
                    format!("zuse-publication-public:{}", request.request_id).as_bytes(),
                )
                .to_string();
                result = self
                    .set_visibility(
                        &request.publication_id,
                        wire::RuntimeVisibilityRequest {
                            request_id,
                            expected_revision: committed.revision,
                            visibility: wire::Visibility::Public,
                            actor_name: actor,
                        },
                    )
                    .await
                    .context("Published privately, but making it public failed; call set_output_visibility to retry")?;
            }
        }
        if let Some(object) = result.as_object_mut() {
            object.insert(
                "progress".into(),
                json!({"phase":"published","files":file_count,"sizeBytes":size_bytes}),
            );
        }
        Ok(result)
    }
}
#[async_trait::async_trait]
impl RpcService for PublicationRpc {
    async fn handle(&self, method: &str, params: Value) -> std::result::Result<RpcReply, RpcError> {
        if !matches!(
            method,
            methods::LIST_PREVIEWS
                | methods::CONFIGURE_PREVIEW
                | methods::PUBLISH_OUTPUT
                | methods::LIST_PUBLICATIONS
                | methods::UNPUBLISH_OUTPUT
                | methods::SET_OUTPUT_VISIBILITY
        ) {
            return self.inner.handle(method, params).await;
        }
        let value = self
            .call(method, params)
            .await
            .map_err(|error| RpcError::Failed(format!("{error:#}")))?;
        RpcReply::value(&value)
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishRequest {
    selected_path: String,
    publication_id: String,
    request_id: String,
    name: String,
    /// Private unless the agent asks for public.
    #[serde(default)]
    visibility: Option<wire::Visibility>,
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
            "This publication is public; call set_output_visibility with visibility private, publish the replacement, then make it public again if it should be"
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
        "publication_workspace_mismatch" => {
            "This publication belongs to another cloud computer; only the computer that published it can change it"
        }
        "publication_edit_required" => "Publication access requires edit permission",
        _ => return error,
    };
    anyhow::anyhow!("{hint}")
}
/// Open `relative` under `root` one component at a time, never following a
/// symlink or leaving `root`. An empty path opens `root` itself.
#[cfg(unix)]
pub(crate) fn open_beneath(root: &Path, relative: &Path) -> Result<File> {
    use std::{
        ffi::CString,
        os::fd::{AsRawFd, FromRawFd},
        os::unix::fs::OpenOptionsExt,
    };
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
        "Paths must be relative to the checkout without traversal"
    );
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
            "Path changed or contains a symlink; rebuild and retry"
        );
        parent = unsafe { File::from_raw_fd(fd) };
    }
    Ok(parent)
}
#[cfg(not(unix))]
pub(crate) fn open_beneath(_: &Path, _: &Path) -> Result<File> {
    anyhow::bail!("Publishing requires a cloud computer")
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
impl Snapshot {
    fn capture(root: &Path, selected: &str) -> Result<Self> {
        let selected_path = Path::new(selected);
        ensure!(
            selected_path.components().next().is_some()
                && selected_path.components().all(
                    |c| matches!(c, Component::Normal(name) if !excluded(&name.to_string_lossy()))
                ),
            "Select an explicit file or output directory relative to the checkout; traversal, private paths and the checkout root are not allowed"
        );
        let root = root.canonicalize()?;
        let prefix = if open_beneath(&root, selected_path)?.metadata()?.is_dir() {
            selected_path
        } else {
            selected_path.parent().unwrap_or(Path::new(""))
        };
        let mut files = Vec::new();
        let mut queue = vec![selected_path.to_path_buf()];
        let mut total = 0;
        while let Some(relative) = queue.pop() {
            let file = open_beneath(&root, &relative)?;
            let metadata = file.metadata()?;
            if metadata.is_dir() {
                for entry in std::fs::read_dir(root.join(&relative))? {
                    let name = entry?.file_name();
                    if !excluded(&name.to_string_lossy()) {
                        queue.push(relative.join(name));
                    }
                    ensure!(
                        queue.len() + files.len() <= 512,
                        "Output has too many entries; select a smaller output directory"
                    );
                }
                continue;
            }
            ensure!(
                metadata.is_file(),
                "Output contains a special file; only regular files can be published"
            );
            ensure!(files.len() < 128, "Publication exceeds 128 files");
            let mut bytes = Vec::new();
            file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
            total += bytes.len() as u64;
            ensure!(
                bytes.len() as u64 <= MAX_FILE && total <= 8 * MAX_FILE,
                "Publication exceeds 32 MiB per file or 256 MiB total"
            );
            let path = relative
                .strip_prefix(prefix)?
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
            files.push(SnapshotFile {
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
            !files.is_empty(),
            "Selected output has no publishable files"
        );
        files.sort_by(|a, b| a.spec.path.cmp(&b.spec.path));
        Ok(Self {
            root,
            selected: selected.into(),
            files,
        })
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
        std::os::unix::fs::symlink("index.html", root.path().join("dist/link.html")).unwrap();
        assert!(Snapshot::capture(root.path(), "dist").is_err());
    }
    #[test]
    fn oversized_file_and_many_file_outputs_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        File::create(root.path().join("large.bin"))
            .unwrap()
            .set_len(MAX_FILE + 1)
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
            response::IntoResponse,
            routing::{post, put},
        };
        use std::sync::Mutex;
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
            assert!(body.get("chatId").is_none());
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
            assert_eq!(headers.get_all("if-none-match").iter().count(), 1);
            assert_eq!(headers["if-none-match"], "*");
            assert!(!headers.contains_key("authorization"));
            assert_eq!(&body[..], b"snapshot");
            api.calls.lock().unwrap().push("put".into());
            if api.mutate {
                std::fs::write(&api.source, b"modified").unwrap();
            }
            if api.redirect {
                return (
                    StatusCode::TEMPORARY_REDIRECT,
                    [("location", format!("{}/unexpected", api.origin))],
                )
                    .into_response();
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
        struct Inner(Arc<Mutex<Vec<String>>>);
        #[async_trait::async_trait]
        impl RpcService for Inner {
            async fn handle(
                &self,
                method: &str,
                _: Value,
            ) -> std::result::Result<RpcReply, RpcError> {
                self.0.lock().unwrap().push(method.into());
                Ok(RpcReply::Value(Value::Null))
            }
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
            let (credentials, updates) = watch::channel(bootstrap.clone());
            let rpc = PublicationRpc::new(
                Arc::new(Inner(calls.clone())),
                Authority::new(&origin).unwrap(),
                updates,
                root.path().to_path_buf(),
                Arc::new(|_: &str| None),
            );
            bootstrap.runtime_credential = "renewed".into();
            credentials.send_replace(bootstrap);
            let result = rpc.handle(methods::PUBLISH_OUTPUT, json!({"publicationId":"site","requestId":"stable","name":"Site","selectedPath":"index.html","chatId":"chat","targetDeviceId":"runtime"})).await;
            assert_eq!(result.is_err(), mutate || redirect);
            rpc.handle("ListChats", json!({})).await.unwrap();
            assert_eq!(
                *calls.lock().unwrap(),
                if mutate || redirect {
                    vec!["begin", "put", "ListChats"]
                } else {
                    vec!["begin", "put", "commit", "ListChats"]
                }
            );
            server.abort();
        }
    }
    /// An Intern publishes straight to public: the version is committed
    /// private, then made public through the computer's own visibility route
    /// with a request ID derived from the publish request (so a retry
    /// replays it) and the Intern's name. It can switch it back, and the
    /// server's refusal for another computer's publication reads as such.
    #[tokio::test]
    async fn an_intern_makes_its_own_publication_public_and_private() {
        use axum::{
            Json, Router,
            extract::{Path as UrlPath, State},
            http::StatusCode,
            response::IntoResponse,
            routing::{post, put},
        };
        use std::sync::Mutex;
        const ID: &str = "7ceea8a7-c674-4b5b-8540-9eb1471d9e1d";
        const FOREIGN: &str = "0b7a3f8e-34c1-4bd0-9a39-5b0f3b7d2a11";
        const REQUEST: &str = "a0d3a5c2-8f1e-4a7e-9a55-0f3c1d2e4b6a";
        type Calls = Arc<Mutex<Vec<(String, Value)>>>;
        let publication = |visibility: &str, revision: i64| json!({"id":ID,"name":"Site","url":"https://p.example/","visibility":visibility,"state":"active","revision":revision,"versionId":"version","sourceWorkspaceId":"workspace"});
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("index.html"), b"snapshot").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let calls: Calls = Arc::default();
        let begin = {
            let (origin, first) = (origin.clone(), publication("private", 1));
            move |State(calls): State<Calls>, Json(body): Json<Value>| async move {
                calls.lock().unwrap().push(("begin".into(), body));
                Json(
                    json!({"publication":first,"versionId":"version","uploads":[{"path":"index.html","url":format!("{origin}/object"),"headers":{"content-length":"8","if-none-match":"*"}}]}),
                )
            }
        };
        let committed = publication("private", 2);
        let commit = move |State(calls): State<Calls>, Json(body): Json<Value>| async move {
            calls.lock().unwrap().push(("commit".into(), body));
            Json(committed)
        };
        let visibility = move |State(calls): State<Calls>,
                               UrlPath(id): UrlPath<String>,
                               Json(body): Json<Value>| async move {
            calls
                .lock()
                .unwrap()
                .push((format!("visibility {id}"), body.clone()));
            if id == FOREIGN {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error":"publication_workspace_mismatch"})),
                )
                    .into_response();
            }
            let mut row = publication(body["visibility"].as_str().unwrap(), 3);
            row["visibilityChangedBy"] =
                json!({"kind":"computer","id":"workspace","name":body["actorName"],"at":1});
            Json(row).into_response()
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
            .route(
                "/v1/cloud/workspaces/workspace/runtime/publications/{id}/visibility",
                post(visibility),
            )
            .route("/object", put(|| async { StatusCode::OK }))
            .with_state(calls.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let bootstrap: CloudRuntimeBootstrap = serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"chat","initialSessionId":"session","runtimeCredential":"credential","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+60_000,"gatewayUrl":"wss://api.test.example","gatewayProtocol":"fixture","rpcProtocol":"zuse-rpc-v1","sealedTranscriptKey":"fixture"})).unwrap();
        let (_credentials, updates) = watch::channel(bootstrap);
        struct Inner;
        #[async_trait::async_trait]
        impl RpcService for Inner {
            async fn handle(&self, _: &str, _: Value) -> std::result::Result<RpcReply, RpcError> {
                unreachable!("publication methods never reach the engine")
            }
        }
        let rpc = PublicationRpc::new(
            Arc::new(Inner),
            Authority::new(&origin).unwrap(),
            updates,
            root.path().to_path_buf(),
            Arc::new(|chat: &str| (chat == "intern-chat").then(|| "Captain".to_owned())),
        );
        let published = rpc.handle(methods::PUBLISH_OUTPUT, json!({"publicationId":ID,"requestId":REQUEST,"name":"Site","selectedPath":"index.html","visibility":"public","chatId":"intern-chat","targetDeviceId":"runtime"})).await.unwrap();
        let RpcReply::Value(published) = published else {
            panic!("a value reply")
        };
        assert_eq!(published["visibility"], "public");
        assert_eq!(published["visibilityChangedBy"]["name"], "Captain");
        {
            let calls = calls.lock().unwrap();
            let steps: Vec<_> = calls.iter().map(|(step, _)| step.as_str()).collect();
            assert_eq!(steps, ["begin", "commit", &format!("visibility {ID}")]);
            let public = &calls[2].1;
            assert_eq!(public["visibility"], "public");
            assert_eq!(public["expectedRevision"], 2);
            assert_eq!(public["actorName"], "Captain");
            let derived = public["requestId"].as_str().unwrap();
            assert_ne!(derived, REQUEST);
            assert!(uuid::Uuid::parse_str(derived).is_ok());
        }
        let private = rpc.handle(methods::SET_OUTPUT_VISIBILITY, json!({"publicationId":ID,"requestId":REQUEST,"expectedRevision":3,"visibility":"private","chatId":"plain-chat","targetDeviceId":"runtime"})).await.unwrap();
        let RpcReply::Value(private) = private else {
            panic!("a value reply")
        };
        assert_eq!(private["visibility"], "private");
        let last = calls.lock().unwrap().last().unwrap().1.clone();
        assert_eq!(last["visibility"], "private");
        assert!(
            last.get("actorName").is_none(),
            "a plain chat names no Intern"
        );
        assert!(last.get("chatId").is_none());
        let foreign = rpc.handle(methods::SET_OUTPUT_VISIBILITY, json!({"publicationId":FOREIGN,"requestId":REQUEST,"expectedRevision":1,"visibility":"public"})).await;
        let Err(RpcError::Failed(message)) = foreign else {
            panic!("another computer's publication is refused")
        };
        assert!(message.contains("another cloud computer"), "{message}");
        server.abort();
    }
}
