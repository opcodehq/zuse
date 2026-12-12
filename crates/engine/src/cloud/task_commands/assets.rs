//! Bounded temporary attachment bytes, scoped to actor/organization/computer.
//! Never written to config, transcript, disk cache or guest RPC.
//!
//! A file headed for a computer's server storage goes straight to object
//! storage: the cloud service hands out signed part links, each chunk is
//! sealed here under the file's key and PUT to its link, and the service
//! only records the commit. The bytes never pass through the service. A
//! service without links takes the chunks itself, as before.
use super::*;
use base64::engine::general_purpose::STANDARD;
use std::{collections::BTreeMap, sync::Mutex};
use zeroize::Zeroizing;
use zuse_protocol::cloud_assets as wire;
type Key = (String, Option<String>, String, String);
#[derive(Default)]
pub(super) struct Manager(
    Mutex<std::collections::HashMap<Key, Upload>>,
    Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
    /// Where each upload's chunks go.
    Mutex<std::collections::HashMap<Key, Route>>,
    /// Held while an upload's links are being asked for, so the chunks sent
    /// side by side share one request instead of each making their own.
    Mutex<std::collections::HashMap<Key, std::sync::Arc<tokio::sync::Mutex<()>>>>,
);
/// Where an upload's chunks go.
#[derive(Clone)]
enum Route {
    /// Straight to object storage through these links, for a file of `size`.
    Direct {
        start: std::sync::Arc<wire::DirectUpload>,
        size: usize,
    },
    /// Through the cloud service (one without links).
    Service,
}
const TOO_LARGE: &str = "Cloud attachments must be 20 MB or smaller.";
/// A direct-only chunk for a service that hands out no links.
const DIRECT_UNAVAILABLE: &str = "This cloud service can't take files straight to storage yet.";
/// Links are asked for again this long before they expire.
const LINK_MARGIN_MS: i64 = 60_000;
/// One sealed part's PUT or GET to object storage.
const PART_TIMEOUT: Duration = Duration::from_secs(60);
struct Upload {
    parts: BTreeMap<usize, Zeroizing<Vec<u8>>>,
    /// Parts object storage already accepted: a resend (a retry after a
    /// dropped connection) skips them instead of uploading them again.
    landed: std::collections::BTreeSet<usize>,
    at: i64,
    shared_budget: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
    reserved: usize,
}
impl Drop for Upload {
    fn drop(&mut self) {
        if let Some(budget) = &self.shared_budget {
            budget.fetch_sub(self.reserved, std::sync::atomic::Ordering::AcqRel);
        }
    }
}
fn key(account: &str, organization: Option<&str>, workspace: &str, upload: &str) -> Key {
    (
        account.into(),
        organization.map(str::to_owned),
        workspace.into(),
        upload.into(),
    )
}
impl Manager {
    pub(super) fn hosted() -> Self {
        static BUDGET: std::sync::OnceLock<std::sync::Arc<std::sync::atomic::AtomicUsize>> =
            std::sync::OnceLock::new();
        Self(
            Mutex::default(),
            Some(
                BUDGET
                    .get_or_init(|| std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)))
                    .clone(),
            ),
            Mutex::default(),
            Mutex::default(),
        )
    }
    /// The gate `k`'s link requests take turns through.
    fn gate(&self, k: &Key) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        let mut all = self.3.lock().unwrap_or_else(|e| e.into_inner());
        if all.len() >= 256 {
            all.retain(|_, gate| std::sync::Arc::strong_count(gate) > 1);
        }
        all.entry(k.clone()).or_default().clone()
    }
    fn route(&self, k: &Key) -> Option<Route> {
        let now = chrono::Utc::now().timestamp_millis();
        self.2
            .lock()
            .ok()?
            .get(k)
            .filter(|route| match route {
                Route::Direct { start, .. } => start.expires_at - LINK_MARGIN_MS > now,
                Route::Service => true,
            })
            .cloned()
    }
    /// Whether `k`'s chunks went straight to object storage (links may have
    /// expired since; the commit doesn't need them).
    fn direct(&self, k: &Key) -> bool {
        self.2
            .lock()
            .is_ok_and(|all| matches!(all.get(k), Some(Route::Direct { .. })))
    }
    fn set_route(&self, k: Key, route: Route) {
        if let Ok(mut all) = self.2.lock() {
            // Bounded: drop routes no unfinished upload can still need.
            if all.len() >= 256 {
                let now = chrono::Utc::now().timestamp_millis();
                all.retain(|_, route| {
                    matches!(route, Route::Direct { start, .. } if start.expires_at + 3_600_000 > now)
                });
            }
            all.insert(k, route);
        }
    }

    fn part(&self, k: Key, seq: usize, bytes: Vec<u8>) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        let mut all = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Cloud upload staging is unavailable."))?;
        all.retain(|scope, u| scope.0 == k.0 && scope.1 == k.1 && u.at > now - 600_000);
        ensure!(
            seq < 4096 && bytes.len() <= zuse_protocol::cloud_assets::CHUNK_BYTES,
            "Cloud upload chunk exceeds its bound."
        );
        if let Some(old) = all.get(&k).and_then(|u| u.parts.get(&seq)) {
            ensure!(old.as_slice() == bytes, "Cloud upload identity changed.");
            return Ok(());
        }
        let total: usize = all
            .values()
            .flat_map(|u| u.parts.values())
            .map(|p| p.len())
            .sum();
        ensure!(
            all.contains_key(&k) || all.len() < 32,
            "Too many unfinished cloud uploads."
        );
        ensure!(
            total + bytes.len() <= 64 * 1024 * 1024,
            "Cloud uploads reached their temporary memory limit."
        );
        let u = all.entry(k).or_insert_with(|| Upload {
            parts: BTreeMap::new(),
            landed: Default::default(),
            at: now,
            shared_budget: self.1.clone(),
            reserved: 0,
        });
        ensure!(
            u.parts.values().map(|p| p.len()).sum::<usize>() + bytes.len()
                <= zuse_protocol::cloud_assets::MAX_BYTES,
            TOO_LARGE
        );
        if let Some(budget) = &u.shared_budget {
            ensure!(
                budget
                    .fetch_update(
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                        |used| used
                            .checked_add(bytes.len())
                            .filter(|n| *n <= 64 * 1024 * 1024)
                    )
                    .is_ok(),
                "Hosted browser uploads reached their shared memory limit. Finish or cancel an earlier upload."
            );
            u.reserved += bytes.len();
        }
        u.parts.insert(seq, Zeroizing::new(bytes));
        u.at = now;
        Ok(())
    }
    /// Whether object storage already holds part `seq` of `k`.
    fn landed(&self, k: &Key, seq: usize) -> bool {
        self.0
            .lock()
            .is_ok_and(|all| all.get(k).is_some_and(|u| u.landed.contains(&seq)))
    }
    fn set_landed(&self, k: &Key, seq: usize) {
        if let Ok(mut all) = self.0.lock()
            && let Some(u) = all.get_mut(k)
        {
            u.landed.insert(seq);
        }
    }
    /// Drop `k`'s links (storage refused one): the next try asks for fresh ones.
    fn forget_route(&self, k: &Key) {
        if let Ok(mut all) = self.2.lock() {
            all.remove(k);
        }
    }
    fn assembled(&self, k: &Key) -> Result<Zeroizing<Vec<u8>>> {
        let all = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Cloud upload staging is unavailable."))?;
        let u = all
            .get(k)
            .filter(|u| u.at > chrono::Utc::now().timestamp_millis() - 600_000)
            .ok_or_else(|| anyhow::anyhow!("Attachment staging expired. Attach the file again."))?;
        let mut bytes = Zeroizing::new(Vec::new());
        for (expected, (seq, part)) in u.parts.iter().enumerate() {
            ensure!(expected == *seq, "Attachment has missing chunks.");
            bytes.extend_from_slice(part);
        }
        ensure!(!bytes.is_empty(), "Cloud attachments cannot be empty.");
        Ok(bytes)
    }
    fn remove(&self, k: &Key) {
        if let Ok(mut all) = self.0.lock() {
            all.remove(k);
        }
        if let Ok(mut all) = self.2.lock() {
            all.remove(k);
        }
        if let Ok(mut all) = self.3.lock() {
            all.remove(k);
        }
    }
    pub(super) fn revoke(&self, account: &str, organization: Option<&str>, workspace: &str) {
        let other =
            |k: &Key| !(k.0 == account && k.1.as_deref() == organization && k.2 == workspace);
        if let Ok(mut all) = self.0.lock() {
            all.retain(|k, _| other(k));
        }
        if let Ok(mut all) = self.2.lock() {
            all.retain(|k, _| other(k));
        }
        if let Ok(mut all) = self.3.lock() {
            all.retain(|k, _| other(k));
        }
    }
}

