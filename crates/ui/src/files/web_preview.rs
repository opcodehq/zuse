//! Per-document loopback origin for local media and web documents.
//! Local assets stay under the workspace or an external document's containing directory.
//! A page on another machine (a cloud computer) is served from memory, its
//! assets read through the workspace file service, never from this disk.
mod presentation;
mod streaming;

use gpui::AppContext;
use std::{
    io::{Read, Seek, SeekFrom, Write},
    net::TcpListener,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub(super) fn is_media(path: &str) -> bool {
    let kind = mime(Path::new(path));
    kind.starts_with("video/") || kind.starts_with("audio/")
}

pub(super) fn is_html(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
    })
}

/// Listed natively by [`super::archive_preview`], not as a page.
pub(super) fn is_archive(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("zip"))
}

/// Whether a remote page's text response cannot stand in for the file: it was
/// cut off, or its encoding has no text form.
pub(super) fn needs_bytes(file: &zuse_protocol::WorkspaceFileText) -> bool {
    file.truncated || file.text.is_none()
}

pub(super) fn supported(path: &str) -> bool {
    matches!(
        path.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "html"
            | "htm"
            | "mp4"
            | "webm"
            | "mov"
            | "m4v"
            | "ogv"
            | "mp3"
            | "wav"
            | "ogg"
            | "m4a"
            | "aac"
            | "flac"
            | "zip"
            | "pptx"
    )
}
pub(crate) struct WebPreview {
    pub browser: gpui::Entity<crate::browser::BrowserSurface>,
    stop: Arc<AtomicBool>,
    /// The remote entry path and content hash this preview was built from.
    source: Option<(String, Option<String>)>,
    missing_assets: Arc<AtomicBool>,
    /// Answers a remote page's asset reads; dropped with the preview.
    _bridge: Option<gpui::Task<()>>,
}
impl Drop for WebPreview {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" | "map" => "application/json",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" | "aac" => "audio/mp4",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "vtt" => "text/vtt",
        _ => "application/octet-stream",
    }
}
impl WebPreview {
    /// An isolated inline document. No host files are served as subresources.
    pub(crate) fn inline_document(
        html: String,
        resized: Arc<dyn Fn(f32) + Send + Sync>,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Result<Self, String> {
        let fetch: RemoteFetch = Arc::new(move |path| {
            let height: f32 = path.strip_prefix("__size/")?.parse().ok()?;
            if !height.is_finite() {
                return None;
            }
            resized(height.clamp(32.0, 2048.0));
            Some(Vec::new())
        });
        let (url, stop) = serve_remote("index.html", Arc::new(html.into_bytes()), fetch)?;
        Ok(Self::open(url, stop, None, window, cx))
    }

    pub fn new(
        root: &Path,
        path: &Path,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Result<Self, String> {
        let (url, stop) = serve(root, path)?;
        Ok(Self::open(url, stop, None, window, cx))
    }

    /// A page whose files live on another machine: `html` is the document
    /// already read through the workspace file service, and `fetch` reads
    /// each relative asset the page asks for from that same machine.
    #[allow(clippy::too_many_arguments)]
    pub fn remote(
        entry: &str,
        bytes: Arc<Vec<u8>>,
        content_hash: Option<String>,
        fetch: RemoteFetch,
        missing_assets: Arc<AtomicBool>,
        bridge: gpui::Task<()>,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Result<Self, String> {
        let (url, stop) = serve_remote(entry, bytes, fetch)?;
        let mut preview = Self::open(url, stop, Some(bridge), window, cx);
        preview.source = Some((entry.to_owned(), content_hash));
        preview.missing_assets = missing_assets;
        Ok(preview)
    }

    fn open(
        url: String,
        stop: Arc<AtomicBool>,
        bridge: Option<gpui::Task<()>>,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Self {
        let browser =
            cx.new(|cx| crate::browser::BrowserSurface::new(Default::default(), false, window, cx));
        browser.update(cx, |view, cx| {
            view.hide_toolbar();
            view.set_presentation(crate::browser::model::Presentation::Live, cx);
            view.navigate(&url, window, cx);
        });
        Self {
            browser,
            stop,
            source: None,
            missing_assets: Arc::new(AtomicBool::new(false)),
            _bridge: bridge,
        }
    }

    /// Whether this remote preview was opened for `entry`.
    pub fn opened(&self, entry: &str) -> bool {
        self.source
            .as_ref()
            .is_some_and(|(served, _)| served == entry)
    }

    /// Whether a remote page asked for a file that could not be read.
    pub fn missing_assets(&self) -> bool {
        self.missing_assets.load(Ordering::Relaxed)
    }

    /// Whether this remote preview serves `entry` at `content_hash`. A page
    /// that was renamed or changed needs a fresh origin: its relative
    /// assets resolve against the entry's folder.
    pub fn serves(&self, entry: &str, content_hash: Option<&str>) -> bool {
        self.source
            .as_ref()
            .is_some_and(|(served, hash)| served == entry && hash.as_deref() == content_hash)
    }
}

/// Reads one workspace-relative asset of a remote page; `None` when it
/// cannot be read. Called on the preview's server thread, so it may block.
pub(super) type RemoteFetch = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

/// Where a preview's files come from.
enum Source {
    /// This device's disk, confined to the canonical root.
    Local(std::path::PathBuf),
    Stream(Arc<streaming::Media>),
    /// Another machine: the entry document is held in memory and every
    /// other file is read through `fetch`. Nothing touches this disk.
    Remote {
        entry: String,
        bytes: Arc<Vec<u8>>,
        fetch: RemoteFetch,
    },
}

fn serve(root: &Path, path: &Path) -> Result<(String, Arc<AtomicBool>), String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    // Preserve workspace-wide assets for internal files; external files only
    // expose assets in their canonical containing directory.
    let root = if path.starts_with(&root) {
        root
    } else {
        path.parent()
            .ok_or_else(|| "This file cannot be previewed.".to_string())?
            .to_path_buf()
    };
    let relative = path
        .strip_prefix(&root)
        .map_err(|e| e.to_string())?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    serve_source(relative, Source::Local(root))
}

fn serve_remote(
    entry: &str,
    bytes: Arc<Vec<u8>>,
    fetch: RemoteFetch,
) -> Result<(String, Arc<AtomicBool>), String> {
    // External documents use their containing directory as the preview root,
    // just like local previews. The URL never exposes an absolute host path.
    // Keep the original path on WebPreview for snapshot identity, but translate
    // asset requests back to the owning machine's directory here.
    let (entry, fetch) = if super::path_is_outside(entry) {
        let (directory, name) = entry
            .rsplit_once('/')
            .filter(|(_, name)| !name.is_empty())
            .ok_or_else(|| "This file cannot be previewed.".to_string())?;
        let directory = directory.to_owned();
        let confined: RemoteFetch = Arc::new(move |path| {
            let relative = remote_relative_path(path)?;
            fetch(&format!("{directory}/{relative}"))
        });
        (name.to_owned(), confined)
    } else {
        (entry.to_owned(), fetch)
    };
    let entry =
        remote_relative_path(&entry).ok_or_else(|| "This file cannot be previewed.".to_string())?;
    let segments = entry.split('/').map(str::to_owned).collect();
    serve_source(
        segments,
        Source::Remote {
            entry,
            bytes,
            fetch,
        },
    )
}

/// The workspace-relative file a remote page may request: no absolute
/// paths, no parent hops, no odd components. A directory means its
/// `index.html`.
pub(super) fn remote_relative_path(path: &str) -> Option<String> {
    if path.starts_with('/') {
        return None;
    }
    let directory = path.is_empty() || path.ends_with('/');
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part if part.contains(['\\', '\0']) => return None,
            part => parts.push(part),
        }
    }
    if directory {
        parts.push("index.html");
    }
    Some(parts.join("/"))
}

/// Most of a remote page's text files arrive as UTF-8 strings from the
/// workspace file service, so they say so. Text in another encoding is left
/// for the page to declare, and binary types keep their plain type.
fn remote_content_type(path: &str, body: &[u8]) -> String {
    let mime = mime(Path::new(path));
    if (mime.starts_with("text/") || mime == "application/json" || mime == "image/svg+xml")
        && std::str::from_utf8(body).is_ok()
    {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_owned()
    }
}

fn not_found(stream: &mut impl Write) {
    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
}

fn serve_source(
    relative: Vec<String>,
    source: Source,
) -> Result<(String, Arc<AtomicBool>), String> {
    let token = uuid::Uuid::new_v4().to_string();
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut url = url::Url::parse(&format!(
        "http://127.0.0.1:{}/{token}/",
        listener.local_addr().map_err(|e| e.to_string())?.port()
    ))
    .unwrap();
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .extend(relative);
    // Navigate to an HTML player, not a top-level media resource. WebKit
    // otherwise reports the plug-in takeover as a failed page navigation.
    let media = mime(Path::new(url.path()));
    if media.starts_with("video/") || media.starts_with("audio/") {
        url.set_query(Some("player"));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    std::thread::spawn(move || {
        let mut media_snapshots = MediaSnapshots::default();
        while !stopped.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // Accepted sockets can inherit the listener's nonblocking mode.
                    if stream.set_nonblocking(false).is_err() {
                        continue;
                    }
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let mut request = [0; 16384];
                    let mut n = 0;
                    while n < request.len() && !request[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut request[n..]) {
                            Ok(0) | Err(_) => break,
                            Ok(count) => n += count,
                        }
                    }
                    if !request[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                        continue;
                    }
                    let request = String::from_utf8_lossy(&request[..n]);
                    let target = request.split_whitespace().nth(1).unwrap_or("");
                    let target_path = target.split('?').next().unwrap_or("");
                    let prefix = format!("/{token}/");
                    let cookie = format!("zuse_preview_{token}=1");
                    let authorized = request.lines().any(|line| {
                        line.split_once(':').is_some_and(|(key, value)| {
                            key.eq_ignore_ascii_case("cookie")
                                && value.split(';').any(|part| part.trim() == cookie)
                        })
                    });
                    let encoded = if let Some(encoded) = target_path.strip_prefix(&prefix) {
                        encoded
                    } else if authorized {
                        target_path.trim_start_matches('/')
                    } else {
                        not_found(&mut stream);
                        continue;
                    };
                    let decoded = percent_encoding::percent_decode_str(encoded).decode_utf8_lossy();
                    match &source {
                        Source::Local(root) => {
                            respond_local(&mut stream, &request, root, &decoded, &token)
                        }
                        Source::Stream(media) => {
                            media.serve(stream, &request, &decoded, &token);
                        }
                        Source::Remote {
                            entry,
                            bytes,
                            fetch,
                        } => {
                            let Some(path) = remote_relative_path(&decoded) else {
                                not_found(&mut stream);
                                continue;
                            };
                            let fetched;
                            let body = if &path == entry {
                                bytes.as_slice()
                            } else if let Some(bytes) = media_snapshots.read(&path, fetch) {
                                fetched = bytes;
                                fetched.as_slice()
                            } else {
                                not_found(&mut stream);
                                continue;
                            };
                            respond_file(
                                &mut stream,
                                &request,
                                Path::new(&path),
                                &token,
                                std::io::Cursor::new(body),
                                body.len() as u64,
                                &remote_content_type(&path, body),
                            );
                        }
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(30)),
            }
        }
    });
    Ok((url.into(), stop))
}

