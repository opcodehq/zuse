//! Durable host discovery for desktop senders. The chat2 outbox already
//! recovers rows on restart; a separate receipt recovers the host wake even
//! when those rows have been acknowledged and their room is cold.

use super::*;

impl DocHost {
    pub(super) fn spawn_remote_wake_delivery(&self) {
        if self.inner.config.edge.is_none() {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        self.spawn_worker(async move {
            let mut tasks = tokio::task::JoinSet::new();
            let mut active = HashSet::new();
            let mut after = String::new();
            loop {
                while let Some(result) = tasks.try_join_next() {
                    if let Ok(chat) = result {
                        active.remove(&chat);
                    }
                }
                let Some(inner) = weak.upgrade() else { return };
                let host = DocHost { inner };
                if host.workspace().is_some()
                    && host.inner.config.edge.is_some()
                    && !host.inner.edge_disconnected.load(Ordering::Acquire)
                    && active.len() < 8
                {
                    match host
                        .inner
                        .store
                        .pending_sync_jobs("remote-wake", &after, 32)
                    {
                        Ok(page) => {
                            if page.is_empty() {
                                after.clear();
                            }
                            for chat in page {
                                if active.len() >= 8 {
                                    break;
                                }
                                after = chat.clone();
                                if !active.insert(chat.clone()) {
                                    continue;
                                }
                                let weak = weak.clone();
                                tasks.spawn(async move {
                                    // Yield stalled obligations so eight dead peers cannot
                                    // indefinitely block later chats on healthy hosts.
                                    let _ = tokio::time::timeout(
                                        std::time::Duration::from_secs(12),
                                        deliver(weak, &chat),
                                    )
                                    .await;
                                    chat
                                });
                            }
                        }
                        Err(err) => tracing::warn!(%err, "remote wake discovery failed"),
                    }
                }
                drop(host);
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        });
    }
}

async fn deliver(weak: std::sync::Weak<DocHostInner>, chat: &str) {
    let mut backoff = std::time::Duration::from_millis(500);
    loop {
        let Some(inner) = weak.upgrade() else { return };
        let host = DocHost { inner };
        let Ok(Some(version)) = host.inner.store.sync_job_version(chat, "remote-wake") else {
            return;
        };
        let Some(edge) = host.inner.config.edge.clone() else {
            return;
        };
        if host.inner.edge_disconnected.load(Ordering::Acquire) {
            return;
        }
        let Some(target) = host.remote_host_for(chat) else {
            // Registry loading can precede a restored remote row. Only
            // retire deleted/local targets after registry catch-up.
            if host
                .workspace()
                .is_some_and(|w| w.sync_status().is_some_and(|s| s.synced))
            {
                let _ = host
                    .inner
                    .store
                    .complete_sync_job(chat, "remote-wake", version);
                return;
            }
            drop(host);
            tokio::time::sleep(backoff).await;
            continue;
        };
        let rows_flushed = host.inner.store.has_pending_chat_updates(chat).ok() == Some(false);
        let sent = async {
            let bearer = edge.bearer().await?;
            let url = format!("{}/device/{target}/nudge", edge.url.trim_end_matches('/'));
            host.inner
                .http
                .post(url)
                .bearer_auth(bearer)
                .json(&serde_json::json!({ "chatId": chat }))
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .map_err(|err| EngineError::Other(describe_http_error(err)))
        }
        .await;
        let accepted = match sent {
            Ok(response) if response.status().is_success() => true,
            // Another owner's device (403) or a chat id its room refuses
            // (400): no retry can change that, so the wake is settled.
            // Unclaimed (404: not connected yet) and 5xx retry.
            Ok(response) if matches!(response.status().as_u16(), 400 | 403) => {
                tracing::warn!(%chat, device = %target, status = response.status().as_u16(), "remote host wake refused; not retrying");
                true
            }
            Ok(response) => {
                tracing::debug!(%chat, device = %target, status = response.status().as_u16(), "remote host wake retrying");
                false
            }
            Err(err) => {
                tracing::debug!(%chat, device = %target, %err, "remote host wake retrying");
                false
            }
        };
        if rows_flushed
            && accepted
            && host.inner.store.has_pending_chat_updates(chat).ok() == Some(false)
        {
            match host
                .inner
                .store
                .complete_sync_job(chat, "remote-wake", version)
            {
                Ok(())
                    if host.inner.store.sync_job_version(chat, "remote-wake").ok()
                        == Some(None) =>
                {
                    return;
                }
                Ok(()) => {}
                Err(err) => tracing::warn!(%err, %chat, "remote wake completion failed"),
            }
        }
        drop(host);
        let mut wake = zuse_sync::wake::subscribe();
        let mut online = zuse_sync::wake::subscribe_online();
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {},
            _ = wake.recv() => {},
            _ = online.recv() => {},
        }
        backoff = (backoff * 2).min(std::time::Duration::from_secs(16));
    }
}
