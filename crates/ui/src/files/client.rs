use std::sync::Arc;

use async_trait::async_trait;
use futures::{StreamExt as _, stream::BoxStream};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use zuse_protocol::{
    ListWorkspaceDirectoryRequest, ReadWorkspaceFileRequest, SearchWorkspaceContentRequest,
    SearchWorkspaceFilesRequest, WarmWorkspaceSearchRequest, WarmWorkspaceSearchResult,
    WatchWorkspaceFilesRequest, WorkspaceContentSearchResult, WorkspaceDirectoryPage,
    WorkspaceEntry, WorkspaceFileSearchMatch, WorkspaceFileText, WorkspaceTarget,
    WriteWorkspaceFileOutcome, WriteWorkspaceFileRequest,
};
use zuse_rpc::{RpcError, methods};

use crate::state::{AppState, EngineHandle};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesRequestContext {
    pub profile_id: Option<String>,
    pub target: WorkspaceTarget,
    pub target_device_id: Option<String>,
    pub remote_host: bool,
    pub cwd: String,
    pub checkout_id: Option<String>,
}

impl FilesRequestContext {
    pub fn for_chat(state: &AppState, chat_id: &str) -> Option<Self> {
        let chat = state.chats.iter().find(|chat| chat.id == chat_id)?;
        let cwd = chat
            .cwd
            .clone()
            .or_else(|| chat.space_id.is_none().then(|| "~".to_string()))?;
        let target_device_id = (state.local_device_id.as_deref() != Some(&chat.device_id))
            .then(|| chat.device_id.clone());
        Some(Self {
            profile_id: state
                .engine()
                .and_then(|engine| engine.profile_id())
                .map(str::to_owned),
            target: WorkspaceTarget {
                chat_id: Some(chat.id.clone()),
                space_id: None,
                checkout_path: None,
            },
            target_device_id,
            remote_host: state.is_remote_host(),
            cwd,
            // A projectless tree is rooted at the chat's directory, even if
            // that directory happens to live inside a Git checkout.
            checkout_id: chat.space_id.as_ref().and(chat.checkout_id.clone()),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FilesClientError {
    #[error("workspace request could not be encoded: {0}")]
    Encode(String),
    #[error("workspace response was invalid: {0}")]
    Decode(String),
    #[error("workspace connection unavailable: {0}")]
    Transport(String),
    #[error("workspace request failed: {0}")]
    Request(String),
    /// The host predates this method.
    #[error("workspace host does not support {0}")]
    Unsupported(String),
}

impl FilesClientError {
    pub fn retryable(&self) -> bool {
        matches!(self, Self::Transport(_))
    }
}

impl From<RpcError> for FilesClientError {
    fn from(error: RpcError) -> Self {
        match error {
            RpcError::Transport(message) => Self::Transport(message),
            RpcError::Closed => Self::Transport("connection closed".into()),
            RpcError::UnknownMethod(method) => Self::Unsupported(method),
            other => Self::Request(other.to_string()),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct FileRange {
    pub(super) size: usize,
    pub(super) bytes: Vec<u8>,
    pub(super) revision: String,
    pub(super) checkout: String,
}

#[derive(Clone)]
pub struct WorkspaceFilesClient {
    transport: Arc<dyn WorkspaceFilesTransport>,
    context: FilesRequestContext,
    /// Held while this client already has the computer's transfer turn.
    turn: Option<Arc<tokio::sync::OwnedMutexGuard<()>>>,
}

#[async_trait]
pub(super) trait WorkspaceFilesTransport: Send + Sync {
    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError>;
    async fn subscribe(
        &self,
        method: &str,
        params: Value,
    ) -> Result<BoxStream<'static, Value>, RpcError>;
}

struct EngineFilesTransport(EngineHandle, Option<String>);

#[async_trait]
impl WorkspaceFilesTransport for EngineFilesTransport {
    async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        if self.0.profile_id() != self.1.as_deref() {
            return Err(RpcError::Closed);
        }
        self.0.client().call(method, params).await
    }

    async fn subscribe(
        &self,
        method: &str,
        params: Value,
    ) -> Result<BoxStream<'static, Value>, RpcError> {
        if self.0.profile_id() != self.1.as_deref() {
            return Err(RpcError::Closed);
        }
        let subscription = self.0.client().subscribe_checked(method, params).await?;
        Ok(futures::stream::unfold(subscription, |mut frames| async {
            Some((frames.recv().await?, frames))
        })
        .boxed())
    }
}

impl WorkspaceFilesClient {
    pub fn new(engine: EngineHandle, context: FilesRequestContext) -> Self {
        Self {
            transport: Arc::new(EngineFilesTransport(engine, context.profile_id.clone())),
            context,
            turn: None,
        }
    }

    #[cfg(test)]
    pub(super) fn with_transport(
        transport: Arc<dyn WorkspaceFilesTransport>,
        context: FilesRequestContext,
    ) -> Self {
        Self {
            transport,
            context,
            turn: None,
        }
    }

    /// The workspace every request of this client addresses.
    pub fn target(&self) -> &WorkspaceTarget {
        &self.context.target
    }

    pub async fn list_directory(
        &self,
        request: ListWorkspaceDirectoryRequest,
    ) -> Result<WorkspaceDirectoryPage, FilesClientError> {
        self.call(methods::LIST_WORKSPACE_DIRECTORY, &request).await
    }

    /// List from the start until `shown` entries and `required` are in the page, so a
    /// refresh keeps as many rows as the last listing had. Counting rather than looking
    /// for the old paths matters: a deleted one would be looked for to the very end.
    pub(crate) async fn list_directory_snapshot(
        &self,
        mut request: ListWorkspaceDirectoryRequest,
        shown: usize,
        required: Option<&str>,
    ) -> Result<WorkspaceDirectoryPage, FilesClientError> {
        let has_required = |entries: &[WorkspaceEntry]| {
            required.is_none_or(|path| entries.iter().any(|entry| entry.path == path))
        };
        let mut page = self.list_directory(request.clone()).await?;
        let mut found = has_required(&page.entries);
        let mut cursors = std::collections::HashSet::new();
        while !found || page.entries.len() < shown {
            let Some(cursor) = page.next_cursor.take() else {
                break;
            };
            if !cursors.insert(cursor.clone()) {
                return Err(FilesClientError::Decode("Repeated directory cursor".into()));
            }
            request.cursor = Some(cursor);
            let next = self.list_directory(request.clone()).await?;
            if next.checkout_id != page.checkout_id {
                return Err(FilesClientError::Decode(
                    "Workspace changed between directory pages".into(),
                ));
            }
            found = found || has_required(&next.entries);
            page.entries.extend(next.entries);
            page.next_cursor = next.next_cursor;
            page.truncated = next.truncated;
        }
        Ok(page)
    }

    pub async fn search(
        &self,
        request: SearchWorkspaceFilesRequest,
    ) -> Result<Vec<WorkspaceFileSearchMatch>, FilesClientError> {
        self.call(methods::SEARCH_WORKSPACE_FILES, &request).await
    }

    pub async fn search_content(
        &self,
        request: SearchWorkspaceContentRequest,
    ) -> Result<WorkspaceContentSearchResult, FilesClientError> {
        self.call(methods::SEARCH_WORKSPACE_CONTENT, &request).await
    }

    /// Start or keep alive the host's search index for this workspace.
    pub async fn warm_search(&self) -> Result<WarmWorkspaceSearchResult, FilesClientError> {
        let request = WarmWorkspaceSearchRequest {
            target: self.context.target.clone(),
        };
        self.call(methods::WARM_WORKSPACE_SEARCH, &request).await
    }

    /// [`Self::warm_search`] as a hint: failures are logged, never surfaced
    /// (hosts that predate it are skipped silently).
    pub async fn hint_search_warm(&self) {
        match self.warm_search().await {
            Ok(_) | Err(FilesClientError::Unsupported(_)) => {}
            Err(error) => tracing::debug!(%error, "workspace search warm-up failed"),
        }
    }

    pub async fn read_file(
        &self,
        request: ReadWorkspaceFileRequest,
    ) -> Result<WorkspaceFileText, FilesClientError> {
        self.call(methods::READ_WORKSPACE_FILE, &request).await
    }

    pub async fn read_image(
        &self,
        path: String,
        checkout_id: String,
    ) -> Result<(String, Vec<u8>), FilesClientError> {
        use base64::Engine as _;
        use zuse_protocol::{MAX_WORKSPACE_IMAGE_BYTES, WORKSPACE_IMAGE_CHUNK_BYTES};
        // Outside files carry no checkout identity — the device resolves
        // them by absolute path.
        if checkout_id.is_empty() && !path.starts_with('/') {
            return Err(FilesClientError::Decode(
                "Workspace checkout identity unavailable".into(),
            ));
        }
        let mut request = zuse_protocol::ReadWorkspaceImageRequest {
            target: self.context.target.clone(),
            path,
            expected_checkout_id: checkout_id,
            offset: 0,
            expected_content_hash: None,
        };
        let mut bytes = Vec::new();
        let mut mime = None;
        let mut size = None;
        for _ in 0..=MAX_WORKSPACE_IMAGE_BYTES / WORKSPACE_IMAGE_CHUNK_BYTES {
            let chunk: zuse_protocol::WorkspaceImageChunk =
                self.call(methods::READ_WORKSPACE_IMAGE, &request).await?;
            if chunk.checkout_id != request.expected_checkout_id
                || chunk.content_hash.is_empty()
                || chunk.size > MAX_WORKSPACE_IMAGE_BYTES
                || chunk.data.len() > WORKSPACE_IMAGE_CHUNK_BYTES.div_ceil(3) * 4
                || request
                    .expected_content_hash
                    .as_ref()
                    .is_some_and(|hash| hash != &chunk.content_hash)
                || mime.as_ref().is_some_and(|m| m != &chunk.mime_type)
                || size.is_some_and(|s| s != chunk.size)
            {
                return Err(FilesClientError::Decode(
                    "Image identity or size changed".into(),
                ));
            }
            let part = base64::engine::general_purpose::STANDARD
                .decode(&chunk.data)
                .map_err(|e| FilesClientError::Decode(e.to_string()))?;
            if part.is_empty()
                || request.offset.checked_add(part.len()) != Some(chunk.next_offset)
                || chunk.next_offset > chunk.size
                || chunk.done != (chunk.next_offset == chunk.size)
            {
                return Err(FilesClientError::Decode(
                    "Invalid image chunk offset".into(),
                ));
            }
            bytes.extend(part);
            if chunk.done {
                return Ok((chunk.mime_type, bytes));
            }
            request.offset = chunk.next_offset;
            request.expected_content_hash = Some(chunk.content_hash);
            mime = Some(chunk.mime_type);
            size = Some(chunk.size);
        }
        Err(FilesClientError::Decode(
            "Image chunk limit exceeded".into(),
        ))
    }

    /// The generic preview route fits small relay frames and can establish
    /// checkout identity from the first chunk. Absolute paths may resolve
    /// *inside* the checkout, so let the owner classify those too.
    pub(super) async fn read_preview_image(
        &self,
        path: String,
    ) -> Result<(String, Vec<u8>), FilesClientError> {
        let absolute = super::path_is_outside(&path);
        let checkout = self
            .context
            .checkout_id
            .clone()
            .filter(|id| !absolute && !id.is_empty());
        if !self.context.remote_host
            && self.context.target_device_id.is_none()
            && let Some(id) = checkout.clone()
        {
            match self.read_image(path.clone(), id).await {
                Err(FilesClientError::Unsupported(_) | FilesClientError::Transport(_)) => (),
                Err(FilesClientError::Request(message))
                    if message.contains("Workspace changed before image read") => {}
                result => return result,
            }
        }
        let normalize_mime = |mut mime: String| {
            // TGA has no reliable magic bytes and older hosts return octet-stream.
            if path
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("tga"))
            {
                mime = "image/x-tga".into();
            }
            mime
        };
        match self
            .read_preview_bytes(
                path.clone(),
                checkout.clone(),
                zuse_protocol::MAX_WORKSPACE_IMAGE_BYTES,
            )
            .await
        {
            Ok((mime, bytes)) => Ok((normalize_mime(mime), bytes)),
            // If the cached checkout identity on the chat is stale, let the
            // owner establish the current checkout identity from the first chunk.
            Err(FilesClientError::Request(message))
                if checkout.is_some()
                    && message.contains("Workspace changed; reopen the preview") =>
            {
                let (mime, bytes) = self
                    .read_preview_bytes(
                        path.clone(),
                        None,
                        zuse_protocol::MAX_WORKSPACE_IMAGE_BYTES,
                    )
                    .await?;
                Ok((normalize_mime(mime), bytes))
            }
            // Archived workspaces and older hosts only support the image RPC.
            Err(FilesClientError::Unsupported(_)) => self.read_legacy_image(path, checkout).await,
            Err(FilesClientError::Request(message))
                if message.contains("Unarchive this thread") =>
            {
                self.read_legacy_image(path, checkout).await
            }
            Err(error) => Err(error),
        }
    }

    async fn read_legacy_image(
        &self,
        path: String,
        checkout: Option<String>,
    ) -> Result<(String, Vec<u8>), FilesClientError> {
        let checkout = match checkout {
            Some(id) => id,
            None => {
                self.read_file(ReadWorkspaceFileRequest {
                    target: self.context.target.clone(),
                    path: path.clone(),
                })
                .await?
                .checkout_id
            }
        };
        match self.read_image(path.clone(), checkout.clone()).await {
            Err(FilesClientError::Request(message))
                if !checkout.is_empty()
                    && message.contains("Workspace changed before image read") =>
            {
                let refreshed = self
                    .read_file(ReadWorkspaceFileRequest {
                        target: self.context.target.clone(),
                        path: path.clone(),
                    })
                    .await?
                    .checkout_id;
                self.read_image(path, refreshed).await
            }
            result => result,
        }
    }

    /// Wait for the computer's transfer turn and keep it until the returned
    /// client is dropped, so a caller can time its read apart from the queue.
    pub(super) async fn in_turn(&self) -> Self {
        let gate = preview_gate(self.context.target_device_id.as_deref());
        Self {
            turn: Some(Arc::new(gate.lock_owned().await)),
            ..self.clone()
        }
    }

    /// A legacy host treats the probe as a whole-file hash. Fall back only
    /// before the first byte; never resume a transfer with a different identity.
    pub(super) async fn open_range(
        &self,
        path: String,
        checkout: Option<String>,
    ) -> Result<Option<FileRange>, FilesClientError> {
        match self.read_range(path, checkout, None, 0).await {
            Ok(first) => Ok(Some(first)),
            Err(FilesClientError::Unsupported(_)) => Ok(None),
            Err(FilesClientError::Request(message))
                if message.contains("File changed between chunks")
                    || message.contains("Range previews require strong file identity")
                    || message.contains("MiB preview limit") =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Range reads are stateless on the host and do not need the snapshot gate.
    /// Probe at zero, then pin the returned checkout and revision for every seek.
    pub(super) async fn read_range(
        &self,
        path: String,
        checkout: Option<String>,
        revision: Option<String>,
        offset: usize,
    ) -> Result<FileRange, FilesClientError> {
        use base64::Engine as _;
        use zuse_protocol::{WORKSPACE_FILE_CHUNK_BYTES, WORKSPACE_RANGE_PROBE};
        let probe = revision.is_none();
        if probe && offset != 0 {
            return Err(FilesClientError::Encode("Missing range revision".into()));
        }
        let request = zuse_protocol::ReadWorkspaceFileChunkRequest {
            target: self.context.target.clone(),
            path,
            expected_checkout_id: checkout,
            offset,
            expected_content_hash: Some(revision.unwrap_or_else(|| WORKSPACE_RANGE_PROBE.into())),
        };
        let chunk: zuse_protocol::WorkspaceFileChunk = self
            .call(methods::READ_WORKSPACE_FILE_CHUNK, &request)
            .await?;
        if request
            .expected_checkout_id
            .as_ref()
            .is_some_and(|id| id != &chunk.checkout_id)
            || (!probe && request.expected_content_hash.as_ref() != Some(&chunk.content_hash))
            || chunk.data.len() > WORKSPACE_FILE_CHUNK_BYTES.div_ceil(3) * 4
        {
            return Err(FilesClientError::Decode(
                "Invalid file range identity or size".into(),
            ));
        }
        if chunk
            .content_hash
            .strip_prefix(WORKSPACE_RANGE_PROBE)
            .and_then(|suffix| suffix.strip_prefix(':'))
            .is_none_or(str::is_empty)
        {
            return Err(FilesClientError::Unsupported("range reads".into()));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(chunk.data)
            .map_err(|error| FilesClientError::Decode(error.to_string()))?;
        if bytes.len() > WORKSPACE_FILE_CHUNK_BYTES
            || (bytes.is_empty() && offset != chunk.size)
            || offset.checked_add(bytes.len()) != Some(chunk.next_offset)
            || chunk.next_offset > chunk.size
            || chunk.done != (chunk.next_offset == chunk.size)
        {
            return Err(FilesClientError::Decode("Invalid file range offset".into()));
        }
        Ok(FileRange {
            size: chunk.size,
            bytes,
            revision: chunk.content_hash,
            checkout: chunk.checkout_id,
        })
    }

    pub async fn read_preview_file(
        &self,
        path: String,
        checkout_id: Option<String>,
    ) -> Result<(String, Vec<u8>), FilesClientError> {
        self.read_preview_bytes(
            path,
            checkout_id,
            zuse_protocol::MAX_WORKSPACE_FILE_PREVIEW_BYTES,
        )
        .await
    }

    async fn read_preview_bytes(
        &self,
        path: String,
        checkout_id: Option<String>,
        limit: usize,
    ) -> Result<(String, Vec<u8>), FilesClientError> {
        use base64::Engine as _;
        use zuse_protocol::WORKSPACE_FILE_CHUNK_BYTES;
        // The host retains one preview snapshot. Interleaving two transfers
        // evicts the first snapshot before its continuation can be read.
        let _transfer = match &self.turn {
            Some(turn) => turn.clone(),
            None => {
                let gate = preview_gate(self.context.target_device_id.as_deref());
                Arc::new(gate.lock_owned().await)
            }
        };
        let mut request = zuse_protocol::ReadWorkspaceFileChunkRequest {
            target: self.context.target.clone(),
            path,
            expected_checkout_id: checkout_id,
            offset: 0,
            expected_content_hash: None,
        };
        let mut bytes = Vec::new();
        let mut mime = None;
        let mut size = None;
        for _ in 0..=limit / WORKSPACE_FILE_CHUNK_BYTES {
            let chunk: zuse_protocol::WorkspaceFileChunk = self
                .call(methods::READ_WORKSPACE_FILE_CHUNK, &request)
                .await?;
            if chunk.size > limit {
                return Err(FilesClientError::Decode(format!(
                    "File exceeds the {} MiB preview limit",
                    limit / (1024 * 1024)
                )));
            }
            if request
                .expected_checkout_id
                .as_ref()
                .is_some_and(|id| id != &chunk.checkout_id)
                || chunk.content_hash.is_empty()
                || chunk.data.len() > WORKSPACE_FILE_CHUNK_BYTES.div_ceil(3) * 4
                || request
                    .expected_content_hash
                    .as_ref()
                    .is_some_and(|hash| hash != &chunk.content_hash)
                || mime.as_ref().is_some_and(|m| m != &chunk.mime_type)
                || size.is_some_and(|s| s != chunk.size)
            {
                return Err(FilesClientError::Decode(
                    "File identity or size changed".into(),
                ));
            }
            let part = base64::engine::general_purpose::STANDARD
                .decode(&chunk.data)
                .map_err(|e| FilesClientError::Decode(e.to_string()))?;
            if (part.is_empty() && !(request.offset == 0 && chunk.size == 0 && chunk.done))
                || request.offset.checked_add(part.len()) != Some(chunk.next_offset)
                || chunk.next_offset > chunk.size
                || chunk.done != (chunk.next_offset == chunk.size)
            {
                return Err(FilesClientError::Decode("Invalid file chunk offset".into()));
            }
            bytes.extend(part);
            if chunk.done {
                return Ok((chunk.mime_type, bytes));
            }
            request.offset = chunk.next_offset;
            request.expected_checkout_id = Some(chunk.checkout_id);
            request.expected_content_hash = Some(chunk.content_hash);
            mime = Some(chunk.mime_type);
            size = Some(chunk.size);
        }
        Err(FilesClientError::Decode("File chunk limit exceeded".into()))
    }

    pub async fn write_file(
        &self,
        request: WriteWorkspaceFileRequest,
    ) -> Result<WriteWorkspaceFileOutcome, FilesClientError> {
        self.call(methods::WRITE_WORKSPACE_FILE, &request).await
    }

    pub async fn move_entry(
        &self,
        request: zuse_protocol::MoveWorkspaceEntryRequest,
    ) -> Result<zuse_protocol::WorkspaceMutationOutcome, FilesClientError> {
        self.call(methods::MOVE_WORKSPACE_ENTRY, &request).await
    }

    pub async fn delete_entry(
        &self,
        request: zuse_protocol::DeleteWorkspaceEntryRequest,
    ) -> Result<zuse_protocol::WorkspaceMutationOutcome, FilesClientError> {
        self.call(methods::DELETE_WORKSPACE_ENTRY, &request).await
    }

    /// The checkout's changes. The host accepted the watch when this returns; a
    /// refusal carries its reason.
    pub async fn watch(&self) -> Result<BoxStream<'static, Value>, FilesClientError> {
        let request = WatchWorkspaceFilesRequest {
            target: self.context.target.clone(),
        };
        let params = request_params(&request, self.context.target_device_id.as_deref())?;
        self.transport
            .subscribe(methods::WATCH_WORKSPACE_FILES, params)
            .await
            .map_err(Into::into)
    }

    async fn call<Request, Response>(
        &self,
        method: &str,
        request: &Request,
    ) -> Result<Response, FilesClientError>
    where
        Request: Serialize,
        Response: DeserializeOwned,
    {
        let params = request_params(request, self.context.target_device_id.as_deref())?;
        let response = self.transport.call(method, params).await?;
        serde_json::from_value(response)
            .map_err(|error| FilesClientError::Decode(error.to_string()))
    }
}

fn preview_gate(device: Option<&str>) -> Arc<tokio::sync::Mutex<()>> {
    use std::{
        collections::HashMap,
        sync::{LazyLock, Mutex, Weak},
    };
    type Gates = HashMap<Option<String>, Weak<tokio::sync::Mutex<()>>>;
    static GATES: LazyLock<Mutex<Gates>> = LazyLock::new(Mutex::default);
    let mut gates = GATES.lock().unwrap();
    gates.retain(|_, gate| gate.strong_count() > 0);
    let slot = gates.entry(device.map(str::to_owned)).or_default();
    if let Some(gate) = slot.upgrade() {
        return gate;
    }
    let gate = Arc::new(tokio::sync::Mutex::new(()));
    *slot = Arc::downgrade(&gate);
    gate
}

pub fn request_params<Request: Serialize>(
    request: &Request,
    target_device_id: Option<&str>,
) -> Result<Value, FilesClientError> {
    let mut value = serde_json::to_value(request)
        .map_err(|error| FilesClientError::Encode(error.to_string()))?;
    if let Some(target_device_id) = target_device_id {
        let object = value.as_object_mut().ok_or_else(|| {
            FilesClientError::Encode("workspace request must serialize as an object".into())
        })?;
        object.insert(
            "targetDeviceId".into(),
            Value::String(target_device_id.into()),
        );
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Mutex};

    use super::*;

    #[derive(Default)]
    struct DeterministicTransport {
        responses: HashMap<String, Value>,
        calls: Mutex<Vec<(String, Value)>>,
        watch_values: Vec<Value>,
        scripted_responses: Mutex<std::collections::VecDeque<Result<Value, RpcError>>>,
    }

    #[async_trait]
    impl WorkspaceFilesTransport for DeterministicTransport {
        async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
            self.calls.lock().unwrap().push((method.into(), params));
            if let Some(response) = self.scripted_responses.lock().unwrap().pop_front() {
                return response;
            }
            Ok(self.responses.get(method).cloned().unwrap())
        }

        async fn subscribe(
            &self,
            method: &str,
            params: Value,
        ) -> Result<BoxStream<'static, Value>, RpcError> {
            self.calls.lock().unwrap().push((method.into(), params));
            Ok(futures::stream::iter(self.watch_values.clone()).boxed())
        }
    }

    fn target() -> WorkspaceTarget {
        WorkspaceTarget {
            chat_id: Some("chat-1".into()),
            space_id: None,
            checkout_path: None,
        }
    }

    #[tokio::test]
    async fn a_refresh_reads_only_as_many_pages_as_were_shown() {
        let page = |names: &[&str], cursor: Option<&str>| {
            let entries = names
                .iter()
                .map(|name| {
                    super::super::test_support::entry(name, zuse_protocol::WorkspaceEntryKind::File)
                })
                .collect();
            Ok(serde_json::to_value(WorkspaceDirectoryPage {
                directory: "".into(),
                checkout_id: None,
                mutation_capabilities: None,
                entries,
                next_cursor: cursor.map(Into::into),
                truncated: false,
            })
            .unwrap())
        };
        let list = async |shown: usize, required: Option<&str>| {
            let pages = [
                // "b" was on this page and has been deleted.
                page(&["a", "c"], Some("2")),
                page(&["d", "e"], Some("3")),
                page(&["f"], None),
            ];
            let transport = Arc::new(DeterministicTransport {
                scripted_responses: Mutex::new(pages.into()),
                ..Default::default()
            });
            let client = WorkspaceFilesClient::with_transport(
                transport.clone(),
                FilesRequestContext {
                    profile_id: None,
                    target: target(),
                    target_device_id: None,
                    remote_host: false,
                    cwd: "/workspace".into(),
                    checkout_id: None,
                },
            );
            let request = ListWorkspaceDirectoryRequest {
                target: target(),
                directory: "".into(),
                include_ignored: false,
                cursor: None,
            };
            let page = client
                .list_directory_snapshot(request, shown, required)
                .await
                .unwrap();
            let calls = transport.calls.lock().unwrap().len();
            (calls, page.entries.len(), page.next_cursor)
        };
        assert_eq!(list(2, None).await, (1, 2, Some("2".into())));
        assert_eq!(list(4, None).await, (2, 4, Some("3".into())));
        assert_eq!(list(2, Some("f")).await, (3, 5, None));
    }

    #[tokio::test]
    async fn structural_mutations_preserve_remote_addressing_and_never_retry_transport_errors() {
        let transport = Arc::new(DeterministicTransport {
            scripted_responses: Mutex::new([Err(RpcError::Transport("reply lost".into()))].into()),
            ..Default::default()
        });
        let client = WorkspaceFilesClient::with_transport(
            transport.clone(),
            FilesRequestContext {
                profile_id: None,
                target: target(),
                target_device_id: Some("host".into()),
                remote_host: false,
                cwd: "/remote".into(),
                checkout_id: Some("checkout".into()),
            },
        );
        let result = client
            .move_entry(zuse_protocol::MoveWorkspaceEntryRequest {
                target: target(),
                operation_id: "op".into(),
                expected_checkout_id: "checkout".into(),
                source_path: "a".into(),
                destination_path: "folder/a".into(),
                expected_source_revision: "rev".into(),
                expected_kind: zuse_protocol::WorkspaceEntryKind::File,
            })
            .await;
        assert!(result.is_err());
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, methods::MOVE_WORKSPACE_ENTRY);
        assert_eq!(calls[0].1["targetDeviceId"], "host");
        assert_eq!(calls[0].1["expectedCheckoutId"], "checkout");
        assert_eq!(calls[0].1["sourcePath"], "a");
    }
    #[tokio::test]
    async fn write_decodes_conflicts_without_changing_request_shape() {
        let transport = Arc::new(DeterministicTransport {
            responses: HashMap::from([(
                methods::WRITE_WORKSPACE_FILE.into(),
                serde_json::json!({
                    "status": "conflict",
                    "reason": "changed",
                    "currentContentHash": "disk-hash",
                    "currentModifiedAt": null
                }),
            )]),
            ..Default::default()
        });
        let context = FilesRequestContext {
            profile_id: None,
            target: target(),
            target_device_id: None,
            remote_host: false,
            cwd: "/workspace".into(),
            checkout_id: Some("checkout-1".into()),
        };
        let client = WorkspaceFilesClient::with_transport(transport.clone(), context);
        let outcome = client
            .write_file(WriteWorkspaceFileRequest {
                expected_checkout_id: "checkout-1".into(),
                target: target(),
                path: "src/lib.rs".into(),
                text: "changed".into(),
                expected_content_hash: "hash".into(),
                encoding: zuse_protocol::WorkspaceWritableEncoding::Utf8,
                line_ending: zuse_protocol::WorkspaceWritableLineEnding::Lf,
            })
            .await
            .unwrap();

        assert!(matches!(
            outcome,
            WriteWorkspaceFileOutcome::Conflict {
                current_content_hash: Some(hash),
                ..
            } if hash == "disk-hash"
        ));
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls[0].1["expectedContentHash"], "hash");
        assert_eq!(calls[0].1["encoding"], "utf8");
        assert_eq!(calls[0].1["lineEnding"], "lf");
        assert!(calls[0].1.get("targetDeviceId").is_none());
    }
    #[tokio::test]
    async fn remote_preview_image_pins_the_owners_checkout_without_a_text_probe() {
        let mut first = image_chunk(b"ab", 2, false);
        first["name"] = "a.png".into();
        let mut last = image_chunk(b"cd", 4, true);
        last["name"] = "a.png".into();
        let transport = Arc::new(DeterministicTransport {
            scripted_responses: Mutex::new([Ok(first), Ok(last)].into()),
            ..Default::default()
        });
        let client = WorkspaceFilesClient::with_transport(
            transport.clone(),
            FilesRequestContext {
                profile_id: None,
                target: target(),
                target_device_id: Some("host".into()),
                remote_host: false,
                cwd: "/remote".into(),
                checkout_id: None,
            },
        );
        let (_, bytes) = client
            .read_preview_image("/remote/a.png".into())
            .await
            .unwrap();
        assert_eq!(bytes, b"abcd");
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for (method, params) in calls.iter() {
            assert_eq!(method, methods::READ_WORKSPACE_FILE_CHUNK);
            assert_eq!(params["targetDeviceId"], "host");
        }
        assert!(calls[0].1["expectedCheckoutId"].is_null());
        assert_eq!(calls[1].1["expectedCheckoutId"], "checkout");
        assert_eq!(calls[1].1["expectedContentHash"], "hash");
    }

    #[tokio::test]
    async fn remote_host_preview_image_uses_chunked_route_and_recovers_stale_checkout() {
        let mut chunk = image_chunk(b"abcd", 4, true);
        chunk["name"] = "v2.jpg".into();
        chunk["checkoutId"] = "fresh-checkout".into();
        let transport = Arc::new(DeterministicTransport {
            scripted_responses: Mutex::new(
                [
                    Err(RpcError::Failed(
                        "Workspace changed; reopen the preview".into(),
                    )),
                    Ok(chunk),
                ]
                .into(),
            ),
            ..Default::default()
        });
        let client = WorkspaceFilesClient::with_transport(
            transport.clone(),
            FilesRequestContext {
                profile_id: None,
                target: target(),
                target_device_id: None,
                remote_host: true,
                cwd: "/remote/project".into(),
                checkout_id: Some("stale-checkout".into()),
            },
        );
        let (_, bytes) = client.read_preview_image("v2.jpg".into()).await.unwrap();
        assert_eq!(bytes, b"abcd");
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, methods::READ_WORKSPACE_FILE_CHUNK);
        assert_eq!(calls[0].1["expectedCheckoutId"], "stale-checkout");
        assert_eq!(calls[1].0, methods::READ_WORKSPACE_FILE_CHUNK);
        assert!(calls[1].1["expectedCheckoutId"].is_null());
    }

    #[tokio::test]
    async fn legacy_preview_image_resolves_checkout_for_absolute_paths_inside_workspace() {
        let probe = serde_json::to_value(WorkspaceFileText {
            checkout_id: "checkout".into(),
            path: "/remote/project/v2.jpg".into(),
            text: None,
            encoding: zuse_protocol::WorkspaceTextEncoding::Utf8,
            line_ending: None,
            content_hash: None,
            modified_at: None,
            size: 4,
            truncated: false,
            read_only_reason: Some(zuse_protocol::WorkspaceReadOnlyReason::Binary),
        })
        .unwrap();
        let transport = Arc::new(DeterministicTransport {
            scripted_responses: Mutex::new(
                [
                    Err(RpcError::UnknownMethod(
                        methods::READ_WORKSPACE_FILE_CHUNK.into(),
                    )),
                    Ok(probe),
                    Ok(image_chunk(b"abcd", 4, true)),
                ]
                .into(),
            ),
            ..Default::default()
        });
        let client = WorkspaceFilesClient::with_transport(
            transport.clone(),
            FilesRequestContext {
                profile_id: None,
                target: target(),
                target_device_id: None,
                remote_host: true,
                cwd: "/remote/project".into(),
                checkout_id: None,
            },
        );
        let (_, bytes) = client
            .read_preview_image("/remote/project/v2.jpg".into())
            .await
            .unwrap();
        assert_eq!(bytes, b"abcd");
        let calls = transport.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, methods::READ_WORKSPACE_FILE_CHUNK);
        assert_eq!(calls[1].0, methods::READ_WORKSPACE_FILE);
        assert_eq!(calls[2].0, methods::READ_WORKSPACE_IMAGE);
        assert_eq!(calls[2].1["expectedCheckoutId"], "checkout");
    }

