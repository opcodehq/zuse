//! Bridge WebKit's HTTP ranges to revision-pinned workspace reads. Neither
//! the loopback server nor the UI retains the whole media file.
use super::super::client::{FileRange, WorkspaceFilesClient};
use super::*;
use futures::{StreamExt, channel::mpsc, stream};
use std::{net::TcpStream, ops::Range};
use zuse_protocol::WORKSPACE_FILE_CHUNK_BYTES as FRAME;

// Allow a seek while the browser is still closing its previous connection.
const CONNECTIONS: usize = 4;
const READ_AHEAD: usize = 6;
type Request = (Range<usize>, tokio::sync::mpsc::Sender<Vec<u8>>);

pub(super) struct Media {
    name: String,
    first: Arc<FileRange>,
    requests: mpsc::Sender<Request>,
    slots: Arc<tokio::sync::Semaphore>,
}

impl WebPreview {
    pub(in crate::files) fn stream(
        path: &str,
        first: Arc<FileRange>,
        client: WorkspaceFilesClient,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<super::super::FilesSurface>,
    ) -> Result<Self, String> {
        let (requests, incoming) = mpsc::channel::<Request>(CONNECTIONS);
        // No other files, even siblings, are reachable from a media player.
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let media = Media {
            name: name.clone(),
            first: first.clone(),
            requests,
            slots: Arc::new(tokio::sync::Semaphore::new(CONNECTIONS)),
        };
        let (url, stop) = serve_source(vec![name], Source::Stream(Arc::new(media)))?;
        let missing = Arc::new(AtomicBool::new(false));
        let failed = missing.clone();
        let executor = cx.background_executor().clone();
        let entry = path.to_owned();
        let bridge = cx.spawn(async move |this, cx| {
            let responses = incoming.map(|(range, reply)| {
                let client = &client;
                let first = &first;
                let entry = &entry;
                let executor = &executor;
                async move {
                    // Pipeline relay round trips, but deliver in byte order. Dropping
                    // the receiver on disconnect cancels outstanding reads.
                    let end = range.end;
                    let mut frames = stream::iter(range.step_by(FRAME))
                        .map(|offset| async move {
                            let read = client.read_range(entry.clone(), Some(first.checkout.clone()), Some(first.revision.clone()), offset);
                            let frame = within(executor, REMOTE_ASSET_TIMEOUT, read).await?.ok()?;
                            if frame.size != first.size || frame.bytes.len() != FRAME.min(first.size - offset) {
                                return None;
                            }
                            let mut bytes = frame.bytes;
                            bytes.truncate(end - offset);
                            Some(bytes)
                        })
                        .buffered(READ_AHEAD);
                    loop {
                        tokio::select! {
                            _ = reply.closed() => return true,
                            frame = frames.next() => match frame {
                                None => return true,
                                Some(None) => return false,
                                Some(Some(bytes)) => if reply.send(bytes).await.is_err() { return true; },
                            }
                        }
                    }
                }
            }).buffer_unordered(CONNECTIONS);
            futures::pin_mut!(responses);
            while let Some(ok) = responses.next().await {
                if !ok && !failed.swap(true, Ordering::Relaxed) {
                    let _ = this.update(cx, |_, cx| cx.notify());
                }
            }
        });
        let mut web = Self::open(url, stop, Some(bridge), window, cx);
        web.missing_assets = missing;
        Ok(web)
    }
}

impl Media {
    pub(super) fn serve(&self, mut socket: TcpStream, request: &str, decoded: &str, token: &str) {
        if decoded != self.name {
            not_found(&mut socket);
            return;
        }
        let path = Path::new(decoded);
        let kind = mime(path);
        if request
            .split_whitespace()
            .nth(1)
            .is_some_and(|url| url.ends_with("?player"))
        {
            respond_file(
                &mut socket,
                request,
                path,
                token,
                std::io::Cursor::new(&[][..]),
                0,
                kind,
            );
            return;
        }
        let Ok(slot) = self.slots.clone().try_acquire_owned() else {
            let _ =
                socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n");
            return;
        };
        let Some((start, count)) =
            response_range(&mut socket, request, token, self.first.size as u64, kind)
        else {
            return;
        };
        let mut start = start as usize;
        let end = start + count as usize;
        let first = self.first.clone();
        let mut requests = self.requests.clone();
        std::thread::spawn(move || {
            let _slot = slot;
            if start < first.bytes.len() {
                let next = end.min(first.bytes.len());
                if socket.write_all(&first.bytes[start..next]).is_err() {
                    return;
                }
                start = next;
            }
            if start == end {
                return;
            }
            let (reply, mut frames) = tokio::sync::mpsc::channel(2);
            if requests.try_send((start..end, reply)).is_err() {
                return;
            }
            while let Some(bytes) = frames.blocking_recv() {
                if socket.write_all(&bytes).is_err() {
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_seeks_past_four_gib_without_reading_the_gap() {
        let (requests, mut incoming) = mpsc::channel::<Request>(CONNECTIONS);
        let size = (1_u64 << 32) as usize + 100;
        let media = Media {
            name: "clip.mp4".into(),
            first: Arc::new(FileRange {
                size,
                bytes: b"intro".to_vec(),
                revision: "range:v1:test".into(),
                checkout: "id".into(),
            }),
            requests,
            slots: Arc::new(tokio::sync::Semaphore::new(CONNECTIONS)),
        };
        let (address, stop) =
            serve_source(vec![media.name.clone()], Source::Stream(Arc::new(media))).unwrap();
        let url = url::Url::parse(&address).unwrap();
        let get = super::super::tests::get;
        assert!(get(&address, url.path(), "Range: bytes=0-1\r\n").ends_with("in"));
        assert!(get(&address, url.path(), "Range: bytes=1-0\r\n").starts_with("HTTP/1.1 416"));
        let worker = std::thread::spawn(move || {
            let (range, reply) = futures::executor::block_on(incoming.next()).unwrap();
            assert_eq!(range, size - 3..size);
            reply.blocking_send(b"end".to_vec()).unwrap();
        });
        let response = get(&address, url.path(), "Range: bytes=-3\r\n");
        assert!(response.starts_with("HTTP/1.1 206"));
        assert!(response.ends_with("end"));
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
    }
}
