//! Save a host-owned file to an explicitly chosen path on the UI computer.
use super::client::WorkspaceFilesClient;
use crate::{
    icons::{self, icon},
    theme::Theme,
};
use gpui::{Context, Render, Task, Window, div, prelude::*, px};
use std::path::Path;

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
        let directory = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from)
            .map(|home| {
                let downloads = home.join("Downloads");
                if downloads.is_dir() { downloads } else { home }
            })
            .unwrap_or_default();
        let destination = cx.prompt_for_new_path(&directory, Some(filename));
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
                // The first chunk establishes a fresh identity; continuations pin it.
                let (_, bytes) = client
                    .read_preview_file(path, checkout)
                    .await
                    .map_err(|error| error.to_string())?;
                cx.background_executor()
                    .spawn(async move {
                        save_download(&destination, &bytes).map(|()| Some("Downloaded".to_string()))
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

fn save_download(destination: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let parent = destination.parent().ok_or("Choose a destination folder")?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    staged.write_all(bytes).map_err(|error| error.to_string())?;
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
            .when_some(self.status.clone(), |el, status| el.child(status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn downloads_preserve_exact_binary_and_empty_files() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("report.pdf");
        let bytes = include_bytes!("../../testdata/pdf-preview.pdf");
        save_download(&path, bytes).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        save_download(&path, &[]).unwrap();
        assert!(std::fs::read(&path).unwrap().is_empty());
        assert!(save_download(&folder.path().join("missing/file"), bytes).is_err());
        assert_eq!(
            std::fs::read_dir(folder.path()).unwrap().count(),
            1,
            "no partial download files remain"
        );
    }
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
        ) -> Result<tokio::sync::mpsc::Receiver<serde_json::Value>, zuse_rpc::RpcError> {
            Err(zuse_rpc::RpcError::Closed)
        }
    }

    #[gpui::test]
    fn local_save_dialog_downloads_from_owner_and_failures_preserve_existing_files(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::sync::{Arc, atomic::Ordering};
        let host = Arc::new(Host {
            calls: 0.into(),
            fail: false.into(),
        });
        let context = super::super::client::FilesRequestContext {
            target: zuse_protocol::WorkspaceTarget {
                chat_id: Some("chat".into()),
                space_id: None,
                checkout_path: None,
            },
            target_device_id: Some("owner".into()),
            cwd: "/remote".into(),
            checkout_id: Some("checkout".into()),
        };
        let client = WorkspaceFilesClient::with_transport(host.clone(), context);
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
