//! Waiting for a change instead of asking on a timer.
//!
//! The account feed names what changed. A reader that waits here asks the
//! server once per change, and on a timer only while the feed is down
//! (EGRESS-11).
use super::*;
use serde_json::Value;
use std::time::Duration;

pub(crate) struct ChangeFeed {
    account: String,
    organization: Option<String>,
    events: Option<zuse_rpc::RpcSubscription>,
    live: bool,
}

impl ChangeFeed {
    pub(crate) fn new(account: String, organization: Option<String>) -> Self {
        Self {
            account,
            organization,
            events: None,
            live: false,
        }
    }

    pub(crate) fn follows(&self, account: &str, organization: Option<&str>) -> bool {
        self.account == account && self.organization.as_deref() == organization
    }

    /// Returns when an event of one of `kinds` arrived, when one may have been
    /// missed, or after `down` without the feed and `live` with it.
    pub(crate) async fn changed(
        &mut self,
        engine: &EngineHandle,
        executor: &gpui::BackgroundExecutor,
        kinds: &[&str],
        down: Duration,
        live: Duration,
    ) {
        let mut down = std::pin::pin!(executor.timer(down));
        let mut live = std::pin::pin!(executor.timer(live));
        if self.events.is_none() {
            let params = serde_json::json!({
                "expectedAccountId": self.account,
                "expectedOrganizationId": self.organization,
            });
            self.events = tokio::select! {
                events = engine.client().subscribe_scoped(
                    zuse_protocol::methods::CLOUD_EVENTS,
                    params,
                ) => events.ok(),
                _ = down.as_mut() => return,
            };
        }
        loop {
            let Some(events) = self.events.as_mut() else {
                self.live = false;
                down.await;
                return;
            };
            let frame = tokio::select! {
                biased;
                frame = events.recv() => frame,
                _ = down.as_mut(), if !self.live => return,
                _ = live.as_mut() => return,
            };
            let Some(frame) = frame else {
                self.events = None;
                continue;
            };
            let mut changed = self.heard(&frame, kinds);
            // Everything that is already here is one change.
            while let Some(events) = self.events.as_mut()
                && let Ok(frame) = events.try_recv()
            {
                changed |= self.heard(&frame, kinds);
            }
            if changed {
                return;
            }
        }
    }

    fn heard(&mut self, frame: &Value, kinds: &[&str]) -> bool {
        if frame["accountId"].as_str() != Some(self.account.as_str())
            || frame["organizationId"].as_str() != self.organization.as_deref()
        {
            return false;
        }
        let (live, changed) = read_frame(&frame["data"], kinds);
        if let Some(live) = live {
            self.live = live;
        }
        changed
    }
}

/// Whether the frame says the feed is up or down, and whether something of
/// `kinds` may have changed: an event, or a moment before which one was missed.
pub(crate) fn read_frame(data: &Value, kinds: &[&str]) -> (Option<bool>, bool) {
    match data["type"].as_str() {
        Some("connected") => (Some(true), true),
        Some("revalidate") if data["live"] == true => (Some(true), true),
        Some("reset") => (None, true),
        Some("events") => (
            Some(true),
            data["events"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|event| event["kind"].as_str().is_some_and(|k| kinds.contains(&k))),
        ),
        Some("reconnecting" | "disabled" | "closed" | "error") => (Some(false), false),
        _ => (None, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_change_it_waits_for_or_a_gap_wakes_a_reader() {
        let mut feed = ChangeFeed::new("me".into(), Some("team".into()));
        let mut heard = |data: Value| {
            let woke = feed.heard(
                &json!({"accountId":"me","organizationId":"team","data":data}),
                &["github"],
            );
            (woke, feed.live)
        };
        assert_eq!(
            heard(json!({"type":"revalidate","live":false})),
            (false, false)
        );
        assert_eq!(heard(json!({"type":"connected"})), (true, true));
        assert_eq!(
            heard(json!({"type":"events","events":[{"kind":"workspace"}]})),
            (false, true)
        );
        assert_eq!(
            heard(json!({"type":"events","events":[{"kind":"workspace"},{"kind":"github"}]})),
            (true, true)
        );
        assert_eq!(heard(json!({"type":"reconnecting"})), (false, false));
        assert_eq!(heard(json!({"type":"reset"})), (true, false));
        // Joining a feed that is already up: what came before was missed.
        assert_eq!(
            heard(json!({"type":"revalidate","live":true})),
            (true, true)
        );
        // Another workspace's feed says nothing about this one.
        assert!(!feed.heard(
            &json!({"accountId":"me","organizationId":null,"data":{"type":"connected"}}),
            &["github"],
        ));
    }
}
