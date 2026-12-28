//! Files that show as something other than text: images, PDFs, Word
//! documents, spreadsheets and books. Each is read whole from the computer it
//! is on, and never changed.
use super::{
    client::{FilesClientError, FilesRequestContext, WorkspaceFilesClient},
    document_preview::DocumentPreview,
    image_preview::{self, ImagePreview},
    markdown_preview::WebLinkHandler,
    preview::HeaderPlacement,
};
use gpui::{AnyElement, App, AppContext, BackgroundExecutor, Entity, FocusHandle, IntoElement};
use std::{future::Future, sync::Arc, time::Duration};
use zuse_document_reader::Format;

/// A transfer through the relay can require hundreds of round trips.
pub(super) const READ_LIMIT: Duration = Duration::from_secs(120);
pub(super) const READ_TIMED_OUT: &str =
    "The preview timed out. Check the connection to the computer and retry.";

/// Where a file's bytes are read from.
#[derive(Clone)]
pub(super) enum Source {
    Workspace(FilesRequestContext, WorkspaceFilesClient),
    /// Already in memory, like a file inside an archive.
    Embedded(Arc<Vec<u8>>),
}

impl Source {
    /// The file at `path`, up to the size a preview may transfer.
    pub async fn read(self, path: String) -> Result<Arc<Vec<u8>>, String> {
        match self {
            Self::Embedded(bytes) => Ok(bytes),
            Self::Workspace(context, client) => {
                let checkout = context
                    .checkout_id
                    .filter(|id| !id.is_empty() && !super::path_is_outside(&path));
                let (_, bytes) = client
                    .read_preview_file(path, checkout)
                    .await
                    .map_err(read_error)?;
                Ok(Arc::new(bytes))
            }
        }
    }

    /// An image and its type, which the computer it is on tells.
    pub async fn read_image(self, path: String) -> Result<(String, Vec<u8>), String> {
        match self {
            Self::Embedded(bytes) => Ok((mime_of(&path).to_owned(), bytes.as_ref().clone())),
            Self::Workspace(_, client) => client.read_preview_image(path).await.map_err(read_error),
        }
    }
}

/// The type of an image, for those that can't be told from their bytes.
pub(super) fn mime_of(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("svg") => "image/svg+xml",
        Some("tga") => "image/x-tga",
        _ => "",
    }
}

fn read_error(error: FilesClientError) -> String {
    tracing::warn!(%error, "file preview read failed");
    match error {
        FilesClientError::Transport(_) => "Lost contact with the computer. Reconnect and retry.",
        FilesClientError::Unsupported(_) => {
            "Update Zuse on the computer that owns this file to preview it."
        }
        FilesClientError::Decode(message) | FilesClientError::Request(message)
            if message.contains("MiB preview limit") =>
        {
            return message;
        }
        _ => "Could not load the preview. Check that the file is still available and retry.",
    }
    .into()
}

/// What `load` ends in, or `late` once it takes longer than `limit`.
pub(super) async fn within<T>(
    limit: Duration,
    late: &'static str,
    executor: &BackgroundExecutor,
    load: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    use futures::future::{Either, select};
    match select(Box::pin(load), Box::pin(executor.timer(limit))).await {
        Either::Left((result, _)) => result,
        Either::Right(_) => Err(late.into()),
    }
}

pub(super) fn supported(path: &str) -> bool {
    image_preview::supported(path) || Format::of(path).is_some()
}

#[derive(Clone)]
pub(super) enum BinaryPreview {
    Image(Entity<ImagePreview>),
    Document(Entity<DocumentPreview>),
}

impl BinaryPreview {
    pub fn open(path: String, source: Source, web_links: WebLinkHandler, cx: &mut App) -> Self {
        match Format::of(&path) {
            Some(format) => Self::Document(
                cx.new(|cx| DocumentPreview::new(path, format, source, web_links, cx)),
            ),
            None => Self::Image(cx.new(|cx| ImagePreview::new(path, source, cx))),
        }
    }

    /// Shows the file as it is now.
    pub fn reload(&self, source: Source, cx: &mut App) {
        match self {
            Self::Image(view) => view.update(cx, |view, cx| view.reload_from(source, cx)),
            Self::Document(view) => view.update(cx, |view, cx| view.reload_from(source, cx)),
        }
    }

    /// Gives up its memory until it is shown again.
    pub fn suspend(&self, cx: &mut App) {
        match self {
            Self::Image(view) => view.update(cx, |view, cx| view.suspend(cx)),
            Self::Document(view) => view.update(cx, |view, cx| view.suspend(cx)),
        }
    }

    pub fn activate(&self, cx: &mut App) {
        match self {
            Self::Image(view) => view.update(cx, |view, cx| view.activate(cx)),
            Self::Document(view) => view.update(cx, |view, cx| view.activate(cx)),
        }
    }

    pub fn deleted(&self, cx: &mut App) {
        match self {
            Self::Image(view) => view.update(cx, |view, cx| view.deleted(cx)),
            Self::Document(view) => view.update(cx, |view, cx| view.deleted(cx)),
        }
    }

    pub fn focus(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Image(view) => view.read(cx).focus.clone(),
            Self::Document(view) => view.read(cx).focus.clone(),
        }
    }

    pub fn header_placement(&self) -> HeaderPlacement {
        match self {
            Self::Image(_) => HeaderPlacement::Media,
            Self::Document(_) => HeaderPlacement::Page,
        }
    }

    pub fn into_element(self) -> AnyElement {
        match self {
            Self::Image(view) => view.into_any_element(),
            Self::Document(view) => view.into_any_element(),
        }
    }
}