    struct ImageTransport {
        responses: Mutex<std::collections::VecDeque<Result<Value, RpcError>>>,
        calls: Mutex<Vec<Value>>,
    }
    #[async_trait]
    impl WorkspaceFilesTransport for ImageTransport {
        async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
            assert_eq!(method, methods::READ_WORKSPACE_IMAGE);
            self.calls.lock().unwrap().push(params);
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra request")
        }
        async fn subscribe(
            &self,
            _: &str,
            _: Value,
        ) -> Result<BoxStream<'static, Value>, RpcError> {
            unreachable!()
        }
    }
    fn image_client(
        responses: Vec<Result<Value, RpcError>>,
    ) -> (WorkspaceFilesClient, Arc<ImageTransport>) {
        let transport = Arc::new(ImageTransport {
            responses: Mutex::new(responses.into()),
            calls: Mutex::new(Vec::new()),
        });
        let client = WorkspaceFilesClient {
            transport: transport.clone(),
            context: FilesRequestContext {
                profile_id: None,
                target: target(),
                target_device_id: Some("remote".into()),
                remote_host: false,
                cwd: "/remote/checkout".into(),
                checkout_id: Some("checkout".into()),
            },
            turn: None,
        };
        (client, transport)
    }
    fn image_chunk(data: &[u8], end: usize, done: bool) -> Value {
        use base64::Engine as _;
        serde_json::to_value(zuse_protocol::WorkspaceImageChunk {
            checkout_id: "checkout".into(),
            content_hash: "hash".into(),
            mime_type: "image/png".into(),
            data: base64::engine::general_purpose::STANDARD.encode(data),
            next_offset: end,
            size: 4,
            done,
        })
        .unwrap()
    }
    #[tokio::test]
    async fn image_reads_reject_malformed_repeated_and_oversized_chunks() {
        use zuse_protocol::{MAX_WORKSPACE_IMAGE_BYTES, WORKSPACE_IMAGE_CHUNK_BYTES};
        let cases = [
            ("data", serde_json::json!("%%%")),
            (
                "data",
                serde_json::json!("A".repeat(WORKSPACE_IMAGE_CHUNK_BYTES.div_ceil(3) * 4 + 4)),
            ),
            ("size", serde_json::json!(MAX_WORKSPACE_IMAGE_BYTES + 1)),
            ("contentHash", serde_json::json!("")),
            ("checkoutId", serde_json::json!("wrong-checkout")),
            ("nextOffset", serde_json::json!(usize::MAX)),
        ];
        for (field, value) in cases {
            let mut chunk = image_chunk(b"abcd", 4, true);
            chunk[field] = value;
            let (client, _) = image_client(vec![Ok(chunk)]);
            assert!(
                client
                    .read_image("a.png".into(), "checkout".into())
                    .await
                    .is_err(),
                "{field}"
            );
        }
        let first = image_chunk(b"ab", 2, false);
        let (client, _) = image_client(vec![Ok(first.clone()), Ok(first)]);
        assert!(
            client
                .read_image("a.png".into(), "checkout".into())
                .await
                .is_err()
        );
        let mut last = image_chunk(b"cd", 4, false);
        last["size"] = 5.into();
        let (client, _) = image_client(vec![Ok(image_chunk(b"ab", 2, false)), Ok(last)]);
        assert!(
            client
                .read_image("a.png".into(), "checkout".into())
                .await
                .is_err()
        );
        let (client, transport) = image_client(Vec::new());
        assert!(
            client
                .read_image("a.png".into(), String::new())
                .await
                .is_err()
        );
        assert!(transport.calls.lock().unwrap().is_empty());
    }
}