/// Whether the cloud service can't hand out part links (an older service, or
/// one without object storage links): its chunks go through it instead.
fn links_unsupported(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<CloudHttpFailure>()
        .is_some_and(|CloudHttpFailure(status, code)| {
            (status.as_u16() == 404 && code.is_none())
                || matches!(
                    code.as_deref(),
                    Some("cloud_object_links_unsupported" | "cloud_direct_upload_schema_required")
                )
        })
}

/// Where `k`'s chunks go: links from the service, cached until near expiry.
#[allow(clippy::too_many_arguments)]
async fn route(
    api: &CloudApi,
    token: &str,
    organization: Option<&str>,
    workspace: &str,
    upload: &str,
    k: &Key,
    size: usize,
) -> Result<Route> {
    if let Some(route) = api.task_commands.uploads.route(k) {
        return Ok(route);
    }
    // Chunks sent side by side wait for the first one's links.
    let gate = api.task_commands.uploads.gate(k);
    let _turn = gate.lock().await;
    if let Some(route) = api.task_commands.uploads.route(k) {
        return Ok(route);
    }
    let body = serde_json::to_value(wire::DirectStart {
        idempotency_key: format!("workspace:{workspace}"),
        upload_id: upload.into(),
        size_bytes: size,
    })?;
    let route = match api
        .request_scoped(
            token,
            &["v1", "cloud", "workspaces", workspace, "assets", "uploads"],
            Some(body),
            organization,
            &[],
        )
        .await
    {
        Ok(value) => {
            let start: wire::DirectUpload = serde_json::from_value(value)?;
            ensure!(
                start.parts.len() == wire::part_count(size)
                    && start.parts.iter().enumerate().all(|(i, l)| l.seq == i)
                    && wire::cipher::key(&start.key).is_some(),
                "Cloud upload links are invalid."
            );
            Route::Direct {
                start: std::sync::Arc::new(start),
                size,
            }
        }
        Err(error) if links_unsupported(&error) => Route::Service,
        Err(error) => return Err(error),
    };
    api.task_commands
        .uploads
        .set_route(k.clone(), route.clone());
    Ok(route)
}

