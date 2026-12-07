//! Persist only successful live catalogs, partitioned by credential/binary context.
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zuse_protocol::Model;
use zuse_providers::{
    CatalogFailure, CatalogFailureCode, Harness, HarnessError, ModelCatalog, ModelContext,
};

#[derive(Serialize, Deserialize)]
struct Saved {
    schema_version: u32,
    fetched_at: u64,
    binary_version: Option<String>,
    catalog: Vec<Model>,
}

fn location(root: &Path, harness: &dyn Harness, context: &ModelContext) -> PathBuf {
    let id = serde_json::to_value(harness.id()).unwrap();
    root.join("model-catalogs")
        .join(id.as_str().unwrap())
        .join(format!("{}.json", context.hash))
}
fn read(path: &Path, context: &ModelContext) -> Option<Vec<Model>> {
    let saved: Saved = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (saved.schema_version == 1
        && saved.binary_version == context.binary_version
        && !saved.catalog.is_empty())
    .then_some(saved.catalog)
}
fn save(path: &Path, context: &ModelContext, models: &[Model]) -> std::io::Result<()> {
    if models.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().unwrap())?;
    let bytes = serde_json::to_vec(&Saved {
        schema_version: 1,
        fetched_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        binary_version: context.binary_version.clone(),
        catalog: models.to_vec(),
    })?;
    let staging = path.with_extension(format!("{}.partial", uuid::Uuid::new_v4()));
    let result = (|| {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&staging)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&staging, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(staging);
    }
    result
}
fn unchanged(harness: &dyn Harness, context: &ModelContext) -> bool {
    harness
        .model_context()
        .ok()
        .flatten()
        .is_some_and(|now| now.hash == context.hash)
}

// Both the request and any background refresh retain the execution lease so
// cancellation or an early disk-cache response cannot race a binary update.
pub(crate) async fn list_with_lease(
    root: &Path,
    harness: Arc<dyn Harness>,
    force: bool,
    lease: Option<Arc<tokio::sync::OwnedRwLockReadGuard<()>>>,
    pinned_models: Option<Vec<Model>>,
) -> Result<Vec<Model>, HarnessError> {
    // This check precedes both the foreground probe and its background refresh.
    if let Some(models) = pinned_models {
        return Ok(models);
    }
    let root = root.to_path_buf();
    tokio::spawn(async move {
        let _lease = lease.clone();
        list_inner(&root, harness, force, lease).await
    })
    .await
    .map_err(|error| HarnessError::Protocol(format!("model discovery task failed: {error}")))?
}

async fn list_inner(
    root: &Path,
    harness: Arc<dyn Harness>,
    force: bool,
    lease: Option<Arc<tokio::sync::OwnedRwLockReadGuard<()>>>,
) -> Result<Vec<Model>, HarnessError> {
    let Some(context) = harness.model_context().map_err(|error| {
        let failure = CatalogFailure::from(error);
        tracing::warn!(code = %failure.code, error = %failure, "Model discovery context unavailable");
        HarnessError::from(failure)
    })? else {
        return harness
            .model_catalog(force)
            .await
            .map(|catalog| catalog.models);
    };
    let path = location(root, harness.as_ref(), &context);
    let disk = read(&path, &context);
    // The refresh owns its lifetime; returning disk early must not cancel it.
    let mut refresh = tokio::spawn({
        let harness = harness.clone();
        let context = context.clone();
        let path = path.clone();
        async move {
            let _lease = lease;
            let result = harness.model_catalog(force).await;
            if !unchanged(harness.as_ref(), &context) {
                return Err(HarnessError::Protocol(
                    "model discovery context changed; retry".into(),
                ));
            }
            if let Err(error) = &result {
                let code = CatalogFailure::classify(error);
                tracing::warn!(%code, %error, "Model discovery failed");
                if !code.allows_stale() {
                    // A revoked credential must not be resurrected from disk on
                    // the next outage, even if its file contents did not change.
                    if let Err(error) = std::fs::remove_file(&path)
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        tracing::warn!(%error, "Could not retire model catalog");
                    }
                }
            }
            if let Ok(catalog) = &result
                && (catalog.source == "live"
                    || (catalog.source == "cache" && read(&path, &context).is_none()))
                && let Err(error) = save(&path, &context, &catalog.models)
            {
                tracing::warn!(%error, "Could not persist model catalog");
            }
            result
        }
    });
    let result = if disk.is_some() {
        tokio::time::timeout(Duration::from_millis(100), &mut refresh)
            .await
            .ok()
    } else {
        Some(refresh.await)
    };
    if !unchanged(harness.as_ref(), &context) {
        return Err(HarnessError::Protocol(
            "model discovery context changed; retry".into(),
        ));
    }
    let catalog = match result {
        Some(Ok(Ok(catalog))) if !catalog.models.is_empty() => catalog,
        Some(Ok(Err(error))) if !CatalogFailure::classify(&error).allows_stale() => {
            // Claude intentionally offers its manifest even while logged out.
            if harness.id() == zuse_protocol::HarnessId::ClaudeCode
                && CatalogFailure::classify(&error) == CatalogFailureCode::AuthRequired
            {
                ModelCatalog {
                    models: harness.fallback_models(),
                    source: "static",
                }
            } else {
                return Err(CatalogFailure::from(error).into());
            }
        }
        result => {
            tracing::warn!(error = ?result, binary_path = %context.binary_path.display(), binary_version = ?context.binary_version, "Model discovery unavailable");
            match disk {
                Some(models) => ModelCatalog {
                    models,
                    source: "cache",
                },
                None => {
                    let models = harness.fallback_models();
                    if models.is_empty() {
                        return Err(HarnessError::Protocol(
                            "model catalog unavailable; retry".into(),
                        ));
                    }
                    ModelCatalog {
                        models,
                        source: "static",
                    }
                }
            }
        }
    };
    tracing::info!(harness = ?harness.id(), source = catalog.source, binary_path = %context.binary_path.display(), binary_version = ?context.binary_version, model_count = catalog.models.len(), "Model discovery");
    Ok(catalog.models)
}
