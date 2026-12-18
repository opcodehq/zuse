//! A failed refresh is not a new catalog. Keep the last successful response
//! for the same credential context, coalesce callers, and respect rate limits.
use crate::{CatalogFailure, CatalogFailureCode, HarnessError, ModelCatalog};
use std::{
    future::Future,
    time::{Duration, Instant},
};
use zuse_protocol::Model;

#[derive(Default)]
pub(crate) struct Catalog {
    pub(crate) state: tokio::sync::Mutex<State>,
}

#[derive(Default)]
pub(crate) struct State {
    context: Option<[u8; 32]>,
    models: Option<Vec<Model>>,
    pub(crate) retry_at: Option<Instant>,
    error: Option<CatalogFailure>,
    completed_at: Option<Instant>,
}

impl Catalog {
    #[cfg(test)]
    pub(crate) async fn get<F, Fut, K>(
        &self,
        context: K,
        discover: F,
    ) -> Result<Vec<Model>, HarnessError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<Vec<Model>, HarnessError>>,
        K: Fn() -> Result<[u8; 32], HarnessError>,
    {
        self.get_with(false, context, discover)
            .await
            .map(|r| r.models)
    }

    /// The last successful catalog for `key`, without refreshing or waiting:
    /// `None` when cold, for another credential, or while a refresh holds it.
    pub(crate) fn cached_for(&self, key: [u8; 32]) -> Option<Vec<Model>> {
        let state = self.state.try_lock().ok()?;
        if state.context != Some(key) {
            return None;
        }
        state.models.clone()
    }

    pub(crate) async fn get_with<F, Fut, K>(
        &self,
        force: bool,
        context: K,
        discover: F,
    ) -> Result<ModelCatalog, HarnessError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<Vec<Model>, HarnessError>>,
        K: Fn() -> Result<[u8; 32], HarnessError>,
    {
        self.get_with_timeout(force, Duration::from_secs(20), context, discover)
            .await
    }

    pub(crate) async fn get_with_timeout<F, Fut, K>(
        &self,
        force: bool,
        timeout: Duration,
        context: K,
        mut discover: F,
    ) -> Result<ModelCatalog, HarnessError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<Vec<Model>, HarnessError>>,
        K: Fn() -> Result<[u8; 32], HarnessError>,
    {
        let requested_at = Instant::now();
        let mut state = self.state.lock().await;
        let key = context()?;
        if state.context != Some(key) {
            *state = State {
                context: Some(key),
                ..State::default()
            };
        }
        if state.completed_at.is_some_and(|at| at >= requested_at)
            || (!force && state.retry_at.is_some_and(|at| Instant::now() < at))
        {
            return cached(&state).map(|models| ModelCatalog {
                models,
                source: "cache",
            });
        }
        let refresh = async {
            let mut error = CatalogFailure {
                code: CatalogFailureCode::Failed,
                message: "model catalog unavailable".into(),
            };
            for attempt in 0..3 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(250 * attempt)).await;
                }
                match discover().await {
                    Ok(models) if !models.is_empty() => return Ok(models),
                    Ok(_) => {
                        error = CatalogFailure {
                            code: CatalogFailureCode::Failed,
                            message: "Harness returned an empty model catalog".into(),
                        }
                    }
                    Err(e) => error = e.into(),
                }
                // Repeating a rate-limited or unauthenticated call cannot heal
                // it. A subsequent login changes the context and bypasses cooldown.
                if !error.code.allows_stale() || needs_cooldown(&error.message) {
                    break;
                }
            }
            Err(error)
        };
        let result = tokio::time::timeout(timeout, refresh)
            .await
            .unwrap_or_else(|_| {
                Err(CatalogFailure {
                    code: CatalogFailureCode::Timeout,
                    message: "Harness model discovery timed out".into(),
                })
            });
        // Never publish a response from a login that changed during the request.
        if context()? != key {
            *state = State::default();
            return Err(HarnessError::Protocol(
                "Harness credentials changed during model discovery; retry".into(),
            ));
        }
        let source = if result.is_ok() { "live" } else { "cache" };
        state.completed_at = Some(Instant::now());
        match result {
            Ok(models) => {
                state.models = Some(models);
                state.error = None;
                state.retry_at = Some(Instant::now() + Duration::from_secs(60));
            }
            Err(error) => {
                if !error.code.allows_stale() {
                    state.models = None;
                }
                tracing::warn!(code = %error.code, %error, retaining_catalog = state.models.is_some(), "Harness model refresh failed");
                let cooldown = if !error.code.allows_stale() || needs_cooldown(&error.message) {
                    60
                } else {
                    10
                };
                state.error = Some(error);
                state.retry_at = Some(Instant::now() + Duration::from_secs(cooldown));
            }
        }
        cached(&state).map(|models| ModelCatalog { models, source })
    }
}

fn needs_cooldown(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    [
        "rate limit",
        "rate-limit",
        "429",
        "unauthenticated",
        "unauthorized",
        "not authenticated",
        "isn't signed in",
        "auth_required",
        "401",
        "api key",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern))
}

fn cached(state: &State) -> Result<Vec<Model>, HarnessError> {
    state.models.clone().ok_or_else(|| {
        state
            .error
            .clone()
            .unwrap_or_else(|| CatalogFailure {
                code: CatalogFailureCode::Failed,
                message: "Harness model catalog is unavailable; retry".into(),
            })
            .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    fn models(id: &str) -> Vec<Model> {
        vec![Model {
            id: id.into(),
            label: id.into(),
            description: None,
            reasoning_levels: vec![],
            options: vec![],
            unlimited: false,
        }]
    }

    #[tokio::test]
    async fn account_change_and_in_flight_login_never_leak_the_old_catalog() {
        let cache = Catalog::default();
        cache
            .get(|| Ok([1; 32]), || async { Ok(models("old-account")) })
            .await
            .unwrap();
        assert!(
            cache
                .get(
                    || Ok([2; 32]),
                    || async { Err(HarnessError::Protocol("invalid API key".into())) }
                )
                .await
                .is_err()
        );
        let key = AtomicUsize::new(3);
        assert!(
            cache
                .get(
                    || Ok([key.load(Ordering::Relaxed) as u8; 32]),
                    || async {
                        key.store(4, Ordering::Relaxed);
                        Ok(models("raced-login"))
                    }
                )
                .await
                .is_err()
        );
        assert_eq!(
            cache
                .get(|| Ok([4; 32]), || async { Ok(models("new-account")) })
                .await
                .unwrap(),
            models("new-account")
        );
    }
}
