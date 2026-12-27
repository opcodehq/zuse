//! Bounded on-device execution authority. Billing and account controls stay usable
//! when execution is denied. A fresh admission is required for each new dispatch.
//! Runs on this computer are free in every workspace: a plan only unlocks cloud
//! computers (docs/adr/0001), so admission checks membership, never payment.
use crate::{EngineError, account::Account};
use futures::StreamExt;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
const LEASE: Duration = Duration::from_secs(120);
/// Running agents renew once this much of the lease is used. A renewal that
/// gets no answer is tried again every `POLL` for the rest of it.
const RENEW_AFTER: Duration = Duration::from_secs(60);
pub(crate) const POLL: Duration = Duration::from_secs(5);
struct Lease {
    validated: Option<Instant>,
    token: CancellationToken,
    membership: Option<String>,
}
impl Lease {
    fn renewal_due(&self, now: Instant) -> bool {
        self.validated
            .is_none_or(|last| now.saturating_duration_since(last) >= RENEW_AFTER)
    }
    fn transient(&self, now: Instant) {
        if self
            .validated
            .is_none_or(|last| now.saturating_duration_since(last) >= LEASE)
        {
            self.token.cancel();
        }
    }
    /// Due again at once, so an agent that outlived the refusal is stopped too.
    fn deny(&mut self) {
        self.validated = None;
        self.token.cancel();
    }
}
pub(crate) struct WorkspaceAuthority {
    account: Account,
    user: String,
    organization: String,
    origin: String,
    http: reqwest::Client,
    lease: Arc<Mutex<Lease>>,
    refresh: tokio::sync::Mutex<()>,
}
impl WorkspaceAuthority {
    pub fn new(
        account: Account,
        user: String,
        organization: String,
        origin: String,
    ) -> Result<Arc<Self>, EngineError> {
        let parsed = reqwest::Url::parse(&origin)
            .map_err(|_| EngineError::Other("Workspace authority origin is invalid.".into()))?;
        let loopback = parsed
            .host_str()
            .is_some_and(|host| matches!(host, "127.0.0.1" | "::1"));
        if (parsed.scheme() != "https" && !(parsed.scheme() == "http" && loopback))
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || parsed.path() != "/"
        {
            return Err(EngineError::Other(
                "Workspace authority requires a secure service origin.".into(),
            ));
        }
        let token = account.session_cancellation().child_token();
        let membership = account.selected_membership();
        Ok(Arc::new(Self {
            account,
            user,
            organization,
            origin,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(4))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| EngineError::Other("Workspace authority is unavailable.".into()))?,
            lease: Arc::new(Mutex::new(Lease {
                validated: None,
                token,
                membership,
            })),
            refresh: tokio::sync::Mutex::new(()),
        }))
    }
    pub fn cancelled(&self) -> bool {
        self.lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .token
            .is_cancelled()
    }
    fn current(&self) -> bool {
        self.account
            .status()
            .user
            .is_some_and(|user| user.id == self.user)
            && self
                .account
                .selected_workspace()
                .is_none_or(|org| org == self.organization)
    }
    async fn check(&self) -> Result<String, bool> {
        if !self.current() {
            return Err(true);
        }
        let credential = self.account.credential().await.map_err(|_| false)?;
        let mut membership = None;
        for capability in ["own-machines", "byok"] {
            let response = self
                .http
                .post(format!(
                    "{}/v1/workspace/admission",
                    self.origin.trim_end_matches('/')
                ))
                .bearer_auth(&credential.access_token)
                .header(
                    "x-zuse-workspace",
                    format!("organization:{}", self.organization),
                )
                .query(&[("observation", true)])
                .json(&serde_json::json!({"capability":capability}))
                .send()
                .await
                .map_err(|_| false)?;
            if matches!(response.status().as_u16(), 401 | 403) {
                return Err(true);
            }
            if !response.status().is_success() {
                return Err(false);
            }
            let mut bytes = Vec::new();
            let mut body = response.bytes_stream();
            while let Some(chunk) = body.next().await {
                let chunk = chunk.map_err(|_| false)?;
                if bytes.len() + chunk.len() > 16384 {
                    return Err(false);
                }
                bytes.extend_from_slice(&chunk);
            }
            let admitted: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| false)?;
            let member = admitted["membershipId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or(false)?
                .to_owned();
            if admitted["allowed"] != true
                || admitted["workspaceId"] != self.organization
                || admitted["userId"] != self.user
                || admitted["capability"] != capability
                || !self.current()
            {
                return Err(true);
            }
            if membership
                .as_ref()
                .is_some_and(|previous| previous != &member)
            {
                return Err(true);
            }
            membership = Some(member);
        }
        membership.ok_or(false)
    }
    pub async fn refresh(&self) -> Result<(), EngineError> {
        let _refresh = self.refresh.lock().await;
        let response = tokio::time::timeout(Duration::from_secs(5), self.check())
            .await
            .unwrap_or(Err(false));
        let now = Instant::now();
        let mut lease = self
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match response {
            Ok(member) => {
                if lease
                    .membership
                    .as_ref()
                    .is_some_and(|previous| previous != &member)
                {
                    lease.deny();
                    return Err(EngineError::Other(
                        "Workspace membership changed. Reopen this workspace.".into(),
                    ));
                }
                if lease.token.is_cancelled() {
                    lease.token = self.account.session_cancellation().child_token();
                }
                lease.validated = Some(now);
                lease.membership = Some(member);
                // Expiry is independent of queued refreshes or network latency.
                // A renewed lease supersedes this deadline; a stalled refresh
                // can never extend already-running execution indefinitely.
                let expiry = self.lease.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(LEASE).await;
                    let lease = expiry
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if lease.validated == Some(now) {
                        lease.token.cancel();
                    }
                });
                Ok(())
            }
            Err(true) => {
                lease.deny();
                Err(EngineError::Other("Workspace execution access was revoked. Check membership and billing before restarting.".into()))
            }
            Err(false) => {
                lease.transient(now);
                Err(EngineError::Other(if lease.token.is_cancelled(){"Workspace authority could not be renewed within two minutes. Execution paused; reconnect and retry."}else{"Workspace authority is temporarily unavailable. New execution is blocked; the current authority lease is bounded to two minutes."}.into()))
            }
        }
    }
    /// Whether running agents need their access asked for again now.
    pub fn renewal_due(&self) -> bool {
        self.lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .renewal_due(Instant::now())
    }
    pub async fn admit(&self) -> Result<CancellationToken, EngineError> {
        self.refresh().await?;
        let token = self
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .token
            .child_token();
        if token.is_cancelled() {
            return Err(EngineError::Other(
                "Workspace execution access changed during admission.".into(),
            ));
        }
        Ok(token)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transient_failures_have_a_bounded_lease_but_denial_is_immediate() {
        let now = Instant::now();
        let lease = Lease {
            validated: Some(now),
            token: CancellationToken::new(),
            membership: Some("member".into()),
        };
        assert!(!lease.renewal_due(now + RENEW_AFTER - POLL));
        assert!(lease.renewal_due(now + RENEW_AFTER));
        lease.transient(now + LEASE - POLL);
        assert!(!lease.token.is_cancelled());
        assert!(
            lease.renewal_due(now + LEASE - POLL),
            "a renewal without an answer is tried again"
        );
        lease.transient(now + LEASE);
        assert!(lease.token.is_cancelled());
        let mut denied = Lease {
            validated: Some(now),
            token: CancellationToken::new(),
            membership: None,
        };
        denied.deny();
        assert!(denied.token.is_cancelled());
        assert!(denied.renewal_due(now));
    }
    #[tokio::test]
    async fn mock_denial_cancels_immediately_but_transient_does_not_claim_revocation() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let status = Arc::new(std::sync::atomic::AtomicU16::new(200));
        let fixture = status.clone();
        let unpaid = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let billing_fixture = unpaid.clone();
        let app=axum::Router::new().route("/v1/workspace/admission",axum::routing::post(move |axum::Json(body):axum::Json<serde_json::Value>|{let fixture=fixture.clone();let billing_fixture=billing_fixture.clone();async move{
            let status=axum::http::StatusCode::from_u16(fixture.load(std::sync::atomic::Ordering::Acquire)).unwrap();
            (status,axum::Json(serde_json::json!({"billingRequired":billing_fixture.load(std::sync::atomic::Ordering::Acquire),"allowed":true,"workspaceId":"team","userId":"alice","membershipId":"member","capability":body["capability"]})))
        }}));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let account = Account::fixture_signed_in(root.path(), origin.clone(), "alice");
        let authority =
            WorkspaceAuthority::new(account, "alice".into(), "team".into(), origin).unwrap();
        assert!(authority.renewal_due());
        let run = authority.admit().await.unwrap();
        assert!(!authority.renewal_due(), "a new run's check counts");
        // A workspace without a plan still runs on this computer: a plan
        // only unlocks cloud computers.
        unpaid.store(true, std::sync::atomic::Ordering::Release);
        authority.refresh().await.unwrap();
        authority.admit().await.unwrap();
        assert!(!run.is_cancelled());
        unpaid.store(false, std::sync::atomic::Ordering::Release);
        authority.admit().await.unwrap();
        status.store(503, std::sync::atomic::Ordering::Release);
        let error = authority.admit().await.unwrap_err();
        assert!(error.to_string().contains("temporarily unavailable"));
        assert!(!run.is_cancelled());
        status.store(403, std::sync::atomic::Ordering::Release);
        let error = authority.refresh().await.unwrap_err();
        assert!(error.to_string().contains("revoked"));
        assert!(run.is_cancelled());
        server.abort();
    }
}
