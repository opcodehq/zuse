//! One initialize response feeds both picker catalogs for two minutes.
use crate::HarnessError;
use serde_json::Value;
use std::{future::Future, time::Duration};
use tokio::time::Instant;

#[derive(Default)]
pub(super) struct InitializeCache {
    state: tokio::sync::Mutex<State>,
}
#[derive(Default)]
struct State {
    context: Option<[u8; 32]>,
    completed_at: Option<Instant>,
    response: Option<Result<Value, String>>,
}
impl InitializeCache {
    pub(super) async fn get<F, Fut>(
        &self,
        context: impl Fn() -> Result<[u8; 32], HarnessError>,
        probe: F,
    ) -> Result<Value, HarnessError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Value, HarnessError>>,
    {
        let requested_at = Instant::now();
        let mut state = self.state.lock().await;
        let key = context()?;
        if state.context != Some(key) {
            *state = State {
                context: Some(key),
                ..Default::default()
            };
        }
        if let (Some(at), Some(response)) = (state.completed_at, &state.response)
            && (at >= requested_at || (response.is_ok() && at.elapsed() < Duration::from_secs(120)))
        {
            return response.clone().map_err(HarnessError::Protocol);
        }
        let response = probe().await.map_err(|error| error.to_string());
        if context()? != key {
            *state = State::default();
            return Err(HarnessError::Protocol(
                "Claude credentials changed during initialize; retry".into(),
            ));
        }
        state.completed_at = Some(Instant::now());
        state.response = Some(response.clone());
        response.map_err(HarnessError::Protocol)
    }
}
