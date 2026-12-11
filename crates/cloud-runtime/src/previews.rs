//! Private app links backed by leased, runtime-owned Cloudflare connectors.
use crate::{Authority, now_ms};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    time::Duration,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zuse_preview::{PreviewService, catalog::Catalog};
use zuse_protocol::{
    cloud::CloudRuntimeBootstrap,
    cloud_previews::{ProvisionRequest, ProvisionResponse, ServiceRequest},
};

struct Entry {
    process: (u32, u64, u16),
    stop: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
impl Entry {
    async fn retire(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

pub async fn run(
    previews: PreviewService,
    authority: Authority,
    mut credentials: watch::Receiver<CloudRuntimeBootstrap>,
    root: PathBuf,
    checkout: PathBuf,
    stop: CancellationToken,
) {
    let catalog = previews.catalog().clone();
    let mut changes = catalog.subscribe();
    let mut entries = BTreeMap::<String, Entry>::new();
    let mut retry = tokio::time::interval(Duration::from_secs(20));
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut binding = None;
    loop {
        if stop.is_cancelled() {
            break;
        }
        let boot = credentials.borrow_and_update().clone();
        let current = (
            boot.workspace_id,
            boot.runtime_generation,
            boot.gateway_epoch,
        );
        if binding.as_ref().is_some_and(|old| old != &current) {
            for entry in entries.values_mut() {
                entry.retire().await;
            }
            entries.clear();
        }
        binding = Some(current);
        let services: Vec<_> = catalog
            .local_services()
            .into_iter()
            .filter(|s| {
                PathBuf::from(&s.project_cwd) == checkout
                    && s.port >= 1024
                    && !matches!(s.port, 7331 | 27665 | 27666 | 27667)
            })
            .take(8)
            .collect();
        changes.borrow_and_update();
        let old_ids: Vec<_> = entries.keys().cloned().collect();
        for id in old_ids {
            let entry = &entries[&id];
            let matches = services
                .iter()
                .any(|s| s.id == id && entry.process == (s.pid, s.started_at, s.port));
            if !matches
                || entry.stop.is_cancelled()
                || entry.task.as_ref().is_some_and(|task| task.is_finished())
            {
                let mut entry = entries.remove(&id).unwrap();
                entry.retire().await;
            }
        }
        for service in services {
            if entries.contains_key(&service.id) {
                continue;
            }
            let retired = stop.child_token();
            let process = (service.pid, service.started_at, service.port);
            let task = tokio::spawn(publish(
                previews.clone(),
                authority.clone(),
                credentials.clone(),
                root.clone(),
                service.clone(),
                retired.clone(),
            ));
            entries.insert(
                service.id,
                Entry {
                    process,
                    stop: retired,
                    task: Some(task),
                },
            );
        }
        tokio::select! { biased;
            _ = stop.cancelled() => break,
            result = credentials.changed() => { if result.is_err() { break; } },
            _ = retry.tick() => {},
            result = changes.changed() => { if result.is_err() { break; } },
        }
    }
    for entry in entries.values_mut() {
        entry.retire().await;
    }
    let _ = catalog.set_cloud_urls(Default::default());
}

async fn publish(
    previews: PreviewService,
    authority: Authority,
    mut credentials: watch::Receiver<CloudRuntimeBootstrap>,
    root: PathBuf,
    service: zuse_protocol::PreviewService,
    stop: CancellationToken,
) {
    let catalog = previews.catalog().clone();
    let port = match previews
        .cloud_ingress(service.id.clone(), stop.clone())
        .await
    {
        Ok(port) => port,
        Err(_) => {
            stop.cancel();
            return;
        }
    };
    let mut request = ProvisionRequest {
        services: vec![ServiceRequest {
            id: service.id.clone(),
            name: service.name,
            port,
            app_port: service.port,
            active_at: None,
        }],
    };
    let (renew, lease) = watch::channel(0);
    let mut connector_task = None;
    let mut token_hash = None;
    let mut refresh = tokio::time::interval(Duration::from_secs(20));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! { biased;
            _ = stop.cancelled() => break,
            changed = credentials.changed() => { if changed.is_err() { break; } },
            _ = refresh.tick() => {},
        }
        let boot = credentials.borrow_and_update().clone();
        request.services[0].active_at = catalog.cloud_activity(&service.id);
        let provision = async {
            let value = authority
                .post(
                    &boot.workspace_id,
                    &["runtime", "previews"],
                    &boot.runtime_credential,
                    &serde_json::to_value(&request)?,
                )
                .await?;
            let response: ProvisionResponse = serde_json::from_value(value)?;
            validate_grants(&request, &response, now_ms())?;
            Ok::<_, anyhow::Error>(response)
        };
        let response =
            tokio::select! { biased; _ = stop.cancelled() => break, result = provision => result };
        match response {
            Ok(response) => {
                catalog.set_cloud_error(&service.id, None);
                let grant = response.services.into_iter().next().unwrap();
                use sha2::{Digest, Sha256};
                let hash = Sha256::digest(grant.connector_token.as_bytes());
                if token_hash.as_ref().is_some_and(|(old, url, scope)| {
                    old != &hash || url != &grant.url || scope != &grant.access
                }) {
                    break;
                }
                token_hash = Some((hash, grant.url.clone(), grant.access.clone()));
                renew.send_replace(response.lease_expires_at.min(now_ms() + 60_000));
                if connector_task.is_none() {
                    connector_task = Some(tokio::spawn(connector(
                        root.clone(),
                        grant,
                        lease.clone(),
                        catalog.clone(),
                        stop.clone(),
                    )));
                }
            }
            Err(error) => {
                if error
                    .downcast_ref::<crate::authority::Failure>()
                    .is_some_and(|failure| {
                        !failure.retryable && failure.code != "cloud_previews_authority_changed"
                    })
                {
                    break;
                }
                // A failed renewal does not extend the serving lease.
                catalog.set_cloud_error(
                    &service.id,
                    Some("Cloud preview could not connect. Retrying.".into()),
                );
            }
        }
    }
    stop.cancel();
    if let Some(task) = connector_task {
        let _ = task.await;
    }
    let _ = catalog.set_cloud_url(&service.id, None);
    catalog.set_cloud_error(&service.id, None);
}

fn validate_grants(
    request: &ProvisionRequest,
    response: &ProvisionResponse,
    now: i64,
) -> Result<()> {
    ensure!(
        response.lease_expires_at > now && response.lease_expires_at <= now + 65_000,
        "preview_lease_invalid"
    );
    let expected: HashSet<_> = request.services.iter().map(|s| s.id.as_str()).collect();
    let mut received = HashSet::new();
    for grant in &response.services {
        let scope = grant
            .access
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("preview_access_missing"))?;
        let issuer = reqwest::Url::parse(&scope.issuer)?;
        ensure!(
            !scope.subjects.is_empty()
                && scope.subjects.len() <= 1000
                && scope.subjects.iter().all(|s| !s.is_empty()
                    && s.len() <= 128
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
                && !scope.audience.is_empty()
                && scope.audience.len() <= 256
                && issuer.scheme() == "https"
                && issuer.username().is_empty()
                && issuer.password().is_none()
                && issuer.port().is_none()
                && issuer.path() == "/"
                && issuer.query().is_none()
                && issuer.fragment().is_none()
                && issuer
                    .host_str()
                    .is_some_and(|host| host.ends_with(".cloudflareaccess.com")),
            "preview_access_invalid"
        );
        let url = reqwest::Url::parse(&grant.url)?;
        ensure!(
            expected.contains(grant.id.as_str())
                && received.insert(grant.id.as_str())
                && !grant.connector_token.is_empty()
                && grant.connector_token.len() <= 16384
                && !grant.connector_token.chars().any(char::is_control)
                && url.scheme() == "https"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none(),
            "preview_grant_invalid"
        );
    }
    ensure!(received == expected, "preview_grant_missing");
    Ok(())
}

async fn connector(
    root: PathBuf,
    mut grant: zuse_protocol::cloud_previews::ServiceGrant,
    lease: watch::Receiver<i64>,
    catalog: Catalog,
    stop: CancellationToken,
) {
    let watchdog = tokio::spawn(watch_lease(lease, stop.clone(), now_ms));
    let access = grant.access.take().expect("validated preview access");
    let child = zuse_engine::managed_access::host::start_connector(
        &root,
        &grant.connector_token,
        stop.clone(),
    )
    .await;
    use zeroize::Zeroize;
    grant.connector_token.zeroize();
    if let Ok(child) = child {
        if !stop.is_cancelled() {
            catalog.set_cloud_access(&grant.id, access);
            let _ = catalog.set_cloud_url(&grant.id, Some(grant.url));
        }
        stop.cancelled().await;
        let _ = child.await;
    }
    stop.cancel();
    let _ = watchdog.await;
    let _ = catalog.set_cloud_url(&grant.id, None);
}

async fn watch_lease(
    mut lease: watch::Receiver<i64>,
    stop: CancellationToken,
    clock: impl Fn() -> i64,
) {
    loop {
        let expires = *lease.borrow_and_update();
        let remaining = (expires - clock()).clamp(0, 60_000) as u64;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(remaining);
        loop {
            if clock() >= expires || tokio::time::Instant::now() >= deadline {
                stop.cancel();
                return;
            }
            tokio::select! { biased;
                _ = stop.cancelled() => return,
                changed = lease.changed() => {
                    if changed.is_err() { stop.cancel(); return; }
                    break;
                },
                _ = tokio::time::sleep_until(deadline.min(tokio::time::Instant::now() + Duration::from_secs(2))) => {},
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::cloud_previews::ServiceGrant;

    #[tokio::test(start_paused = true)]
    async fn lost_authority_expires_the_connector_lease() {
        use std::sync::{
            Arc,
            atomic::{AtomicI64, Ordering},
        };
        let now = Arc::new(AtomicI64::new(100_000));
        let (renew, lease) = watch::channel(110_000);
        let stop = CancellationToken::new();
        let clock = now.clone();
        let task = tokio::spawn(watch_lease(lease, stop.clone(), move || {
            clock.load(Ordering::SeqCst)
        }));
        tokio::task::yield_now().await;
        now.store(105_000, Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(5)).await;
        assert!(!stop.is_cancelled());
        renew.send_replace(125_000);
        tokio::task::yield_now().await;
        now.store(116_000, Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(11)).await;
        tokio::task::yield_now().await;
        assert!(
            !stop.is_cancelled(),
            "Renewal must replace the old deadline"
        );
        now.store(126_000, Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(2)).await;
        task.await.unwrap();
        assert!(
            stop.is_cancelled(),
            "No successful renewal must stop serving"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_clock_rollback_cannot_extend_an_existing_lease() {
        use std::sync::{
            Arc,
            atomic::{AtomicI64, Ordering},
        };
        let clock = Arc::new(AtomicI64::new(100_000));
        let (_renew, lease) = watch::channel(110_000);
        let stop = CancellationToken::new();
        let now = clock.clone();
        let task = tokio::spawn(watch_lease(lease, stop.clone(), move || {
            now.load(Ordering::SeqCst)
        }));
        tokio::task::yield_now().await;
        clock.store(90_000, Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(11)).await;
        task.await.unwrap();
        assert!(stop.is_cancelled());
    }

    #[test]
    fn grants_cannot_change_resource_identity_or_escape_https() {
        let now = now_ms();
        let request = ProvisionRequest {
            services: vec![ServiceRequest {
                id: "app".into(),
                name: "App".into(),
                port: 41000,
                app_port: 5173,
                active_at: None,
            }],
        };
        let mut response = ProvisionResponse {
            services: vec![ServiceGrant {
                id: "app".into(),
                url: "https://app.preview.example".into(),
                connector_token: "secret".into(),
                access: Some(zuse_protocol::cloud_previews::AccessScope {
                    subjects: vec!["user-owner".into()],
                    audience: "audience".into(),
                    issuer: "https://team.cloudflareaccess.com".into(),
                }),
            }],
            lease_expires_at: now + 60_000,
        };
        assert!(validate_grants(&request, &response, now).is_ok());
        response.lease_expires_at = now + 62_000;
        assert!(
            validate_grants(&request, &response, now).is_ok(),
            "Small server clock skew is tolerated; the runtime caps its local lease at 60 seconds"
        );
        for url in [
            "http://app.preview.example",
            "https://user:secret@app.preview.example",
            "https://app.preview.example/path",
            "https://app.preview.example?secret=value",
            "https://app.preview.example:8443",
        ] {
            response.services[0].url = url.into();
            assert!(validate_grants(&request, &response, now).is_err(), "{url}");
        }
        response.services[0].url = "https://app.preview.example".into();
        response.services[0].id = "other-workspace-app".into();
        assert!(validate_grants(&request, &response, now).is_err());
        response.services[0].id = "app".into();
        response.lease_expires_at = now;
        assert!(validate_grants(&request, &response, now).is_err());
        response.lease_expires_at = now + 65_001;
        assert!(validate_grants(&request, &response, now).is_err());
    }
}
