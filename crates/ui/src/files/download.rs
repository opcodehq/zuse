//! Save a host-owned file to an explicitly chosen path on the UI computer.
use super::client::WorkspaceFilesClient;
use crate::{
    icons::{self, icon},
    theme::Theme,
};
use gpui::{Context, Render, Task, Window, div, prelude::*, px};
use std::path::Path;
use zuse_viewport::privacy::SensitiveText;

pub(super) struct FileDownload {
    path: String,
    client: WorkspaceFilesClient,
    checkout: Option<String>,
    task: Option<Task<()>>,
    status: Option<String>,
}

impl FileDownload {
    pub(super) fn new(
        path: String,
        client: WorkspaceFilesClient,
        checkout: Option<String>,
    ) -> Self {
        Self {
            path,
            client,
            checkout,
            task: None,
            status: None,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let filename = Path::new(&self.path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("download");
        let destination = cx.prompt_for_new_path(&downloads_folder(), Some(filename));
        let path = self.path.clone();
        let client = self.client.clone();
        let checkout = self.checkout.clone();
        self.status = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let destination = match destination.await {
                    Ok(Ok(Some(path))) => path,
                    Ok(Ok(None)) | Err(_) => return Ok(None),
                    Ok(Err(error)) => return Err(error.to_string()),
                };
                cx.background_executor()
                    .spawn(async move {
                        save_download(&destination, &client, path, checkout)
                            .await
                            .map(|()| Some("Downloaded".to_string()))
                    })
                    .await
            }
            .await;
            let _ = this.update(cx, |view, cx| {
                view.task = None;
                view.status = match result {
                    Ok(status) => status,
                    Err(error) => Some(format!("Download failed: {error}")),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// Where a save dialog starts. A Finder-launched app's working directory is
/// `/`, so it starts somewhere the user can write.
pub(crate) fn downloads_folder() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|home| !home.is_empty())
        .map(std::path::PathBuf::from)
        .map(|home| {
            let downloads = home.join("Downloads");
            if downloads.is_dir() { downloads } else { home }
        })
        .unwrap_or_default()
}

async fn save_download(
    destination: &Path,
    client: &WorkspaceFilesClient,
    path: String,
    checkout: Option<String>,
) -> Result<(), String> {
    use futures::{StreamExt as _, stream};
    use std::io::Write as _;
    use zuse_protocol::WORKSPACE_FILE_CHUNK_BYTES;

    let parent = destination.parent().ok_or("Choose a destination folder")?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    if let Some(first) = client
        .open_range(path.clone(), checkout.clone())
        .await
        .map_err(|error| error.to_string())?
    {
        staged
            .write_all(&first.bytes)
            .map_err(|error| error.to_string())?;
        // Pipeline a bounded window across the relay, writing in offset order.
        // Any error drops the temporary file without replacing the destination.
        let offsets = (first.bytes.len()..first.size).step_by(WORKSPACE_FILE_CHUNK_BYTES);
        let mut ranges = stream::iter(offsets)
            .map(|offset| {
                client.read_range(
                    path.clone(),
                    Some(first.checkout.clone()),
                    Some(first.revision.clone()),
                    offset,
                )
            })
            .buffered(8);
        let mut written = first.bytes.len();
        while let Some(range) = ranges.next().await {
            let range = range.map_err(|error| error.to_string())?;
            if range.size != first.size
                || range.bytes.len() != WORKSPACE_FILE_CHUNK_BYTES.min(first.size - written)
            {
                return Err("File changed or incomplete download".into());
            }
            staged
                .write_all(&range.bytes)
                .map_err(|error| error.to_string())?;
            written += range.bytes.len();
        }
    } else {
        // Older hosts only support the size-limited snapshot transfer.
        let (_, bytes) = client
            .read_preview_file(path, checkout)
            .await
            .map_err(|error| error.to_string())?;
        staged
            .write_all(&bytes)
            .map_err(|error| error.to_string())?;
    }
    staged
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    staged
        .persist(destination)
        .map_err(|error| error.to_string())?;
    Ok(())
}

impl Render for FileDownload {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.task.is_some();
        let theme = Theme::of(cx).clone();
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(11.0))
            .child(
                super::toolbar_button(
                    "files-download",
                    if busy {
                        "Downloading file…"
                    } else {
                        "Download file to this computer"
                    },
                )
                .size(px(super::chrome::BUTTON))
                .rounded_full()
                .opacity(if busy { 0.45 } else { 1.0 })
                .child(
                    icon(icons::ARROW_DOWN)
                        .size(px(crate::surface_chrome::ICON_SIZE))
                        .text_color(theme.text_muted),
                )
                .when(!busy, |el| {
                    el.on_click(cx.listener(|view, _, _, cx| view.start(cx)))
                }),
            )
            .when_some(self.status.clone(), |el, status| {
                el.child(div().pr(px(4.0)).child(SensitiveText::new(status)))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Host {
        calls: std::sync::atomic::AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
    }
    #[async_trait::async_trait]
    impl super::super::client::WorkspaceFilesTransport for Host {
        async fn call(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, zuse_rpc::RpcError> {
            use base64::Engine as _;
            use std::sync::atomic::Ordering;
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(method, zuse_rpc::methods::READ_WORKSPACE_FILE_CHUNK);
            assert_eq!(params["chatId"], "chat");
            assert_eq!(params["targetDeviceId"], "owner");
            assert_eq!(params["expectedCheckoutId"], "checkout");
            if params["path"] == "stream.mp4" {
                use zuse_protocol::WORKSPACE_FILE_CHUNK_BYTES as CHUNK;
                let offset = params["offset"].as_u64().unwrap() as usize;
                let size = CHUNK * 2 + 3;
                let end = size.min(offset + CHUNK);
                let bytes = vec![(offset / CHUNK) as u8; end - offset];
                let expected = if offset == 0 {
                    zuse_protocol::WORKSPACE_RANGE_PROBE
                } else {
                    "range:v1:a"
                };
                assert_eq!(params["expectedContentHash"], expected);
                let changed = offset > 0 && self.fail.load(Ordering::SeqCst);
                return Ok(serde_json::json!({
                    "checkoutId": "checkout",
                    "contentHash": if changed { "range:v1:b" } else { "range:v1:a" },
                    "name": "stream.mp4",
                    "mimeType": "video/mp4",
                    "data": base64::engine::general_purpose::STANDARD.encode(bytes),
                    "size": size,
                    "nextOffset": end,
                    "done": end == size,
                }));
            }
            if self.fail.load(Ordering::SeqCst) {
                return Err(zuse_rpc::RpcError::Closed);
            }
            let bytes = [0, 255, 1, 128];
            Ok(
                serde_json::json!({ "checkoutId": "checkout", "contentHash": "version", "name": "cloud.bin", "mimeType": "application/octet-stream", "data": base64::engine::general_purpose::STANDARD.encode(bytes), "size": bytes.len(), "nextOffset": bytes.len(), "done": true }),
            )
        }
        async fn subscribe(
            &self,
            _: &str,
            _: serde_json::Value,
        ) -> Result<super::super::client::WorkspaceWatchStream, zuse_rpc::RpcError> {
            Err(zuse_rpc::RpcError::Closed)
        }
    }

    fn fixture() -> (std::sync::Arc<Host>, WorkspaceFilesClient) {
        let host = std::sync::Arc::new(Host {
            calls: 0.into(),
            fail: false.into(),
        });
        let context = super::super::client::FilesRequestContext {
            profile_id: None,
            target: zuse_protocol::WorkspaceTarget {
                chat_id: Some("chat".into()),
                space_id: None,
                checkout_path: None,
            },
            target_device_id: Some("owner".into()),
            remote_host: false,
            cwd: "/remote".into(),
            checkout_id: Some("checkout".into()),
        };
        let client = WorkspaceFilesClient::with_transport(host.clone(), context);
        (host, client)
    }

    #[tokio::test]
    async fn streams_in_order_and_discards_partial_download_on_revision_change() {
        use zuse_protocol::WORKSPACE_FILE_CHUNK_BYTES as CHUNK;
        let (host, client) = fixture();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("local.mp4");
        let save = || save_download(&path, &client, "stream.mp4".into(), Some("checkout".into()));
        save().await.unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            [vec![0; CHUNK], vec![1; CHUNK], vec![2; 3]].concat()
        );
        std::fs::write(&path, b"original").unwrap();
        host.fail.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(save().await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[gpui::test]
    fn local_save_dialog_downloads_from_owner_and_failures_preserve_existing_files(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::sync::atomic::Ordering;
        let (host, client) = fixture();
        let view =
            cx.new(|_| FileDownload::new("cloud.bin".into(), client, Some("checkout".into())));
        view.update(cx, |view, cx| view.start(cx));
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert_eq!(
            host.calls.load(Ordering::SeqCst),
            0,
            "cancelling save must not read the host"
        );
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("local.bin");
        view.update(cx, |view, cx| view.start(cx));
        cx.simulate_new_path_selection(|_| Some(path.clone()));
        cx.run_until_parked();
        assert_eq!(std::fs::read(&path).unwrap(), [0, 255, 1, 128]);
        host.fail.store(true, Ordering::SeqCst);
        view.update(cx, |view, cx| view.start(cx));
        cx.simulate_new_path_selection(|_| Some(path.clone()));
        cx.run_until_parked();
        assert_eq!(std::fs::read(&path).unwrap(), [0, 255, 1, 128]);
        view.read_with(cx, |view, _| {
            assert!(view.status.as_ref().unwrap().contains("failed"))
        });
    }
}