/// The media a remote page is playing. A player reads one file through many
/// range requests, and each must come from the same revision of it.
#[derive(Default)]
struct MediaSnapshots(std::collections::VecDeque<(String, Arc<Vec<u8>>)>);

impl MediaSnapshots {
    /// Keep the cache budget independent of the transfer cap. A single
    /// larger active file can stay resident to serve subsequent ranges.
    const MAX_BYTES: usize = 64 * 1024 * 1024;

    fn read(&mut self, path: &str, fetch: &RemoteFetch) -> Option<Arc<Vec<u8>>> {
        let kind = mime(Path::new(path));
        if !kind.starts_with("video/") && !kind.starts_with("audio/") {
            return fetch(path).map(Arc::new);
        }
        let kept = self.0.iter().position(|(kept, _)| kept == path);
        let snapshot = match kept.and_then(|index| self.0.remove(index)) {
            Some(snapshot) => snapshot,
            None => (path.to_owned(), Arc::new(fetch(path)?)),
        };
        let bytes = snapshot.1.clone();
        self.0.push_back(snapshot);
        while self.0.len() > 1
            && self.0.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() > Self::MAX_BYTES
        {
            self.0.pop_front();
        }
        Some(bytes)
    }
}

fn respond_local(
    stream: &mut std::net::TcpStream,
    request: &str,
    root: &Path,
    decoded: &str,
    token: &str,
) {
    let Ok(mut file_path) = root.join(decoded).canonicalize() else {
        not_found(stream);
        return;
    };
    if file_path.is_dir() {
        let Ok(index) = file_path.join("index.html").canonicalize() else {
            not_found(stream);
            return;
        };
        file_path = index;
    }
    if !file_path.starts_with(root) || !file_path.is_file() {
        not_found(stream);
        return;
    }
    let Ok(file) = std::fs::File::open(&file_path) else {
        not_found(stream);
        return;
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    respond_file(
        stream,
        request,
        &file_path,
        token,
        file,
        len,
        mime(&file_path),
    );
}

fn respond_file(
    stream: &mut std::net::TcpStream,
    request: &str,
    file_path: &Path,
    token: &str,
    mut file: impl Read + Seek,
    len: u64,
    content_type: &str,
) {
    let extension = file_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let player = request
        .split_whitespace()
        .nth(1)
        .is_some_and(|url| url.ends_with("?player"));
    let page = if extension.eq_ignore_ascii_case("pptx") {
        Some(presentation::render(&mut file))
    } else if player && (content_type.starts_with("video/") || content_type.starts_with("audio/")) {
        let tag = if content_type.starts_with("video/") {
            "video"
        } else {
            "audio"
        };
        Some(include_str!("web_preview/player.html").replace("$media", tag))
    } else {
        None
    };
    if let Some(body) = page {
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nSet-Cookie: zuse_preview_{token}=1; Path=/; HttpOnly; SameSite=Strict\r\n\r\n{}",
            body.len(),
            if request.starts_with("HEAD ") {
                ""
            } else {
                &body
            }
        );
        return;
    }
    if let Some((start, count)) = response_range(stream, request, token, len, content_type)
        && file.seek(SeekFrom::Start(start)).is_ok()
    {
        let _ = std::io::copy(&mut file.take(count), stream);
    }
}

