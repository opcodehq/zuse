//! Private app links backed by leased, runtime-owned Cloudflare connectors.
use crate::{Authority, now_ms};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zuse_preview::{PreviewService, catalog::is_https_origin, proxy::cloud_eligible};
use zuse_protocol::{
    cloud::CloudRuntimeBootstrap,
    cloud_previews::{ProvisionRequest, ProvisionResponse, ServiceGrant, ServiceRequest},
};

/// One published app, retired when its process changes or the task ends.
struct Entry {
    process: (u32, u64, u16),
    stop: tokio_util::sync::DropGuard,
    task: tokio::task::JoinHandle<()>,
}
impl Entry {
    async fn retire(self) {
        drop(self.stop);
        let _ = self.task.await;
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
    while !stop.is_cancelled() {
        let boot = credentials.borrow_and_update().clone();
        let current = (
            boot.workspace_id,
            boot.runtime_generation,
            boot.gateway_epoch,
        );
        let rebound = binding.as_ref().is_some_and(|old| old != &current);
        binding = Some(current);
        changes.borrow_and_update();
        let services: Vec<_> = catalog
            .local_services()
            .into_iter()
            .filter(|s| PathBuf::from(&s.project_cwd) == checkout && cloud_eligible(s))
            .take(8)
            .collect();
        let retired: Vec<_> = entries
            .iter()
            .filter(|(id, entry)| {
                rebound
                    || entry.task.is_finished()
                    || !services
                        .iter()
                        .any(|s| s.id == **id && entry.process == (s.pid, s.started_at, s.port))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in retired {
            entries.remove(&id).unwrap().retire().await;
        }
        for service in services {
            if entries.contains_key(&service.id) {
                continue;
            }
            let retired = stop.child_token();
            entries.insert(
                service.id.clone(),
                Entry {
                    process: (service.pid, service.started_at, service.port),
                    stop: retired.clone().drop_guard(),
                    task: tokio::spawn(publish(
                        previews.clone(),
                        authority.clone(),
                        credentials.clone(),
                        root.clone(),
                        service,
                        retired,
                    )),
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
    for (_, entry) in entries {
        entry.retire().await;
    }
}

/// Keep one app's grant renewed and its connector running until `stop`.
async fn publish(
    previews: PreviewService,
    authority: Authority,
    mut credentials: watch::Receiver<CloudRuntimeBootstrap>,
    root: PathBuf,
    service: zuse_protocol::PreviewService,
    stop: CancellationToken,
) {
    let catalog = previews.catalog().clone();
    let Ok(port) = previews
        .cloud_ingress(service.id.clone(), stop.clone())
        .await
    else {
        stop.cancel();
        return;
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
    let mut granted = None;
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
            let lease = response.lease_expires_at;
            Ok::<_, anyhow::Error>((validate_grant(&service.id, response, now_ms())?, lease))
        };
        let response =
            tokio::select! { biased; _ = stop.cancelled() => break, result = provision => result };
        match response {
            Ok((grant, lease_expires_at)) => {
                catalog.set_cloud_error(&service.id, None);
                use sha2::{Digest, Sha256};
                // A changed token, URL or audience is a new resource: republish.
                let identity = (
                    Sha256::digest(grant.connector_token.as_bytes()),
                    grant.url.clone(),
                    grant.access.clone(),
                );
                if granted.as_ref().is_some_and(|old| old != &identity) {
                    break;
                }
                granted = Some(identity);
                renew.send_replace(lease_expires_at.min(now_ms() + 60_000));
                if connector_task.is_none() {
                    connector_task = Some(tokio::spawn(connector(
                        root.clone(),
                        grant,
                        lease.clone(),
                        previews.clone(),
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
    let _ = catalog.set_cloud_link(&service.id, None);
    catalog.set_cloud_error(&service.id, None);
}

fn validate_grant(id: &str, response: ProvisionResponse, now: i64) -> Result<ServiceGrant> {
    ensure!(
        response.lease_expires_at > now && response.lease_expires_at <= now + 65_000,
        "preview_lease_invalid"
    );
    let mut grants = response.services.into_iter();
    let (Some(grant), None) = (grants.next(), grants.next()) else {
        anyhow::bail!("preview_grant_missing");
    };
    let scope = grant
        .access
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("preview_access_missing"))?;
    ensure!(
        !scope.subjects.is_empty()
            && scope.subjects.len() <= 1000
            && scope.subjects.iter().all(|s| !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
            && !scope.audience.is_empty()
            && scope.audience.len() <= 256
            && is_https_origin(&scope.issuer)
            && reqwest::Url::parse(&scope.issuer)?
                .host_str()
                .is_some_and(|host| host.ends_with(".cloudflareaccess.com")),
        "preview_access_invalid"
    );
    ensure!(
        grant.id == id
            && !grant.connector_token.is_empty()
            && grant.connector_token.len() <= 16384
            && !grant.connector_token.chars().any(char::is_control)
            && is_https_origin(&grant.url),
        "preview_grant_invalid"
    );
    Ok(grant)
}

/// Serve `grant` until `stop` or until the lease runs out without renewal.
async fn connector(
    root: PathBuf,
    mut grant: ServiceGrant,
    lease: watch::Receiver<i64>,
    previews: PreviewService,
    stop: CancellationToken,
) {
    let catalog = previews.catalog();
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
            let _ = catalog.set_cloud_link(&grant.id, Some((grant.url, access)));
        }
        stop.cancelled().await;
        let _ = child.await;
    }
    stop.cancel();
    let _ = watchdog.await;
    let _ = catalog.set_cloud_link(&grant.id, None);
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
    use std::sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    };

    fn watch_with_clock(
        expires: i64,
    ) -> (
        watch::Sender<i64>,
        Arc<AtomicI64>,
        CancellationToken,
        tokio::task::JoinHandle<()>,
    ) {
        let now = Arc::new(AtomicI64::new(100_000));
        let (renew, lease) = watch::channel(expires);
        let stop = CancellationToken::new();
        let clock = now.clone();
        let task = tokio::spawn(watch_lease(lease, stop.clone(), move || {
            clock.load(Ordering::SeqCst)
        }));
        (renew, now, stop, task)
    }

    #[tokio::test(start_paused = true)]
    async fn lost_authority_expires_the_connector_lease() {
        let (renew, now, stop, task) = watch_with_clock(110_000);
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
        let (_renew, now, stop, task) = watch_with_clock(110_000);
        tokio::task::yield_now().await;
        now.store(90_000, Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(11)).await;
        task.await.unwrap();
        assert!(stop.is_cancelled());
    }

    #[test]
    fn grants_cannot_change_resource_identity_or_escape_https() {
        let now = now_ms();
        let response = |id: &str, url: &str, issuer: &str, lease: i64| ProvisionResponse {
            services: vec![ServiceGrant {
                id: id.into(),
                url: url.into(),
                connector_token: "secret".into(),
                access: Some(zuse_protocol::cloud_previews::AccessScope {
                    subjects: vec!["user-owner".into()],
                    audience: "audience".into(),
                    issuer: issuer.into(),
                }),
            }],
            lease_expires_at: now + lease,
        };
        let (url, issuer) = (
            "https://app.preview.example",
            "https://team.cloudflareaccess.com",
        );
        // Small server clock skew is tolerated; the runtime caps its local lease at 60 seconds.
        for lease in [60_000, 62_000] {
            assert!(validate_grant("app", response("app", url, issuer, lease), now).is_ok());
        }
        for (id, url, issuer, lease) in [
            ("app", "http://app.preview.example", issuer, 60_000),
            (
                "app",
                "https://user:secret@app.preview.example",
                issuer,
                60_000,
            ),
            ("app", "https://app.preview.example/path", issuer, 60_000),
            (
                "app",
                "https://app.preview.example?secret=value",
                issuer,
                60_000,
            ),
            ("app", "https://app.preview.example:8443", issuer, 60_000),
            ("other-workspace-app", url, issuer, 60_000),
            ("app", url, "https://issuer.example", 60_000),
            ("app", url, issuer, 0),
            ("app", url, issuer, 65_001),
        ] {
            assert!(
                validate_grant("app", response(id, url, issuer, lease), now).is_err(),
                "{id} {url} {issuer} {lease}"
            );
        }
    }
}
