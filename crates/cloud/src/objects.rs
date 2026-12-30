//! Immutable R2 objects through the S3 API. Bodies and credentials never enter errors.
pub mod probe;
use crate::error::ApiError;
use async_trait::async_trait;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::{env, sync::Arc, time::Duration};

pub const MAX_OBJECT_BYTES: usize = 4 * 1024 * 1024;
#[async_trait]
pub trait Objects: Send + Sync {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError>;
    /// An existing object must contain exactly the same bytes.
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError>;
    fn supports_purge(&self) -> bool {
        false
    }
    /// Delete one bounded page. True only after an empty, scoped listing proves completion.
    async fn purge_prefix(&self, _prefix: &str) -> Result<bool, ApiError> {
        Err(ApiError::unavailable("cloud_object_purge_unsupported"))
    }
    /// Delete one object inside a workspace. A missing object is already deleted.
    async fn delete_object(&self, _key: &str) -> Result<(), ApiError> {
        Err(ApiError::unavailable("cloud_object_delete_unsupported"))
    }
    async fn get_archive(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        self.get(key).await
    }
    async fn get_asset(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        self.get_archive(key).await
    }
    async fn put_archive(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        self.put(key, bytes).await
    }
    /// A short-lived signed link for one request on an immutable workspace or publication object, so
    /// its bytes move between object storage and the app or computer without
    /// passing through this server.
    fn presign(&self, _request: Presign, _key: &str, _now_ms: i64) -> Result<String, ApiError> {
        Err(ApiError::unavailable("cloud_object_links_unsupported"))
    }
    /// An object's size without its body; `None` when it doesn't exist.
    async fn size(&self, key: &str) -> Result<Option<u64>, ApiError> {
        Ok(self.get_archive(key).await?.map(|bytes| bytes.len() as u64))
    }
}
/// What a signed object link allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presign {
    /// Read the object.
    Get,
    /// Create the object once (`If-None-Match: *`) with exactly this many bytes.
    Put { length: usize },
}
pub struct R2 {
    http: reqwest::Client,
    /// Archive chunks only; see [`R2::archive_request`].
    archive_http: reqwest::Client,
    endpoint: reqwest::Url,
    bucket: String,
    access: String,
    secret: zeroize::Zeroizing<String>,
}
impl R2 {
    pub fn from_env() -> anyhow::Result<Option<Arc<dyn Objects>>> {
        let values = [
            "CLOUD_TRANSCRIPT_R2_ENDPOINT",
            "CLOUD_TRANSCRIPT_R2_BUCKET",
            "CLOUD_TRANSCRIPT_R2_ACCESS_KEY_ID",
            "CLOUD_TRANSCRIPT_R2_SECRET_ACCESS_KEY",
        ]
        .map(|k| env::var(k).ok());
        if values.iter().all(Option::is_none) {
            return Ok(None);
        }
        let [endpoint, bucket, access, secret] = values.map(|v| v.unwrap_or_default());
        Ok(Some(Arc::new(Self::new(
            &endpoint, &bucket, &access, &secret,
        )?)))
    }
    pub fn new(endpoint: &str, bucket: &str, access: &str, secret: &str) -> anyhow::Result<Self> {
        let url =
            reqwest::Url::parse(endpoint).map_err(|_| anyhow::anyhow!("Invalid R2 endpoint"))?;
        let secure = url.scheme() == "https";
        #[cfg(feature = "local-acceptance")]
        let secure = secure || crate::local_acceptance::loopback_http(&url);
        anyhow::ensure!(
            secure
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none(),
            "R2 requires an HTTPS origin"
        );
        anyhow::ensure!(
            !bucket.is_empty()
                && bucket.len() <= 63
                && bucket.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || b == b'-'
                    || b == b'.'),
            "Invalid R2 bucket"
        );
        anyhow::ensure!(
            !access.is_empty()
                && access.len() <= 256
                && access.bytes().all(|b| b.is_ascii_alphanumeric())
                && !secret.is_empty()
                && secret.len() <= 1024,
            "Invalid R2 credentials"
        );
        let client = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(20))
        };
        Ok(Self {
            http: client().build()?,
            archive_http: client().pool_max_idle_per_host(0).build()?,
            endpoint: url,
            bucket: bucket.into(),
            access: access.into(),
            secret: zeroize::Zeroizing::new(secret.into()),
        })
    }
    async fn request(
        &self,
        method: reqwest::Method,
        key: &str,
        body: Option<&[u8]>,
        limit: usize,
    ) -> Result<reqwest::Response, ApiError> {
        if !valid_key(key) || body.is_some_and(|b| b.len() > limit) {
            return Err(failed());
        }
        // Encode literal percent signs again: reference object names already contain encodeURIComponent segments.
        let path = format!("/{}/{}", self.bucket, encode(key, true));
        self.request_path(method, &path, "", body, limit).await
    }
    /// One archive chunk request on a connection of its own. R2 answers a
    /// chunk that already exists with 412 before reading the ~5 MB body, then
    /// closes that connection; a pooled client hands the dead connection to
    /// the next request, which fails with "connection closed before message
    /// completed" (about one request in six after a 412 in production). A
    /// new TLS connection per multi-megabyte chunk costs little.
    async fn archive_request(
        &self,
        method: reqwest::Method,
        key: &str,
        body: Option<&[u8]>,
    ) -> Result<reqwest::Response, ApiError> {
        if !valid_key(key) || body.is_some_and(|b| b.len() > ARCHIVE_LIMIT) {
            return Err(failed());
        }
        let path = format!("/{}/{}", self.bucket, encode(key, true));
        self.request_path_on(&self.archive_http, method, &path, "", body, ARCHIVE_LIMIT)
            .await
    }
    async fn request_path(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &str,
        body: Option<&[u8]>,
        limit: usize,
    ) -> Result<reqwest::Response, ApiError> {
        self.request_path_on(&self.http, method, path, query, body, limit)
            .await
    }
    async fn request_path_on(
        &self,
        client: &reqwest::Client,
        method: reqwest::Method,
        path: &str,
        query: &str,
        body: Option<&[u8]>,
        limit: usize,
    ) -> Result<reqwest::Response, ApiError> {
        if body.is_some_and(|b| b.len() > limit) {
            return Err(failed());
        }
        let mut url = self.endpoint.clone();
        url.set_path(path);
        if !query.is_empty() {
            url.set_query(Some(query));
        }
        if url.path() != path {
            return Err(failed());
        }
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().ok_or_else(failed)?),
            None => url.host_str().ok_or_else(failed)?.into(),
        };
        let date = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let bytes = body.unwrap_or_default();
        let digest = hex(&Sha256::digest(bytes));
        let authorization = sign_query(
            &self.access,
            &self.secret,
            "auto",
            method.as_str(),
            path,
            query,
            &host,
            &date,
            &digest,
            body.is_some(),
        );
        let mut authorization =
            reqwest::header::HeaderValue::from_str(&authorization).map_err(|_| failed())?;
        authorization.set_sensitive(true);
        let mut request = client
            .request(method, url)
            .header("x-amz-date", date)
            .header("x-amz-content-sha256", digest)
            .header("authorization", authorization);
        if let Some(bytes) = body {
            request = request.header("if-none-match", "*").body(bytes.to_vec());
        }
        request.send().await.map_err(|_| failed())
    }
}
fn failed() -> ApiError {
    ApiError::unavailable("cloud_transcript_store_unavailable")
}
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 2048 && !key.split('/').any(|s| s == "." || s == "..")
}
/// The largest archive object: one sealed chunk.
const ARCHIVE_LIMIT: usize = 6 * 1024 * 1024;
/// Object storage can still drop or 5xx a request. A backup is hundreds of
/// chunks and older capture helpers abort on the first rejected one, so the
/// server retries. Archive objects are content-addressed and created once
/// (`If-None-Match: *`), so repeating a PUT or GET is safe.
const ARCHIVE_ATTEMPTS: u32 = 4;
/// No new attempt starts after this, so one chunk request stays well inside
/// the capture helper's 60 second timeout (each attempt has its own 20 s cap).
const ARCHIVE_RETRY_WINDOW: Duration = Duration::from_secs(15);
const ARCHIVE_BACKOFF: Duration = Duration::from_millis(250);
/// Why one archive request failed: worth another attempt, or final.
enum ArchiveFailure {
    /// No response (`None`) or a status that can succeed on retry.
    Transient(Option<u16>),
    Final(ApiError),
}
impl ArchiveFailure {
    fn status(status: reqwest::StatusCode) -> Self {
        let code = status.as_u16();
        // 408/429/5xx are storage-side; R2 answers 409 to a conditional write
        // racing another one on the same key.
        if status.is_server_error() || matches!(code, 408 | 409 | 429) {
            Self::Transient(Some(code))
        } else {
            tracing::warn!(status = code, "Archive object request rejected by storage");
            Self::Final(failed())
        }
    }
}
/// Runs one archive request until it succeeds, fails for good, or runs out of
/// attempts or time. Logs only the operation and storage status, never keys.
async fn retry_archive<T, F, Fut>(operation: &'static str, mut once: F) -> Result<T, ApiError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, ArchiveFailure>>,
{
    let started = std::time::Instant::now();
    let mut attempt = 1;
    loop {
        let status = match once().await {
            Ok(value) => {
                if attempt > 1 {
                    tracing::info!(operation, attempt, "Archive object request recovered");
                }
                return Ok(value);
            }
            Err(ArchiveFailure::Final(error)) => return Err(error),
            Err(ArchiveFailure::Transient(status)) => status,
        };
        if attempt >= ARCHIVE_ATTEMPTS || started.elapsed() >= ARCHIVE_RETRY_WINDOW {
            tracing::warn!(operation, status, attempt, "Archive object request failed");
            return Err(failed());
        }
        tracing::warn!(
            operation,
            status,
            attempt,
            "Archive object request failed; retrying"
        );
        tokio::time::sleep(ARCHIVE_BACKOFF * 2u32.pow(attempt - 1)).await;
        attempt += 1;
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
/// S3 path encoding deliberately preserves slash and never normalizes object names.
pub(crate) fn encode(value: &str, slash: bool) -> String {
    value
        .as_bytes()
        .iter()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(b) || (slash && *b == b'/') {
                (*b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
fn hmac(key: &[u8], body: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key");
    mac.update(body.as_bytes());
    mac.finalize().into_bytes().to_vec()
}
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn sign(
    access: &str,
    secret: &str,
    region: &str,
    method: &str,
    path: &str,
    host: &str,
    date: &str,
    digest: &str,
    immutable: bool,
) -> String {
    sign_query(
        access, secret, region, method, path, "", host, date, digest, immutable,
    )
}
fn sign_query(
    access: &str,
    secret: &str,
    region: &str,
    method: &str,
    path: &str,
    query: &str,
    host: &str,
    date: &str,
    digest: &str,
    immutable: bool,
) -> String {
    let (headers, signed) = if immutable {
        (
            format!(
                "host:{host}\nif-none-match:*\nx-amz-content-sha256:{digest}\nx-amz-date:{date}\n"
            ),
            "host;if-none-match;x-amz-content-sha256;x-amz-date",
        )
    } else {
        (
            format!("host:{host}\nx-amz-content-sha256:{digest}\nx-amz-date:{date}\n"),
            "host;x-amz-content-sha256;x-amz-date",
        )
    };
    let canonical = format!("{method}\n{path}\n{query}\n{headers}\n{signed}\n{digest}");
    let scope = format!("{}/{region}/s3/aws4_request", &date[..8]);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let day = hmac(format!("AWS4{secret}").as_bytes(), &date[..8]);
    let region = hmac(&day, region);
    let service = hmac(&region, "s3");
    let key = hmac(&service, "aws4_request");
    format!(
        "AWS4-HMAC-SHA256 Credential={access}/{scope}, SignedHeaders={signed}, Signature={}",
        hex(&hmac(&key, &to_sign))
    )
}
/// SigV4 query-string signature for a GET: only `host` is signed and the
/// payload is unsigned, so any client holding the URL can fetch the object
/// until `expires_secs` after `date`.
fn presign_get_query(
    access: &str,
    secret: &str,
    region: &str,
    host: &str,
    path: &str,
    date: &str,
    expires_secs: u32,
) -> String {
    presign_query(
        access,
        secret,
        region,
        host,
        path,
        date,
        expires_secs,
        Presign::Get,
    )
}
/// SigV4 query-string signature. A `Put` also signs `content-length` and
/// `if-none-match: *`, so the link creates the object once, at exactly that
/// size, and can never overwrite it.
#[allow(clippy::too_many_arguments)]
fn presign_query(
    access: &str,
    secret: &str,
    region: &str,
    host: &str,
    path: &str,
    date: &str,
    expires_secs: u32,
    request: Presign,
) -> String {
    let (method, headers, signed) = match request {
        Presign::Get => ("GET", format!("host:{host}\n"), "host"),
        Presign::Put { length } => (
            "PUT",
            format!("content-length:{length}\nhost:{host}\nif-none-match:*\n"),
            "content-length;host;if-none-match",
        ),
    };
    let scope = format!("{}/{region}/s3/aws4_request", &date[..8]);
    let query = format!(
        "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential={}&X-Amz-Date={date}&X-Amz-Expires={expires_secs}&X-Amz-SignedHeaders={}",
        encode(&format!("{access}/{scope}"), false),
        encode(signed, false)
    );
    let canonical = format!("{method}\n{path}\n{query}\n{headers}\n{signed}\nUNSIGNED-PAYLOAD");
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let day = hmac(format!("AWS4{secret}").as_bytes(), &date[..8]);
    let region = hmac(&day, region);
    let service = hmac(&region, "s3");
    let key = hmac(&service, "aws4_request");
    format!("{query}&X-Amz-Signature={}", hex(&hmac(&key, &to_sign)))
}

/// Short-lived download links for runtime release artifacts
/// (`runtime/<arch>/<sha256>.zst`). Artifacts are large, so guests fetch them
/// straight from R2 instead of through the API.
pub struct ArtifactLinks {
    endpoint: reqwest::Url,
    bucket: String,
    access: String,
    secret: zeroize::Zeroizing<String>,
}
impl ArtifactLinks {
    /// Lifetime of one link. A guest polls again for a fresh one.
    pub const EXPIRES_SECS: u32 = 600;
    /// Dedicated `ZUSE_CLOUD_RUNTIME_R2_*` settings, else the transcript
    /// bucket's credentials (artifact keys all live under `runtime/`).
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        for prefix in ["ZUSE_CLOUD_RUNTIME_R2", "CLOUD_TRANSCRIPT_R2"] {
            let values = ["ENDPOINT", "BUCKET", "ACCESS_KEY_ID", "SECRET_ACCESS_KEY"]
                .map(|k| env::var(format!("{prefix}_{k}")).ok());
            if values.iter().all(Option::is_none) {
                continue;
            }
            let [endpoint, bucket, access, secret] = values.map(|v| v.unwrap_or_default());
            return Self::new(&endpoint, &bucket, &access, &secret).map(Some);
        }
        Ok(None)
    }
    pub fn new(endpoint: &str, bucket: &str, access: &str, secret: &str) -> anyhow::Result<Self> {
        // Same validation as the object store; its HTTP client is unused.
        let checked = R2::new(endpoint, bucket, access, secret)?;
        Ok(Self {
            endpoint: checked.endpoint,
            bucket: checked.bucket,
            access: checked.access,
            secret: checked.secret,
        })
    }
    /// A presigned GET URL for `key` and the Unix ms at which it expires.
    pub fn get_url(&self, key: &str, now_ms: i64) -> Result<(String, i64), ApiError> {
        let invalid = || ApiError::unavailable("cloud_runtime_release_store_unavailable");
        if !key.starts_with("runtime/")
            || key.len() > 512
            || key
                .split('/')
                .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return Err(invalid());
        }
        let date = chrono::DateTime::from_timestamp_millis(now_ms)
            .ok_or_else(invalid)?
            .format("%Y%m%dT%H%M%SZ")
            .to_string();
        let path = format!("/{}/{}", self.bucket, encode(key, true));
        let host = match self.endpoint.port() {
            Some(port) => format!("{}:{port}", self.endpoint.host_str().ok_or_else(invalid)?),
            None => self.endpoint.host_str().ok_or_else(invalid)?.into(),
        };
        let query = presign_get_query(
            &self.access,
            &self.secret,
            "auto",
            &host,
            &path,
            &date,
            Self::EXPIRES_SECS,
        );
        let mut url = self.endpoint.clone();
        url.set_path(&path);
        url.set_query(Some(&query));
        if url.path() != path {
            return Err(invalid());
        }
        let signed_at = now_ms.div_euclid(1000) * 1000;
        Ok((
            url.to_string(),
            signed_at + i64::from(Self::EXPIRES_SECS) * 1000,
        ))
    }
}

async fn bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, ApiError> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(failed());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failed())? {
        if bytes.len() + chunk.len() > limit {
            return Err(failed());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
/// Keys this server signs, deletes or purges: inside one workspace or one
/// scope's Drive.
fn scoped(key: &str) -> bool {
    ["workspaces/", "drive/", "shared-chats/"]
        .iter()
        .any(|scope| key.starts_with(scope))
}
#[async_trait]
impl Objects for R2 {
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, ApiError> {
        use futures::{StreamExt, TryStreamExt};
        // A directory inside one workspace, one scope's Drive or one shared
        // chat: `workspaces/<id>/`, `drive/<scope>/` or `shared-chats/<id>/`,
        // or deeper. Never a bucket-wide or partial name.
        let segments: Vec<_> = prefix.split('/').collect();
        let (last, dirs) = segments.split_last().unwrap_or((&"x", &[]));
        let workspace = dirs.len() >= 2
            && scoped(prefix)
            && dirs[1..]
                .iter()
                .all(|segment| !segment.is_empty() && !matches!(*segment, "." | ".."));
        let publication = dirs.len() == 2
            && dirs[0] == "publications"
            && crate::runtime::publications::canonical_id(dirs[1]);
        if !(workspace || publication) || !last.is_empty() {
            return Err(ApiError::unavailable("cloud_object_purge_scope_invalid"));
        }
        let query = format!(
            "encoding-type=url&list-type=2&max-keys=100&prefix={}",
            encode(prefix, false)
        );
        let response = self
            .request_path(
                reqwest::Method::GET,
                &format!("/{}/", self.bucket),
                &query,
                None,
                1024 * 1024,
            )
            .await?;
        if !response.status().is_success() {
            return Err(failed());
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Page {
            is_truncated: bool,
            name: String,
            prefix: String,
            encoding_type: String,
            #[serde(default, rename = "Contents")]
            contents: Vec<Entry>,
        }
        #[derive(serde::Deserialize)]
        struct Entry {
            #[serde(rename = "Key")]
            key: String,
        }
        let bytes = bounded(response, 1024 * 1024).await?;
        let page: Page = quick_xml::de::from_reader(bytes.as_slice()).map_err(|_| failed())?;
        if page.name != self.bucket
            || page.encoding_type != "url"
            || percent_encoding::percent_decode_str(&page.prefix)
                .decode_utf8()
                .map_err(|_| failed())?
                != prefix
        {
            return Err(failed());
        }
        if page.contents.len() > 100 || page.contents.is_empty() && page.is_truncated {
            return Err(failed());
        }
        if page.contents.is_empty() {
            return Ok(true);
        }
        let keys: Vec<String> = page
            .contents
            .into_iter()
            .map(|e| {
                let key = percent_encoding::percent_decode_str(&e.key)
                    .decode_utf8()
                    .map_err(|_| failed())?
                    .into_owned();
                if !key.starts_with(prefix) {
                    return Err(ApiError::unavailable("cloud_object_purge_scope_invalid"));
                }
                Ok(key)
            })
            .collect::<Result<_, ApiError>>()?;
        futures::stream::iter(keys)
            .map(|key| async move {
                let response = self.request(reqwest::Method::DELETE, &key, None, 0).await?;
                if !response.status().is_success()
                    && response.status() != reqwest::StatusCode::NOT_FOUND
                {
                    return Err(failed());
                }
                Ok(())
            })
            .buffer_unordered(8)
            .try_collect::<Vec<_>>()
            .await?;
        Ok(false)
    }
    async fn delete_object(&self, key: &str) -> Result<(), ApiError> {
        if !scoped(key) || key.ends_with('/') {
            return Err(ApiError::unavailable("cloud_object_delete_scope_invalid"));
        }
        let response = self.request(reqwest::Method::DELETE, key, None, 0).await?;
        if !response.status().is_success() && response.status() != reqwest::StatusCode::NOT_FOUND {
            return Err(failed());
        }
        Ok(())
    }
    fn presign(&self, request: Presign, key: &str, now_ms: i64) -> Result<String, ApiError> {
        let publication_key = || {
            let parts = key.split('/').collect::<Vec<_>>();
            parts.len() == 5
                && parts[0] == "publications"
                && parts[2] == "versions"
                && [parts[1], parts[3]]
                    .into_iter()
                    .all(crate::runtime::publications::canonical_id)
                && parts[4]
                    .parse::<usize>()
                    .is_ok_and(|index| index < 128 && index.to_string() == parts[4])
        };
        if !(scoped(key) || publication_key())
            || key.ends_with('/')
            || key.len() > 1024
            || key
                .split('/')
                .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return Err(ApiError::unavailable("cloud_object_link_scope_invalid"));
        }
        let date = chrono::DateTime::from_timestamp_millis(now_ms)
            .ok_or_else(failed)?
            .format("%Y%m%dT%H%M%SZ")
            .to_string();
        let path = format!("/{}/{}", self.bucket, encode(key, true));
        let host = match self.endpoint.port() {
            Some(port) => format!("{}:{port}", self.endpoint.host_str().ok_or_else(failed)?),
            None => self.endpoint.host_str().ok_or_else(failed)?.into(),
        };
        let query = presign_query(
            &self.access,
            &self.secret,
            "auto",
            &host,
            &path,
            &date,
            zuse_protocol::cloud_assets::LINK_EXPIRES_SECS,
            request,
        );
        let mut url = self.endpoint.clone();
        url.set_path(&path);
        url.set_query(Some(&query));
        if url.path() != path {
            return Err(failed());
        }
        Ok(url.to_string())
    }
    async fn size(&self, key: &str) -> Result<Option<u64>, ApiError> {
        let response = self.request(reqwest::Method::HEAD, key, None, 0).await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(failed());
        }
        response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .map(Some)
            .ok_or_else(failed)
    }
    async fn get_asset(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        let response = self
            .request(reqwest::Method::GET, key, None, 40 * 1024 * 1024)
            .await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(failed());
        }
        Ok(Some(bounded(response, 40 * 1024 * 1024).await?))
    }
    async fn get_archive(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        if !valid_key(key) {
            return Err(failed());
        }
        retry_archive("get", || async {
            let response = self
                .archive_request(reqwest::Method::GET, key, None)
                .await
                .map_err(|_| ArchiveFailure::Transient(None))?;
            let status = response.status();
            if status == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !status.is_success() {
                return Err(ArchiveFailure::status(status));
            }
            if response
                .content_length()
                .is_some_and(|n| n > ARCHIVE_LIMIT as u64)
            {
                return Err(ArchiveFailure::Final(failed()));
            }
            // The body can still be cut off mid-stream; that is worth a retry.
            match bounded(response, ARCHIVE_LIMIT).await {
                Ok(bytes) => Ok(Some(bytes)),
                Err(_) => Err(ArchiveFailure::Transient(Some(status.as_u16()))),
            }
        })
        .await
    }
    async fn put_archive(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        if !valid_key(key) || bytes.len() > ARCHIVE_LIMIT {
            return Err(failed());
        }
        let exists = retry_archive("put", || async {
            let response = self
                .archive_request(reqwest::Method::PUT, key, Some(bytes))
                .await
                .map_err(|_| ArchiveFailure::Transient(None))?;
            let status = response.status();
            if status == reqwest::StatusCode::PRECONDITION_FAILED {
                return Ok(true);
            }
            if !status.is_success() {
                return Err(ArchiveFailure::status(status));
            }
            Ok(false)
        })
        .await?;
        if exists && self.get_archive(key).await?.as_deref() != Some(bytes) {
            return Err(ApiError::conflict("cloud_archive_object_collision"));
        }
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        let response = self
            .request(reqwest::Method::GET, key, None, MAX_OBJECT_BYTES)
            .await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(failed());
        }
        Ok(Some(bounded(response, MAX_OBJECT_BYTES).await?))
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        let response = self
            .request(reqwest::Method::PUT, key, Some(bytes), MAX_OBJECT_BYTES)
            .await?;
        if response.status() == reqwest::StatusCode::PRECONDITION_FAILED {
            if self.get(key).await?.as_deref() == Some(bytes) {
                return Ok(());
            }
            return Err(ApiError::conflict("cloud_transcript_object_collision"));
        }
        if !response.status().is_success() {
            return Err(failed());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signature_matches_independent_s3_sdk_and_preserves_literal_object_paths() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/r2-signature.json")).unwrap();
        for row in fixture["vectors"].as_array().unwrap() {
            let value = |k: &str| row[k].as_str().unwrap();
            assert_eq!(
                sign(
                    fixture["access"].as_str().unwrap(),
                    fixture["secret"].as_str().unwrap(),
                    "auto",
                    value("method"),
                    value("path"),
                    value("host"),
                    value("date"),
                    value("digest"),
                    value("method") == "PUT"
                ),
                value("authorization")
            );
        }
        assert_eq!(
            encode("one/%2F !é/head.json", true),
            "one/%252F%20%21%C3%A9/head.json"
        );
        assert!(R2::new("http://localhost/", "bucket", "access", "secret").is_err());
        assert!(R2::new("https://host/path", "bucket", "access", "secret").is_err());
    }
    #[test]
    fn artifact_links_are_scoped_short_lived_and_never_leak_the_secret() {
        let links = ArtifactLinks::new(
            "https://account.r2.cloudflarestorage.com/",
            "zuse-runtime",
            "access",
            "very-secret-value",
        )
        .unwrap();
        let now = 1_763_000_000_123;
        let sha = "a".repeat(64);
        let (url, expires) = links
            .get_url(&format!("runtime/x86_64/{sha}.zst"), now)
            .unwrap();
        assert!(url.starts_with(&format!(
            "https://account.r2.cloudflarestorage.com/zuse-runtime/runtime/x86_64/{sha}.zst?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=access%2F"
        )));
        assert!(url.contains("&X-Amz-Expires=600&X-Amz-SignedHeaders=host&X-Amz-Signature="));
        assert!(!url.contains("very-secret-value"));
        assert_eq!(expires, 1_763_000_000_000 + 600_000);
        for key in ["workspaces/a/head.json", "runtime/../x", "runtime//x"] {
            assert!(links.get_url(key, now).is_err(), "{key}");
        }
    }
    #[tokio::test]
    async fn immutable_transport_checks_existing_bytes_and_rejects_redirects() {
        use axum::{Router, body::Bytes, http::StatusCode, routing::put};
        use std::collections::HashMap;
        let objects = Arc::new(std::sync::Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let app = Router::new().route(
            "/{*key}",
            put({
                let objects = objects.clone();
                move |axum::extract::Path(key): axum::extract::Path<String>,
                      headers: axum::http::HeaderMap,
                      body: Bytes| {
                    let objects = objects.clone();
                    async move {
                        assert_eq!(headers["if-none-match"], "*");
                        assert!(
                            headers["authorization"]
                                .to_str()
                                .unwrap()
                                .contains("host;if-none-match;x-amz-content-sha256;x-amz-date")
                        );
                        let mut map = objects.lock().unwrap();
                        if map.contains_key(&key) {
                            return StatusCode::PRECONDITION_FAILED;
                        }
                        map.insert(key, body.to_vec());
                        StatusCode::OK
                    }
                }
            })
            .get({
                let objects = objects.clone();
                move |axum::extract::Path(key): axum::extract::Path<String>| {
                    let objects = objects.clone();
                    async move {
                        if key.ends_with("redirect") {
                            return (
                                StatusCode::TEMPORARY_REDIRECT,
                                [("location", "https://unexpected.invalid/")],
                                Vec::new(),
                            );
                        }
                        match objects.lock().unwrap().get(&key) {
                            Some(bytes) => (StatusCode::OK, [("location", "")], bytes.clone()),
                            None => (StatusCode::NOT_FOUND, [("location", "")], Vec::new()),
                        }
                    }
                }
            }),
        );
        let app = app.layer(axum::extract::DefaultBodyLimit::max(6 * 1024 * 1024));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut client = R2::new("https://fixture.invalid/", "bucket", "access", "secret").unwrap();
        client.endpoint = endpoint.parse().unwrap();
        client.put("a/%2F/é", b"ciphertext").await.unwrap();
        client.put("a/%2F/é", b"ciphertext").await.unwrap();
        assert_eq!(client.get("a/%2F/é").await.unwrap().unwrap(), b"ciphertext");
        assert_eq!(
            client.put("a/%2F/é", b"different").await.unwrap_err().code,
            "cloud_transcript_object_collision"
        );
        assert!(client.get("missing").await.unwrap().is_none());
        assert!(client.get("redirect").await.is_err());
        assert!(client.get("../outside").await.is_err());
        assert!(objects.lock().unwrap().contains_key("bucket/a/%2F/é"));
        let large = vec![b'x'; 5 * 1024 * 1024];
        assert!(client.put("transcript-large", &large).await.is_err());
        client.put_archive("archive-large", &large).await.unwrap();
        client.put_archive("archive-large", &large).await.unwrap();
        assert_eq!(
            client.get_archive("archive-large").await.unwrap().unwrap(),
            large
        );
        assert!(client.get("archive-large").await.is_err());
        assert!(
            client
                .put_archive("archive-large", b"conflict")
                .await
                .is_err()
        );
        assert!(
            client
                .put_archive("too-large", &vec![0; 6 * 1024 * 1024 + 1])
                .await
                .is_err()
        );
        server.abort();
    }
    #[tokio::test]
    async fn archive_objects_retry_transient_storage_failures_but_not_refusals() {
        use axum::{Router, body::Bytes, http::StatusCode, routing::put};
        use std::{
            collections::{HashMap, VecDeque},
            sync::Mutex,
        };
        // Each request takes the next scripted status first; an empty script stores or reads.
        let script = Arc::new(Mutex::new(VecDeque::<StatusCode>::new()));
        let objects = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = Router::new().route(
            "/{*key}",
            put({
                let (script, objects, requests) =
                    (script.clone(), objects.clone(), requests.clone());
                move |axum::extract::Path(key): axum::extract::Path<String>, body: Bytes| {
                    let (script, objects, requests) =
                        (script.clone(), objects.clone(), requests.clone());
                    async move {
                        requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if let Some(status) = script.lock().unwrap().pop_front() {
                            return status;
                        }
                        let mut map = objects.lock().unwrap();
                        if map.contains_key(&key) {
                            return StatusCode::PRECONDITION_FAILED;
                        }
                        map.insert(key, body.to_vec());
                        StatusCode::OK
                    }
                }
            })
            .get({
                let (script, objects, requests) =
                    (script.clone(), objects.clone(), requests.clone());
                move |axum::extract::Path(key): axum::extract::Path<String>| {
                    let (script, objects, requests) =
                        (script.clone(), objects.clone(), requests.clone());
                    async move {
                        requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if let Some(status) = script.lock().unwrap().pop_front() {
                            return (status, Vec::new());
                        }
                        match objects.lock().unwrap().get(&key) {
                            Some(bytes) => (StatusCode::OK, bytes.clone()),
                            None => (StatusCode::NOT_FOUND, Vec::new()),
                        }
                    }
                }
            }),
        );
        let app = app.layer(axum::extract::DefaultBodyLimit::max(ARCHIVE_LIMIT));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut client = R2::new("https://fixture.invalid/", "bucket", "access", "secret").unwrap();
        client.endpoint = endpoint.parse().unwrap();
        let count = || requests.swap(0, std::sync::atomic::Ordering::SeqCst);
        let chunk = vec![7u8; 5 * 1024 * 1024 + 123];

        // A first write that hits 503s and a rate limit still lands.
        script.lock().unwrap().extend([
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::TOO_MANY_REQUESTS,
        ]);
        client.put_archive("archive/one", &chunk).await.unwrap();
        assert_eq!(count(), 4);
        assert_eq!(objects.lock().unwrap()["bucket/archive/one"], chunk);

        // A repeated chunk upload (a helper's next attempt) whose existence
        // check read fails once still matches the stored bytes.
        script.lock().unwrap().extend([StatusCode::BAD_GATEWAY]);
        client.put_archive("archive/one", &chunk).await.unwrap();
        assert_eq!(count(), 3, "PUT 412, GET 502, GET 200");

        // Reads retry too.
        script
            .lock()
            .unwrap()
            .extend([StatusCode::SERVICE_UNAVAILABLE]);
        assert_eq!(
            client.get_archive("archive/one").await.unwrap().unwrap(),
            chunk
        );
        assert_eq!(count(), 2);
        assert!(
            client
                .get_archive("archive/missing")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(count(), 1);

        // Storage that keeps failing gives up after the attempt budget.
        script
            .lock()
            .unwrap()
            .extend([StatusCode::SERVICE_UNAVAILABLE; ARCHIVE_ATTEMPTS as usize]);
        assert_eq!(
            client
                .put_archive("archive/two", &chunk)
                .await
                .unwrap_err()
                .code,
            "cloud_transcript_store_unavailable"
        );
        assert_eq!(count(), ARCHIVE_ATTEMPTS as usize);
        assert!(!objects.lock().unwrap().contains_key("bucket/archive/two"));

        // A refusal is final: no retry.
        script.lock().unwrap().extend([StatusCode::FORBIDDEN]);
        assert!(client.put_archive("archive/two", &chunk).await.is_err());
        assert_eq!(count(), 1);

        // Different bytes under an existing name are still a collision.
        assert_eq!(
            client
                .put_archive("archive/one", b"other")
                .await
                .unwrap_err()
                .code,
            "cloud_archive_object_collision"
        );
        // Malformed keys never reach storage.
        assert!(client.put_archive("../escape", &chunk).await.is_err());
        assert!(client.get_archive("").await.is_err());
        assert_eq!(count(), 2, "only the collision's PUT and GET");

        // A dropped connection is retried as well.
        server.abort();
        let _ = server.await;
        let started = std::time::Instant::now();
        assert!(client.put_archive("archive/three", &chunk).await.is_err());
        assert!(
            started.elapsed() >= ARCHIVE_BACKOFF * 7,
            "three backoffs before giving up"
        );
    }
    #[tokio::test]
    async fn archive_requests_never_reuse_a_connection() {
        use axum::{extract::ConnectInfo, http::StatusCode, routing::put};
        use std::{collections::HashSet, net::SocketAddr, sync::Mutex};
        // Storage answers an existing chunk with 412 before reading its body and
        // closes that connection; the next archive request must not pick it up.
        let peers = Arc::new(Mutex::new(Vec::<SocketAddr>::new()));
        let app = axum::Router::new().route(
            "/{*key}",
            put({
                let peers = peers.clone();
                move |ConnectInfo(peer): ConnectInfo<SocketAddr>| {
                    let peers = peers.clone();
                    async move {
                        peers.lock().unwrap().push(peer);
                        StatusCode::OK
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap()
        });
        let mut client = R2::new("https://fixture.invalid/", "bucket", "access", "secret").unwrap();
        client.endpoint = endpoint.parse().unwrap();
        for i in 0..3 {
            client
                .put_archive(&format!("archive/{i}"), b"chunk")
                .await
                .unwrap();
        }
        let archive: HashSet<_> = peers.lock().unwrap().drain(..).collect();
        assert_eq!(archive.len(), 3, "one connection per archive request");
        // Small transcript objects keep their pooled connection.
        for i in 0..3 {
            client
                .put(&format!("transcript/{i}"), b"page")
                .await
                .unwrap();
        }
        let pooled: HashSet<_> = peers.lock().unwrap().drain(..).collect();
        assert_eq!(pooled.len(), 1);
        server.abort();
    }
    #[tokio::test]
    async fn scoped_purge_retries_pages_and_refuses_unsafe_or_malformed_listings() {
        use axum::{
            Router,
            extract::{Path, Query},
            http::StatusCode,
            routing::get,
        };
        use std::{
            collections::HashMap,
            sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        let map = Arc::new(std::sync::Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let mode = Arc::new(AtomicUsize::new(0));
        let fail = Arc::new(AtomicBool::new(true));
        let prefix = "workspaces/one%2Ftwo/";
        for i in 0..102 {
            map.lock()
                .unwrap()
                .insert(format!("{prefix}{i:03} % é"), vec![1]);
        }
        map.lock()
            .unwrap()
            .insert("workspaces/one%2Ftwo-lookalike/keep".into(), vec![2]);
        let app=Router::new().route("/bucket/",get({let map=map.clone();let mode=mode.clone();move|Query(query):Query<HashMap<String,String>>|{let map=map.clone();let mode=mode.clone();async move{
            assert_eq!(query["list-type"],"2");assert_eq!(query["encoding-type"],"url");assert_eq!(query["max-keys"],"100");
            let prefix=&query["prefix"];
            if mode.load(Ordering::SeqCst)==2{return (StatusCode::OK,"<Error><Code>AccessDenied</Code></Error>".to_owned())}
            let mut keys:Vec<_>=map.lock().unwrap().keys().filter(|k|k.starts_with(prefix)).cloned().collect();keys.sort();let more=keys.len()>100;keys.truncate(100);
            if mode.load(Ordering::SeqCst)==1{keys.push("workspaces/another-account/keep".into());}
            let entries=keys.iter().map(|k|format!("<Contents><Key>{}</Key></Contents>",encode(k,false))).collect::<String>();
            (StatusCode::OK,format!("<ListBucketResult><Name>bucket</Name><Prefix>{}</Prefix><EncodingType>url</EncodingType><IsTruncated>{more}</IsTruncated>{entries}</ListBucketResult>",encode(prefix,false)))
        }}})).route("/{*key}",axum::routing::delete({let map=map.clone();let fail=fail.clone();move|Path(key):Path<String>|{let map=map.clone();let fail=fail.clone();async move{
            let key=key.strip_prefix("bucket/").unwrap();
            if fail.swap(false,Ordering::SeqCst){return StatusCode::SERVICE_UNAVAILABLE}
            map.lock().unwrap().remove(key);StatusCode::NO_CONTENT
        }}}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut client = R2::new("https://fixture.invalid/", "bucket", "access", "secret").unwrap();
        client.endpoint = endpoint.parse().unwrap();
        assert!(client.purge_prefix("workspaces/").await.is_err());
        for bad in [
            "workspaces//",
            "workspaces/../",
            "workspaces/w/../",
            "workspaces/w/key",
            "other/w/",
            "workspaces/w//x/",
        ] {
            assert!(client.purge_prefix(bad).await.is_err(), "{bad}");
        }
        // A directory inside a workspace is a valid scope (expired launch assets).
        assert!(
            client
                .purge_prefix("workspaces/never-created/api-assets/")
                .await
                .unwrap()
        );
        mode.store(2, Ordering::SeqCst);
        assert!(client.purge_prefix(prefix).await.is_err());
        assert_eq!(map.lock().unwrap().len(), 103);
        mode.store(1, Ordering::SeqCst);
        assert!(client.purge_prefix(prefix).await.is_err());
        assert_eq!(map.lock().unwrap().len(), 103);
        mode.store(0, Ordering::SeqCst);
        assert!(client.purge_prefix(prefix).await.is_err());
        for _ in 0..5 {
            if client.purge_prefix(prefix).await.unwrap() {
                break;
            }
        }
        assert!(client.purge_prefix(prefix).await.unwrap());
        assert_eq!(map.lock().unwrap().len(), 1);
        assert!(
            map.lock()
                .unwrap()
                .contains_key("workspaces/one%2Ftwo-lookalike/keep")
        );
        // Single-object deletes (a released attachment's manifest) stay
        // inside a workspace and name one object, never a directory.
        for bad in ["other/w/key", "workspaces/w/"] {
            assert!(client.delete_object(bad).await.is_err(), "{bad}");
        }
        client
            .delete_object("workspaces/one%2Ftwo-lookalike/keep")
            .await
            .unwrap();
        assert!(map.lock().unwrap().is_empty());
        let publication = uuid::Uuid::new_v4().to_string();
        let other = uuid::Uuid::new_v4().to_string();
        let publication_prefix = format!("publications/{publication}/");
        map.lock()
            .unwrap()
            .insert(format!("{publication_prefix}versions/v/0"), vec![1]);
        map.lock()
            .unwrap()
            .insert(format!("publications/{other}/versions/v/0"), vec![2]);
        for bad in [
            "publications/".to_owned(),
            "publications/not-a-uuid/".to_owned(),
            format!("{publication_prefix}versions/"),
        ] {
            assert!(client.purge_prefix(&bad).await.is_err());
        }
        assert!(!client.purge_prefix(&publication_prefix).await.unwrap());
        assert!(client.purge_prefix(&publication_prefix).await.unwrap());
        assert_eq!(
            map.lock().unwrap().len(),
            1,
            "publication cleanup cannot delete a sibling publication"
        );
        server.abort();
    }
}

#[cfg(test)]
mod publication_links_tests {
    use super::*;
    #[test]
    fn publication_links_are_canonical_and_separate_from_workspace_purge() {
        let client = R2::new("https://fixture.invalid/", "bucket", "access", "secret").unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let version = uuid::Uuid::new_v4().to_string();
        let key = format!("publications/{id}/versions/{version}/0");
        assert!(
            client
                .presign(Presign::Put { length: 12 }, &key, 1763000000000)
                .unwrap()
                .contains(&format!("/bucket/{key}?"))
        );
        for key in [
            "publications/anything".to_owned(),
            format!("publications/{id}/versions/{version}/128"),
            format!("publications/{id}/versions/{version}/00"),
            format!("publications/{id}/../{version}/0"),
            format!("publications/{id}/versions/{version}/0/extra"),
        ] {
            assert!(
                client.presign(Presign::Get, &key, 1763000000000).is_err(),
                "{key}"
            )
        }
    }
}