/// Send the HTTP headers and return only the bytes needed for the body.
fn response_range(
    stream: &mut std::net::TcpStream,
    request: &str,
    token: &str,
    len: u64,
    content_type: &str,
) -> Option<(u64, u64)> {
    let range = request.lines().find_map(|l| {
        l.split_once(':')
            .filter(|(k, _)| k.eq_ignore_ascii_case("range"))
            .map(|(_, v)| v.trim())
    });
    let (start, end) = match byte_range(range, len) {
        Ok(value) => value,
        Err(()) => {
            let _ = write!(
                stream,
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\n\r\n"
            );
            return None;
        }
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    let _ = write!(
        stream,
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\nSet-Cookie: zuse_preview_{token}=1; Path=/; HttpOnly; SameSite=Strict\r\n",
        if range.is_some() {
            "206 Partial Content"
        } else {
            "200 OK"
        },
        content_type,
        count
    );
    if range.is_some() {
        let _ = write!(stream, "Content-Range: bytes {start}-{end}/{len}\r\n");
    }
    stream.write_all(b"\r\n").ok()?;
    (!request.starts_with("HEAD ") && count > 0).then_some((start, count))
}

/// How long a remote page's asset may take to arrive, once its transfer
/// starts, before it counts as missing.
const REMOTE_ASSET_TIMEOUT: Duration = Duration::from_secs(20);
/// How long it may wait for other previews of the same computer first.
const REMOTE_QUEUE_TIMEOUT: Duration = Duration::from_secs(120);

type AssetRequest = (String, std::sync::mpsc::SyncSender<Option<Vec<u8>>>);

/// The asset reader for a remote page: the preview's server thread asks
/// for a file, and a task on the surface reads it through the workspace
/// file service. Any unreadable asset (other than the browser's automatic
/// favicon probe) raises `missing` so the tab can say so quietly.
pub(super) fn remote_fetch(
    client: super::client::WorkspaceFilesClient,
    context: super::client::FilesRequestContext,
    missing: Arc<AtomicBool>,
    cx: &mut gpui::Context<super::FilesSurface>,
) -> (RemoteFetch, gpui::Task<()>) {
    use futures::StreamExt as _;
    let (requests, mut incoming) = futures::channel::mpsc::unbounded::<AssetRequest>();
    let fetch: RemoteFetch = Arc::new(move |path: &str| {
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        requests.unbounded_send((path.to_owned(), reply)).ok()?;
        // The reader below enforces the deadlines, and dropping the preview
        // drops `reply`.
        answer.recv().ok().flatten()
    });
    let task = cx.spawn(async move |this, cx| {
        while let Some((path, reply)) = incoming.next().await {
            let bytes = read_remote_asset(&client, &context, &path, cx.background_executor()).await;
            let found = bytes.is_some();
            let _ = reply.send(bytes);
            if !found && path != "favicon.ico" && !missing.swap(true, Ordering::Relaxed) {
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        }
    });
    (fetch, task)
}

/// Restart a dropped transfer once, never mixing chunks from different reads.
pub(super) async fn read_bytes(
    client: &super::client::WorkspaceFilesClient,
    path: &str,
    checkout: Option<String>,
) -> Result<Vec<u8>, super::client::FilesClientError> {
    let read = || client.read_preview_file(path.to_owned(), checkout.clone());
    let result = match read().await {
        Err(error) if error.retryable() => read().await,
        other => other,
    };
    result.map(|(_, bytes)| bytes)
}

/// `read`, cancelled once `limit` passes.
async fn within<T>(
    executor: &gpui::BackgroundExecutor,
    limit: Duration,
    read: impl Future<Output = T>,
) -> Option<T> {
    match futures::future::select(Box::pin(read), Box::pin(executor.timer(limit))).await {
        futures::future::Either::Left((value, _)) => Some(value),
        futures::future::Either::Right(_) => None,
    }
}

/// Preserve decoded text on older hosts. Fonts, media and large scripts need
/// the byte transfer service rather than the editor's text representation.
pub(super) async fn read_remote_asset(
    client: &super::client::WorkspaceFilesClient,
    context: &super::client::FilesRequestContext,
    path: &str,
    executor: &gpui::BackgroundExecutor,
) -> Option<Vec<u8>> {
    let request = zuse_protocol::ReadWorkspaceFileRequest {
        target: context.target.clone(),
        path: path.to_owned(),
    };
    if super::image_preview::is_image(path) {
        let client = within(executor, REMOTE_QUEUE_TIMEOUT, client.in_turn()).await?;
        let read = client.read_preview_image(path.to_owned());
        if let Ok((_, bytes)) = within(executor, REMOTE_ASSET_TIMEOUT, read).await? {
            return Some(bytes);
        }
    }
    let mut checkout = context
        .checkout_id
        .clone()
        .filter(|id| !id.is_empty() && !super::path_is_outside(path));
    let kind = mime(Path::new(path));
    if kind.starts_with("text/")
        || matches!(
            kind,
            "application/json" | "image/svg+xml" | "application/octet-stream"
        )
    {
        match within(executor, REMOTE_ASSET_TIMEOUT, client.read_file(request)).await? {
            Ok(file) => {
                if let Some(text) = file.text.filter(|_| !file.truncated) {
                    return Some(text.into_bytes());
                }
                checkout = Some(file.checkout_id);
            }
            Err(error) if !error.retryable() => return None,
            Err(_) => (),
        }
    }
    let client = within(executor, REMOTE_QUEUE_TIMEOUT, client.in_turn()).await?;
    let read = read_bytes(&client, path, checkout);
    within(executor, REMOTE_ASSET_TIMEOUT, read).await?.ok()
}

fn byte_range(header: Option<&str>, len: u64) -> Result<(u64, u64), ()> {
    let Some(header) = header else {
        return Ok((0, len.saturating_sub(1)));
    };
    if len == 0 {
        return Err(());
    }
    let (a, b) = header
        .strip_prefix("bytes=")
        .ok_or(())?
        .split_once('-')
        .ok_or(())?;
    if a.is_empty() {
        let count = b.parse::<u64>().map_err(|_| ())?;
        if count == 0 {
            return Err(());
        }
        return Ok((len.saturating_sub(count), len - 1));
    }
    let start = a.parse::<u64>().map_err(|_| ())?;
    let end = if b.is_empty() {
        len - 1
    } else {
        b.parse::<u64>().map_err(|_| ())?.min(len - 1)
    };
    if start >= len || start > end {
        return Err(());
    }
    Ok((start, end))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serves_assets_ranges_and_blocks_paths_outside_root() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("index.html"),
            "<script src='/app.js'></script>",
        )
        .unwrap();
        std::fs::write(dir.path().join("app.js"), "hello").unwrap();
        let (address, stop) = serve(dir.path(), &dir.path().join("index.html")).unwrap();
        let url = url::Url::parse(&address).unwrap();
        let token = url.path().split('/').nth(1).unwrap();
        let fetch = |path: &str, headers: &str| {
            let mut socket =
                std::net::TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .write_all(
                    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{headers}Connection: close\r\n\r\n")
                        .as_bytes(),
                )
                .unwrap();
            let mut response = String::new();
            socket.read_to_string(&mut response).unwrap();
            response
        };
        assert!(fetch(url.path(), "").contains("<script src="));
        let auth = format!("Cookie: zuse_preview_{token}=1\r\nRange: bytes=1-3\r\n");
        let response = fetch("/app.js", &auth);
        assert!(response.starts_with("HTTP/1.1 206"));
        assert!(response.ends_with("ell"));
        assert!(fetch("/app.js", "").starts_with("HTTP/1.1 404"));
        assert!(fetch(&format!("/{token}/../"), "").starts_with("HTTP/1.1 404"));
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn archive_names_are_html_escaped() {
        assert_eq!(escape("<script>\"&"), "&lt;script&gt;&quot;&amp;");
    }

    #[test]
    fn remote_paths_stay_inside_the_workspace() {
        assert_eq!(
            remote_relative_path("guide/./app.css").as_deref(),
            Some("guide/app.css")
        );
        assert_eq!(
            remote_relative_path("guide/").as_deref(),
            Some("guide/index.html")
        );
        assert_eq!(remote_relative_path("").as_deref(), Some("index.html"));
        assert_eq!(remote_relative_path("guide/../../etc/passwd"), None);
        assert_eq!(remote_relative_path("/etc/passwd"), None);
        assert_eq!(remote_relative_path("guide\\..\\x"), None);
    }

    pub(super) fn get(address: &str, path: &str, headers: &str) -> String {
        let url = url::Url::parse(address).unwrap();
        let mut socket = std::net::TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .write_all(
                format!(
                    "GET {path} HTTP/1.1\r\nHost: localhost\r\n{headers}Connection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn remote_video_serves_ranges_from_one_snapshot() {
        let (address, stop) = serve_remote(
            "demo clip.mp4",
            Arc::new(b"abcdef".to_vec()),
            Arc::new(|_| None),
        )
        .unwrap();
        let url = url::Url::parse(&address).unwrap();
        assert_eq!(url.query(), Some("player"));
        let player = get(&address, &format!("{}?player", url.path()), "");
        assert!(player.contains("<video "));
        let response = get(&address, url.path(), "Range: bytes=1-3\r\n");
        assert!(response.starts_with("HTTP/1.1 206"));
        assert!(response.contains("Content-Type: video/mp4"));
        assert!(response.contains("Content-Range: bytes 1-3/6"));
        assert!(response.ends_with("bcd"));
        assert!(get(&address, url.path(), "Range: bytes=9-\r\n").starts_with("HTTP/1.1 416"));
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn remote_page_resolves_nested_and_root_assets_on_its_owner() {
        let fetch: RemoteFetch = Arc::new(|path| match path {
            "/remote/site/style.css" => Some(b"body{}".to_vec()),
            "/remote/site/font.woff2" => Some(b"font".to_vec()),
            _ => None,
        });
        let (address, stop) =
            serve_remote("/remote/site/index.html", Arc::new(b"home".to_vec()), fetch).unwrap();
        let url = url::Url::parse(&address).unwrap();
        let token = url.path().split('/').nth(1).unwrap();
        assert!(get(&address, url.path(), "").ends_with("home"));
        assert!(get(&address, &format!("/{token}/style.css"), "").ends_with("body{}"));
        assert!(get(&address, "/font.woff2", "").starts_with("HTTP/1.1 404"));
        let response = get(
            &address,
            "/font.woff2",
            &format!("Cookie: zuse_preview_{token}=1\r\n"),
        );
        assert!(response.contains("Content-Type: font/woff2"));
        assert!(response.ends_with("font"));
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn external_page_cannot_escape_its_directory() {
        let workspace = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let directory = external.path().join("gallery");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("index.html"), "<h1>Gallery</h1>").unwrap();
        std::fs::write(external.path().join("secret.txt"), "private").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(external.path(), directory.join("outside")).unwrap();
        let (address, stop) = serve(workspace.path(), &directory.join("index.html")).unwrap();
        let url = url::Url::parse(&address).unwrap();
        let token = url.path().split('/').nth(1).unwrap();
        let cookie = format!("Cookie: zuse_preview_{token}=1\r\n");
        for path in ["../secret.txt", "%2e%2e/secret.txt", "%2e%2e%2fsecret.txt"] {
            assert!(get(&address, &format!("/{token}/{path}"), "").starts_with("HTTP/1.1 404"));
            assert!(get(&address, &format!("/{path}"), &cookie).starts_with("HTTP/1.1 404"));
        }
        #[cfg(unix)]
        {
            assert!(
                get(&address, &format!("/{token}/outside/secret.txt"), "")
                    .starts_with("HTTP/1.1 404")
            );
            assert!(get(&address, "/outside/secret.txt", &cookie).starts_with("HTTP/1.1 404"));
        }
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn media_ranges_keep_one_revision_while_the_page_is_open() {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = reads.clone();
        // The file changes after every read.
        let fetch: RemoteFetch = Arc::new(move |_| {
            let revision = counted.fetch_add(1, Ordering::Relaxed) as u8;
            Some(vec![b'a' + revision; 6])
        });
        let (address, stop) =
            serve_remote("index.html", Arc::new(b"page".to_vec()), fetch).unwrap();
        let url = url::Url::parse(&address).unwrap();
        let token = url.path().split('/').nth(1).unwrap();
        let clip = format!("/{token}/clip.mp4");
        assert!(get(&address, &clip, "Range: bytes=0-2\r\n").ends_with("\r\naaa"));
        assert!(get(&address, &clip, "Range: bytes=3-\r\n").ends_with("\r\naaa"));
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        // Anything else is read again, so a reload shows its current version.
        let style = format!("/{token}/style.css");
        assert!(get(&address, &style, "").ends_with("bbbbbb"));
        assert!(get(&address, &style, "").ends_with("cccccc"));
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn only_utf8_text_is_labelled_as_such() {
        assert_eq!(
            remote_content_type("a.html", "caf\u{e9}".as_bytes()),
            "text/html; charset=utf-8"
        );
        // Windows-1252: the page's own <meta charset> has to decide.
        assert_eq!(remote_content_type("a.html", b"caf\xe9"), "text/html");
    }

    /// Answers every chunk request with a whole file, or never.
    struct Chunks {
        hang: bool,
    }
    #[async_trait::async_trait]
    impl super::super::client::WorkspaceFilesTransport for Chunks {
        async fn call(
            &self,
            _: &str,
            _: serde_json::Value,
        ) -> Result<serde_json::Value, zuse_rpc::RpcError> {
            if self.hang {
                std::future::pending::<()>().await;
            }
            Ok(serde_json::json!({
                "name": "a.png", "checkoutId": "checkout", "contentHash": "hash",
                "mimeType": "image/png", "data": "YWI=", "nextOffset": 2, "size": 2, "done": true,
            }))
        }
        async fn subscribe(
            &self,
            _: &str,
            _: serde_json::Value,
        ) -> Result<futures::stream::BoxStream<'static, serde_json::Value>, zuse_rpc::RpcError>
        {
            unreachable!()
        }
    }

    #[gpui::test]
    async fn an_asset_deadline_starts_with_its_transfer(cx: &mut gpui::TestAppContext) {
        use super::super::client::{FilesRequestContext, WorkspaceFilesClient};
        let context = FilesRequestContext {
            profile_id: None,
            target: zuse_protocol::WorkspaceTarget {
                chat_id: Some("chat".into()),
                space_id: None,
                checkout_path: None,
            },
            target_device_id: Some("asset-deadline-host".into()),
            remote_host: false,
            cwd: "/remote".into(),
            checkout_id: Some("checkout".into()),
        };
        let executor = cx.executor();
        let read = |hang| {
            let client =
                WorkspaceFilesClient::with_transport(Arc::new(Chunks { hang }), context.clone());
            let (context, background) = (context.clone(), executor.clone());
            executor.spawn(async move {
                read_remote_asset(&client, &context, "a.png", &background).await
            })
        };
        let busy =
            WorkspaceFilesClient::with_transport(Arc::new(Chunks { hang: false }), context.clone());
        let turn = busy.in_turn().await;
        let queued = read(false);
        executor.advance_clock(REMOTE_ASSET_TIMEOUT * 2);
        cx.run_until_parked();
        drop(turn);
        assert_eq!(queued.await.as_deref(), Some(b"ab".as_slice()));

        // A stalled transfer is cancelled, which frees the next one to start.
        let stalled = read(true);
        cx.run_until_parked();
        let next = read(false);
        cx.run_until_parked();
        executor.advance_clock(REMOTE_ASSET_TIMEOUT + Duration::from_secs(1));
        assert_eq!(stalled.await, None);
        assert_eq!(next.await.as_deref(), Some(b"ab".as_slice()));
    }
}