/// Seal one chunk under its file's key and PUT it to its link. A part that is
/// already there (an earlier attempt landed) is the same bytes: sealing is
/// deterministic and the link only ever creates.
async fn put_part(
    api: &CloudApi,
    start: &wire::DirectUpload,
    size: usize,
    seq: usize,
    bytes: &[u8],
) -> Result<()> {
    let link = start
        .parts
        .get(seq)
        .filter(|link| link.seq == seq)
        .ok_or_else(|| anyhow::anyhow!("Cloud upload chunk is out of range."))?;
    ensure!(
        bytes.len() == wire::part_len(size, seq),
        "Cloud upload chunk size changed."
    );
    let key = Zeroizing::new(
        wire::cipher::key(&start.key)
            .ok_or_else(|| anyhow::anyhow!("Cloud upload key is invalid."))?,
    );
    let sealed = wire::cipher::seal(&key, &start.asset_id, seq, size, bytes);
    let url = object_url(&link.url)?;
    let response = api
        .http
        .put(url)
        .header("if-none-match", "*")
        .timeout(PART_TIMEOUT)
        .body(sealed)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Cloud attachment storage could not be reached."))?;
    let status = response.status();
    ensure!(
        status.is_success() || status == reqwest::StatusCode::PRECONDITION_FAILED,
        "Cloud attachment storage refused the upload ({status})."
    );
    Ok(())
}

/// A signed object link: HTTPS only (plain HTTP just for a loopback test service).
fn object_url(link: &str) -> Result<reqwest::Url> {
    let url =
        reqwest::Url::parse(link).map_err(|_| anyhow::anyhow!("Cloud upload link is invalid."))?;
    let loopback = url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && loopback),
        "Cloud upload link is invalid."
    );
    Ok(url)
}

