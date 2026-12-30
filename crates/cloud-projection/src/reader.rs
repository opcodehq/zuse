//! Cached reads only: this transport has no gateway, resume or command APIs.
use super::*;
use std::time::Duration;

#[derive(Clone)]
pub struct Reader {
    http: reqwest::Client,
    origin: reqwest::Url,
    scope: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    cache: Option<std::sync::Arc<crate::cache::PageCache>>,
}

impl Reader {
    pub fn new(origin: &str) -> Result<Self> {
        let url = reqwest::Url::parse(origin)?;
        let loopback = url.host_str().is_some_and(|h| {
            h == "localhost" || h.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback())
        });
        ensure!(
            (url.scheme() == "https" || url.scheme() == "http" && loopback)
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none(),
            "invalid_cloud_api_origin"
        );
        Ok(Self {
            http: {
                let builder = reqwest::Client::builder();
                #[cfg(not(target_arch = "wasm32"))]
                let builder = builder.redirect(reqwest::redirect::Policy::none());
                builder.build()?
            },
            origin: url,
            scope: None,
            #[cfg(not(target_arch = "wasm32"))]
            cache: None,
        })
    }
    /// Account-scoped, ciphertext-only storage. Authorization still comes from
    /// a fresh head; no token, transcript key or plaintext is persisted.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_page_cache(&self, root: &std::path::Path, account: &str) -> Result<Self> {
        let mut reader = self.clone();
        reader.cache = Some(crate::cache::PageCache::shared(
            root,
            self.origin.as_str(),
            self.scope.as_deref(),
            account,
        )?);
        Ok(reader)
    }
    pub fn with_scope(mut self, scope: &str) -> Result<Self> {
        // A cache authorized for one scope must not follow a scope change.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.cache = None;
        }
        if scope == "personal" {
            self.scope = None;
            return Ok(self);
        }
        let id = scope
            .strip_prefix("organization:")
            .ok_or_else(|| anyhow::anyhow!("invalid_workspace_scope"))?;
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
            "invalid_workspace_scope"
        );
        self.scope = Some(scope.into());
        Ok(self)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn clear_native_cache(root: &std::path::Path) -> Result<()> {
        crate::cache::PageCache::purge_root(root)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn invalidate_native_scope(
        root: &std::path::Path,
        origin: &str,
        scope: Option<&str>,
        account: &str,
        workspaces: Option<&[&str]>,
    ) -> Result<()> {
        crate::cache::PageCache::invalidate_scope(root, origin, scope, account, workspaces)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn cached_head(&self, token: &str, workspace: &str, session: &str) -> Result<Option<Head>> {
        self.cache
            .as_ref()
            .map(|cache| cache.cached_head(workspace, session, token))
            .unwrap_or(Ok(None))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn provisional_head(&self, workspace: &str, session: Option<&str>) -> Result<Option<Head>> {
        self.cache
            .as_ref()
            .map(|cache| cache.provisional_head(workspace, session))
            .unwrap_or(Ok(None))
    }
    /// Reauthorize a saved head from native cache after server cursor confirmation.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn reauthorize_saved_head(
        &self,
        token: &str,
        workspace: &str,
        session: &str,
        generation: i64,
        cursor: &Cursor,
    ) -> Result<Option<Head>> {
        self.cache
            .as_ref()
            .map(|cache| {
                cache.reauthorize_saved_head(workspace, session, generation, cursor, token)
            })
            .unwrap_or(Ok(None))
    }
    /// Persist a server-authorized PG projection without exposing its data key
    /// to the viewport. This is the same envelope contract as native R2 history.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn cache_projection(&self, token: &str, projection: &serde_json::Value) -> Result<()> {
        if projection["beforeSequence"].as_i64().is_some() {
            self.cache_and_open_page(token, projection).map(|_| ())
        } else {
            self.cache_and_open_head(token, projection).map(|_| ())
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn parse_projection_envelope(
        projection: &serde_json::Value,
    ) -> Result<(&str, &str, &str, &str, Cursor, TranscriptKey)> {
        let key = projection["transcriptKey"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid_cloud_projection_key"))?;
        let ciphertext = projection["ciphertext"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid_cloud_projection"))?;
        let workspace = projection["workspaceId"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid_cloud_projection"))?;
        let session = projection["sessionId"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid_cloud_projection"))?;
        let cursor: Cursor = serde_json::from_value(projection["cursor"].clone())?;
        let key_object = TranscriptKey::parse(key)?;
        Ok((key, ciphertext, workspace, session, cursor, key_object))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn cache_and_open_head(&self, token: &str, projection: &serde_json::Value) -> Result<Head> {
        let (key, ciphertext, workspace, session, cursor, key_object) =
            Self::parse_projection_envelope(projection)?;
        ensure!(
            projection["beforeSequence"].is_null(),
            "cloud_projection_scope_mismatch"
        );
        let head: Head = key_object.open(workspace, session, &cursor, None, ciphertext)?;
        ensure!(
            head.workspace_id == workspace && head.session_id == session && head.cursor == cursor,
            "cloud_projection_scope_mismatch"
        );
        if let Some(cache) = &self.cache {
            cache.authorize(&head, token, key);
            let _ = cache.write_head(&head, ciphertext);
        }
        Ok(head)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn cache_and_open_page(&self, token: &str, projection: &serde_json::Value) -> Result<Page> {
        let (_, ciphertext, workspace, session, cursor, key_object) =
            Self::parse_projection_envelope(projection)?;
        let before = projection["beforeSequence"]
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("cloud_projection_scope_mismatch"))?;
        let page: Page = key_object.open(workspace, session, &cursor, Some(before), ciphertext)?;
        ensure!(
            page.workspace_id == workspace
                && page.session_id == session
                && page.cursor == cursor
                && page.before_sequence == before,
            "cloud_projection_scope_mismatch"
        );
        if let Some(cache) = &self.cache {
            if let Some(head) = cache.cached_head(workspace, session, token)? {
                ensure!(
                    head.cursor == cursor && head.runtime_generation == page.runtime_generation,
                    "cloud_projection_scope_mismatch"
                );
                let _ = cache.write(&head, before, ciphertext);
            }
        }
        Ok(page)
    }
    async fn get(
        &self,
        token: &str,
        workspace: &str,
        session: &str,
        page: Option<(&Cursor, i64)>,
    ) -> Result<serde_json::Value> {
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid_cloud_api_origin"))?
            .clear()
            .extend([
                "v1",
                "cloud",
                "workspaces",
                workspace,
                "sessions",
                session,
                if page.is_some() {
                    "transcript-message-page"
                } else {
                    "transcript-checkpoint"
                },
            ]);
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("format", FORMAT);
            if let Some((cursor, before)) = page {
                query
                    .append_pair("epoch", &cursor.epoch)
                    .append_pair("version", &cursor.version.to_string())
                    .append_pair("beforeSequence", &before.to_string());
            }
        }
        let requested = url.clone();
        let request = self
            .http
            .get(url)
            .bearer_auth(token)
            .timeout(Duration::from_secs(10));
        let request = if let Some(scope) = &self.scope {
            request.header("x-zuse-workspace", scope)
        } else {
            request
        };
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_credentials_omit().fetch_cache_no_store();
        let response = request
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("cloud_projection_unavailable"))?;
        ensure!(
            response.url() == &requested,
            "cloud_projection_redirect_rejected"
        );
        // A 401 is an expired bearer the next refresh replaces; it says
        // nothing about access. A 403 withdraws this workspace only.
        #[cfg(not(target_arch = "wasm32"))]
        if response.status().as_u16() == 403
            && let Some(cache) = &self.cache
        {
            let _ = cache.forget_workspace(workspace);
        }
        ensure!(
            response.status().is_success(),
            "cloud_projection_read_failed"
        );
        ensure!(
            response
                .content_length()
                .is_none_or(|n| n <= (2 * PAGE_LIMIT) as u64),
            "cloud_projection_too_large"
        );
        use futures::StreamExt;
        let mut stream = response.bytes_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream
            .next()
            .await
            .transpose()
            .map_err(|_| anyhow::anyhow!("cloud_projection_unavailable"))?
        {
            ensure!(
                bytes.len() + chunk.len() <= 2 * PAGE_LIMIT,
                "cloud_projection_too_large"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
    pub async fn head(&self, token: &str, workspace: &str, session: &str) -> Result<Option<Head>> {
        let response = self.get(token, workspace, session, None).await?;
        let access = &response["checkpoint"];
        if access.is_null() {
            return Ok(None);
        }
        let metadata = &access["metadata"];
        ensure!(
            metadata["payloadFormat"] == FORMAT
                && metadata["workspaceId"] == workspace
                && metadata["sessionId"] == session,
            "cloud_projection_scope_mismatch"
        );
        let cursor: Cursor = serde_json::from_value(metadata["cursor"].clone())?;
        let ciphertext = access["ciphertext"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid_cloud_projection"))?;
        ensure!(
            metadata["ciphertextSha256"] == digest(ciphertext.as_bytes())
                && metadata["ciphertextBytes"].as_u64() == Some(ciphertext.len() as u64),
            "cloud_projection_integrity_failed"
        );
        let key = TranscriptKey::parse(
            access["transcriptKey"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid_cloud_projection_key"))?,
        )?;
        let head: Head = key.open(workspace, session, &cursor, None, ciphertext)?;
        ensure!(
            head.schema_version == 1
                && head.payload_format == FORMAT
                && head.workspace_id == workspace
                && head.session_id == session
                && head.chat.id == session
                && head.cursor == cursor
                && metadata["runtimeGeneration"].as_i64() == Some(head.runtime_generation)
                && matches!(head.transcript.frame, TranscriptFrame::Reset { .. }),
            "cloud_projection_scope_mismatch"
        );
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(cache) = &self.cache {
            cache.authorize(&head, token, access["transcriptKey"].as_str().unwrap());
            let _ = cache.write_head(&head, ciphertext);
        }
        Ok(Some(head))
    }
    pub async fn page(&self, token: &str, head: &Head, before: i64) -> Result<Option<Page>> {
        ensure!(before > 0, "invalid_cloud_projection_page");
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(cache) = &self.cache {
            if let Ok(Some((ciphertext, key))) = cache.read(head, before, token) {
                if let Ok(page) = Self::open_page(head, before, &key, &ciphertext) {
                    return Ok(Some(page));
                }
            }
        }
        let response = self
            .get(
                token,
                &head.workspace_id,
                &head.session_id,
                Some((&head.cursor, before)),
            )
            .await?;
        let access = &response["page"];
        if access.is_null() {
            return Ok(None);
        }
        ensure!(
            access["payloadFormat"] == FORMAT && access["beforeSequence"].as_i64() == Some(before),
            "cloud_projection_scope_mismatch"
        );
        let ciphertext = access["ciphertext"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid_cloud_projection"))?;
        ensure!(
            access["ciphertextSha256"] == digest(ciphertext.as_bytes()),
            "cloud_projection_integrity_failed"
        );
        let encoded_key = access["transcriptKey"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("invalid_cloud_projection_key"))?;
        let page = Self::open_page(head, before, encoded_key, ciphertext)?;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(cache) = &self.cache {
            // A full/unavailable cache must not prevent an authorized network read.
            let _ = cache.write(head, before, ciphertext);
        }
        Ok(Some(page))
    }

    fn open_page(head: &Head, before: i64, encoded_key: &str, ciphertext: &str) -> Result<Page> {
        let key = TranscriptKey::parse(encoded_key)?;
        let page: Page = key.open(
            &head.workspace_id,
            &head.session_id,
            &head.cursor,
            Some(before),
            ciphertext,
        )?;
        ensure!(
            page.schema_version == 1
                && page.payload_format == FORMAT
                && page.workspace_id == head.workspace_id
                && page.session_id == head.session_id
                && page.runtime_generation == head.runtime_generation
                && page.cursor == head.cursor
                && page.before_sequence == before
                && page.older_message_sequence.unwrap_or(0) >= 0
                && page.older_message_sequence.unwrap_or(0) < before
                && page.older_message_sequence.unwrap_or(0) + (page.entries.len() as i64) == before,
            "cloud_projection_scope_mismatch"
        );
        Ok(page)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod cache_tests {
    use super::*;
    use serde_json::json;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn fixtures() -> (Head, serde_json::Value, serde_json::Value) {
        let encoded = B64.encode([42; 32]);
        let key = TranscriptKey::parse(&encoded).unwrap();
        let chat = serde_json::from_value(json!({"id":"session","deviceId":"device","title":"Private history","archived":true,"cwd":"/repo","branch":"feature","checkoutId":null,"config":null,"lastMessagePreview":null,"lastMessageAt":null,"createdAt":"2026-10-23T00:00:00Z"})).unwrap();
        let head = Head {
            slack_results: Default::default(),
            agent_usage: None,
            schema_version: 1,
            payload_format: FORMAT.into(),
            workspace_id: "workspace".into(),
            session_id: "session".into(),
            runtime_generation: 2,
            cursor: Cursor {
                epoch: "epoch".into(),
                version: 1,
            },
            chat,
            conversations: vec![],
            transcript: zuse_model::TranscriptUpdate {
                frame: TranscriptFrame::Reset {
                    reset: vec![].into(),
                },
                context_usage: None,
                thread_goal: None,
                rewind: None,
                replay_baseline: None,
                rejected_sends: Vec::new(),
            },
            queue: json!([]),
            queue_paused: true,
            older_message_sequence: Some(1),
        };
        let page = Page {
            schema_version: 1,
            payload_format: FORMAT.into(),
            workspace_id: head.workspace_id.clone(),
            session_id: head.session_id.clone(),
            runtime_generation: 2,
            cursor: head.cursor.clone(),
            before_sequence: 1,
            older_message_sequence: None,
            entries: vec![zuse_model::SessionMessageEntry {
                id: "message".into(),
                role: zuse_model::MessageRole::Assistant,
                parts: vec![zuse_model::MessagePart::Text {
                    id: "part".into(),
                    text: "private cached text".into(),
                }],
                created_at: 1,
                device_id: "device".into(),
                status: None,
                continuation_of: None,
                duration_ms: None,
            }],
        };
        let upload = key
            .seal("workspace", "session", &head.cursor, None, &head)
            .unwrap();
        let checkpoint = json!({"checkpoint":{"metadata":{"payloadFormat":FORMAT,"workspaceId":"workspace","sessionId":"session","runtimeGeneration":2,"cursor":head.cursor,"ciphertextSha256":upload.ciphertext_sha256,"ciphertextBytes":upload.ciphertext.len()},"ciphertext":upload.ciphertext,"transcriptKey":encoded}});
        let upload = key
            .seal("workspace", "session", &head.cursor, Some(1), &page)
            .unwrap();
        let page = json!({"page":{"payloadFormat":FORMAT,"beforeSequence":1,"ciphertext":upload.ciphertext,"ciphertextSha256":upload.ciphertext_sha256,"transcriptKey":encoded}});
        (head, checkpoint, page)
    }

    #[test]
    fn scoped_history_invalidation_preserves_neighbors_and_retires_in_flight_readers() {
        let root = tempfile::tempdir().unwrap();
        let scope = "organization:team";
        let origin = "https://staging.example";
        let reader = |origin: &str, account: &str, scope: &str| {
            Reader::new(origin)
                .unwrap()
                .with_scope(scope)
                .unwrap()
                .with_page_cache(root.path(), account)
                .unwrap()
        };
        let refused = reader(origin, "account", scope);
        let neighbors = [
            reader(origin, "account", "personal"),
            reader(origin, "someone-else", scope),
            reader("https://production.example", "account", scope),
        ];
        let (head, checkpoint, _) = fixtures();
        let projection = json!({
            "workspaceId":"workspace","sessionId":"session","cursor":head.cursor,
            "beforeSequence":null,"ciphertext":checkpoint["checkpoint"]["ciphertext"],
            "transcriptKey":checkpoint["checkpoint"]["transcriptKey"],
        });
        for cached in std::iter::once(&refused).chain(&neighbors) {
            cached.cache_projection("token", &projection).unwrap();
            assert!(
                cached
                    .provisional_head("workspace", Some("session"))
                    .unwrap()
                    .is_some()
            );
        }

        Reader::invalidate_native_scope(
            root.path(),
            "https://staging.example/",
            Some(scope),
            "account",
            None,
        )
        .unwrap();
        refused.cache_projection("token", &projection).unwrap();
        assert!(
            reader(origin, "account", scope)
                .provisional_head("workspace", Some("session"))
                .unwrap()
                .is_none()
        );
        for neighbor in neighbors {
            assert!(
                neighbor
                    .provisional_head("workspace", Some("session"))
                    .unwrap()
                    .is_some()
            );
        }
        let reauthorized = reader(origin, "account", scope);
        reauthorized.cache_projection("token", &projection).unwrap();
        assert!(
            reauthorized
                .provisional_head("workspace", Some("session"))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn pg_opening_heads_and_pages_are_encrypted_scoped_bounded_and_purged() {
        let (head, checkpoint, page) = fixtures();
        let root = tempfile::tempdir().unwrap();
        let reader = Reader::new("https://staging.example")
            .unwrap()
            .with_page_cache(root.path(), "account-a")
            .unwrap();
        let projection = json!({"workspaceId":"workspace","sessionId":"session","cursor":head.cursor,"beforeSequence":null,"ciphertext":checkpoint["checkpoint"]["ciphertext"],"transcriptKey":checkpoint["checkpoint"]["transcriptKey"]});
        reader.cache_projection("token-a", &projection).unwrap();
        assert!(
            reader
                .cached_head("token-a", "workspace", "session")
                .unwrap()
                .is_some()
        );
        assert!(
            reader
                .cached_head("other-token", "workspace", "session")
                .unwrap()
                .is_none()
        );
        let projection = json!({"workspaceId":"workspace","sessionId":"session","cursor":head.cursor,"beforeSequence":1,"ciphertext":page["page"]["ciphertext"],"transcriptKey":page["page"]["transcriptKey"]});
        reader.cache_projection("token-a", &projection).unwrap();
        assert!(
            reader
                .cache
                .as_ref()
                .unwrap()
                .read(&head, 1, "token-a")
                .unwrap()
                .is_some()
        );
        for (origin, account, scope) in [
            ("https://production.example", "account-a", "personal"),
            ("https://staging.example", "account-b", "personal"),
            ("https://staging.example", "account-a", "organization:org"),
        ] {
            let other = Reader::new(origin)
                .unwrap()
                .with_scope(scope)
                .unwrap()
                .with_page_cache(root.path(), account)
                .unwrap();
            assert!(
                other
                    .cached_head("token-a", "workspace", "session")
                    .unwrap()
                    .is_none()
            );
        }
        let bytes = std::fs::read(root.path().join("encrypted-pages.sqlite3")).unwrap();
        assert!(
            !bytes
                .windows(b"Private history".len())
                .any(|window| window == b"Private history")
        );
        assert!(
            !bytes
                .windows(b"private cached text".len())
                .any(|window| window == b"private cached text")
        );
        Reader::clear_native_cache(root.path()).unwrap();
        assert!(
            reader
                .cached_head("token-a", "workspace", "session")
                .unwrap()
                .is_none()
        );
        assert!(
            reader
                .cache
                .as_ref()
                .unwrap()
                .read(&head, 1, "token-a")
                .unwrap()
                .is_none()
        );
        let db = rusqlite::Connection::open(root.path().join("encrypted-pages.sqlite3")).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM encrypted_pages", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        for version in 0..300 {
            let mut head = head.clone();
            head.cursor.version = version;
            reader
                .cache
                .as_ref()
                .unwrap()
                .write(&head, 1, "ciphertext-only")
                .unwrap();
        }
        assert!(
            db.query_row("SELECT count(*) FROM encrypted_pages", [], |row| row
                .get::<_, i64>(0))
                .unwrap()
                <= 256
        );
    }

    #[test]
    fn reauthorize_saved_head_grants_lease_after_restart_and_returns_opened_head() {
        let (head, checkpoint, page) = fixtures();
        let root = tempfile::tempdir().unwrap();
        let writer = Reader::new("https://staging.example")
            .unwrap()
            .with_page_cache(root.path(), "account-a")
            .unwrap();
        let head_projection = json!({
            "workspaceId": "workspace",
            "sessionId": "session",
            "cursor": head.cursor,
            "beforeSequence": null,
            "ciphertext": checkpoint["checkpoint"]["ciphertext"],
            "transcriptKey": checkpoint["checkpoint"]["transcriptKey"]
        });
        let opened_head = writer
            .cache_and_open_head("token-a", &head_projection)
            .unwrap();
        assert_eq!(opened_head.cursor, head.cursor);
        let page_projection = json!({
            "workspaceId": "workspace",
            "sessionId": "session",
            "cursor": head.cursor,
            "beforeSequence": 1,
            "ciphertext": page["page"]["ciphertext"],
            "transcriptKey": page["page"]["transcriptKey"]
        });
        let opened_page = writer
            .cache_and_open_page("token-a", &page_projection)
            .unwrap();
        assert_eq!(opened_page.before_sequence, 1);

        // Simulate a restarted/fresh process with cleared in-memory leases.
        writer
            .cache
            .as_ref()
            .unwrap()
            .clear_in_memory_leases_for_test();
        assert!(
            writer
                .cached_head("token-a", "workspace", "session")
                .unwrap()
                .is_none()
        );
        assert!(
            writer
                .provisional_head("workspace", Some("session"))
                .unwrap()
                .is_some()
        );
        assert!(
            writer
                .cached_head("token-a", "workspace", "session")
                .unwrap()
                .is_none()
        );
        assert!(
            writer
                .reauthorize_saved_head(
                    "token-a",
                    "workspace",
                    "session",
                    head.runtime_generation + 1,
                    &head.cursor
                )
                .unwrap()
                .is_none()
        );
        let reauthorized = writer
            .reauthorize_saved_head(
                "token-a",
                "workspace",
                "session",
                head.runtime_generation,
                &head.cursor,
            )
            .unwrap()
            .unwrap();
        assert_eq!(reauthorized.cursor, head.cursor);
        assert!(
            writer
                .cached_head("token-a", "workspace", "session")
                .unwrap()
                .is_some()
        );
        assert!(
            writer
                .cache
                .as_ref()
                .unwrap()
                .read(&head, 1, "token-a")
                .unwrap()
                .is_some()
        );
    }
}