/// One page of a directly uploaded file for a reader: the sealed part holding
/// `offset`, fetched from object storage and opened here, from `offset` to
/// the end of that part.
async fn read_direct(api: &CloudApi, value: &Value, offset: usize) -> Result<Value> {
    let asset: Asset = serde_json::from_value(value["asset"].clone())?;
    let links: wire::Links = serde_json::from_value(value["links"].clone())?;
    let size = asset.size_bytes;
    ensure!(
        size > 0 && size <= wire::MAX_BYTES && offset <= size,
        "Cloud attachment read is out of range."
    );
    if offset == size {
        return Ok(
            json!({"asset":asset,"name":asset.original_name,"mimeType":asset.mime_type,"data":"","nextOffset":size,"done":true}),
        );
    }
    let seq = offset / wire::PART_BYTES;
    let link = links
        .parts
        .get(seq)
        .filter(|link| link.seq == seq && links.parts.len() == wire::part_count(size))
        .ok_or_else(|| anyhow::anyhow!("Cloud attachment links are invalid."))?;
    let key = Zeroizing::new(
        wire::cipher::key(&links.key)
            .ok_or_else(|| anyhow::anyhow!("Cloud attachment key is invalid."))?,
    );
    let response = api
        .http
        .get(object_url(&link.url)?)
        .timeout(PART_TIMEOUT)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Cloud attachment storage could not be reached."))?;
    ensure!(
        response.status().is_success()
            && response
                .content_length()
                .is_none_or(|n| n <= (wire::PART_BYTES + wire::PART_TAG_BYTES) as u64),
        "Cloud attachment is unavailable."
    );
    let sealed = response
        .bytes()
        .await
        .map_err(|_| anyhow::anyhow!("Cloud attachment storage could not be reached."))?;
    let plain = Zeroizing::new(
        wire::cipher::open(&key, &asset.asset_id, seq, size, &sealed)
            .filter(|plain| plain.len() == wire::part_len(size, seq))
            .ok_or_else(|| anyhow::anyhow!("The cloud attachment could not be verified."))?,
    );
    let start = seq * wire::PART_BYTES;
    let end = start + plain.len();
    Ok(
        json!({"asset":asset,"name":asset.original_name,"mimeType":asset.mime_type,"data":STANDARD.encode(&plain[offset - start..]),"nextOffset":end,"done":end == size}),
    )
}
fn mime(name: &str) -> Result<&'static str> {
    Ok(
        match std::path::Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "avif" => "image/avif",
            "pdf" => "application/pdf",
            "txt" => "text/plain",
            "md" | "markdown" => "text/markdown",
            "json" => "application/json",
            "zip" => "application/zip",
            _ => anyhow::bail!("This attachment type is unavailable for cloud tasks."),
        },
    )
}
pub(in crate::cloud) async fn forward(
    api: &CloudApi,
    auth: &Auth,
    account: &str,
    organization: Option<&str>,
    workspace: &str,
    name: &str,
    p: Value,
) -> Result<Value> {
    scoped(auth, account, organization)?;
    let token = auth.access_token().await?;
    scoped(auth, account, organization)?;
    if name == methods::READ_ATTACHMENT_CHUNK {
        let asset = parse_asset_ref(p["path"].as_str().unwrap_or_default())?;
        let value = api
            .request_scoped(
                &token,
                &[
                    "v1",
                    "cloud",
                    "workspaces",
                    workspace,
                    "assets",
                    &asset.asset_id,
                    "chunks",
                ],
                None,
                organization,
                &[(
                    "offset".into(),
                    p["offset"].as_u64().unwrap_or(0).to_string(),
                )],
            )
            .await?;
        scoped(auth, account, organization)?;
        let actual: Asset = serde_json::from_value(value["asset"].clone())?;
        ensure!(asset == actual, "Cloud attachment binding changed.");
        // Uploaded directly: read it from object storage the same way.
        if value.get("links").is_some_and(|links| !links.is_null()) {
            let offset = usize::try_from(p["offset"].as_u64().unwrap_or(0))?;
            return read_direct(api, &value, offset).await;
        }
        return Ok(value);
    }
    let upload = string(&p, "uploadId")?;
    ensure!(
        upload.len() <= 64
            && upload
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
        "Invalid cloud upload identity."
    );
    let k = key(account, organization, workspace, &upload);
    if name == wire::DISCARD {
        // Its chip left the draft before Send: forget the bytes held here and
        // have the service delete what reached object storage. A service
        // without the action lets the upload expire instead.
        api.task_commands.uploads.remove(&k);
        let body = serde_json::to_value(wire::DirectDiscard {
            idempotency_key: format!("workspace:{workspace}"),
            upload_id: upload,
        })?;
        let path = [
            "v1",
            "cloud",
            "workspaces",
            workspace,
            "assets",
            "uploads",
            "discard",
        ];
        return match api
            .request_scoped(&token, &path, Some(body), organization, &[])
            .await
        {
            Ok(value) => {
                scoped(auth, account, organization)?;
                Ok(value)
            }
            Err(error) if links_unsupported(&error) => {
                Ok(json!({"workspaceId":workspace,"discarded":false}))
            }
            Err(error) => Err(error),
        };
    }
    if name == methods::UPLOAD_CHUNK {
        let seq = p["seq"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| anyhow::anyhow!("Cloud upload sequence is missing."))?;
        let data = p["data"]
            .as_str()
            .filter(|s| s.len() <= zuse_protocol::cloud_assets::CHUNK_BYTES * 4 / 3 + 8)
            .ok_or_else(|| anyhow::anyhow!("Invalid cloud upload chunk."))?;
        // Apps that send the file's size get it stored without this service
        // ever holding the bytes. A file over the limit stops here: it never
        // goes through the service either.
        let size = p["size"]
            .as_u64()
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
        ensure!(size.is_none_or(|n| n <= wire::MAX_BYTES), TOO_LARGE);
        let size = size.filter(|n| *n > 0);
        let bytes = Zeroizing::new(STANDARD.decode(data)?);
        api.task_commands
            .uploads
            .part(k.clone(), seq, bytes.to_vec())?;
        let direct_only = p["directOnly"] == true;
        ensure!(
            !direct_only || size.is_some(),
            "Cloud upload size is missing."
        );
        let route = match size {
            Some(size) => {
                Some(route(api, &token, organization, workspace, &upload, &k, size).await?)
            }
            None => None,
        };
        // A file uploaded ahead of Send goes only straight to object storage:
        // a service without links never receives its bytes.
        if direct_only && !matches!(route, Some(Route::Direct { .. })) {
            api.task_commands.uploads.remove(&k);
            anyhow::bail!(DIRECT_UNAVAILABLE);
        }
        if let Some(Route::Direct { start, size }) = route {
            scoped(auth, account, organization)?;
            if !api.task_commands.uploads.landed(&k, seq) {
                if let Err(error) = put_part(api, &start, size, seq, &bytes).await {
                    // Links storage refuses (expired by its clock) are not
                    // reused: the retry gets fresh ones.
                    api.task_commands.uploads.forget_route(&k);
                    return Err(error);
                }
                api.task_commands.uploads.set_landed(&k, seq);
            }
            scoped(auth, account, organization)?;
            return Ok(json!({"workspaceId":workspace,"assetId":start.asset_id,"seq":seq}));
        }
        let encoded = URL_SAFE_NO_PAD.encode(&*bytes);
        let result=api.request_scoped(&token,&["v1","cloud","workspaces",workspace,"assets","chunks"],Some(json!({"idempotencyKey":format!("workspace:{workspace}"),"uploadId":upload,"seq":seq,"bytes":encoded})),organization,&[]).await;
        scoped(auth, account, organization)?;
        return result;
    }
    ensure!(
        name == methods::UPLOAD_COMMIT,
        "Unsupported cloud asset action."
    );
    let file_name = string(&p, "fileName")?;
    let bytes = api.task_commands.uploads.assembled(&k)?;
    let commit = if api.task_commands.uploads.direct(&k) {
        "uploads/commit"
    } else {
        "commit"
    };
    let commit: Vec<&str> = commit.split('/').collect();
    let path: Vec<&str> = ["v1", "cloud", "workspaces", workspace, "assets"]
        .into_iter()
        .chain(commit)
        .collect();
    let result=api.request_scoped(&token,&path,Some(json!({"idempotencyKey":format!("workspace:{workspace}"),"uploadId":upload,"mimeType":mime(&file_name)?,"originalName":file_name,"sizeBytes":bytes.len(),"sha256":URL_SAFE_NO_PAD.encode(Sha256::digest(bytes.as_slice()))})),organization,&[]).await?;
    scoped(auth, account, organization)?;
    let asset: Asset = serde_json::from_value(result["asset"].clone())?;
    ensure!(
        asset.size_bytes == bytes.len()
            && asset.sha256 == URL_SAFE_NO_PAD.encode(Sha256::digest(bytes.as_slice())),
        "Cloud upload receipt does not match its bytes."
    );
    let path = asset_ref(&asset)?;
    api.task_commands.uploads.remove(&k);
    Ok(json!({"path":path,"asset":asset,"name":asset.original_name,"mimeType":asset.mime_type}))
}
