//! Tells the server how far this computer's runs have come, for the phones of
//! the person who started it (`zuse_protocol::phone_progress`). Lossy: only
//! the latest matters, and a report that fails is made again later.
use crate::{Authority, authority::Pinned};
use std::{cmp::Reverse, collections::BTreeMap, time::Duration};
use tokio::sync::watch;
use zuse_engine::Runs;
use zuse_protocol::{
    cloud::CloudRuntimeBootstrap,
    phone_progress::{CLOUD_RUNS_PATH, CloudRuns, MAX_RUNS, NamedRun, RUN_EVERY_MS},
};

/// The pause while no phone follows, or after a report that failed.
const UNHEARD: Duration = Duration::from_secs(5 * 60);

/// Reports until the engine that `runs` come from is gone.
pub async fn report(
    mut runs: watch::Receiver<Runs>,
    authority: Authority,
    updates: watch::Receiver<CloudRuntimeBootstrap>,
    disk: String,
) {
    let api = Pinned::new(authority, updates);
    let mut told = Runs::new();
    while runs.changed().await.is_ok() {
        let latest = runs.borrow_and_update().clone();
        let report = CloudRuns {
            storage_incarnation_id: disk.clone(),
            runs: news(&latest, &told),
        };
        let answer = match serde_json::to_value(&report) {
            Ok(body) => api.call(&CLOUD_RUNS_PATH, Some(&body)).await,
            Err(error) => Err(error.into()),
        };
        let heard = match answer {
            Ok(answer) => answer["followed"] == true,
            Err(error) => {
                tracing::debug!(%error, "Run progress not reported");
                false
            }
        };
        if heard {
            told = latest;
            tokio::time::sleep(Duration::from_millis(RUN_EVERY_MS as u64)).await;
        } else {
            tokio::time::sleep(UNHEARD).await;
            // Whoever follows by then hears of everything.
            runs.mark_changed();
        }
    }
}

/// The runs that came further since `told`, the latest to begin if they are
/// more than the server takes.
fn news(latest: &Runs, told: &Runs) -> BTreeMap<String, NamedRun> {
    let mut news: Vec<_> = latest
        .iter()
        .filter(|(chat, run)| told.get(*chat) != Some(run))
        .collect();
    news.sort_by_key(|(_, run)| Reverse(run.run.began));
    news.truncate(MAX_RUNS);
    news.into_iter()
        .map(|(chat, run)| (chat.clone(), run.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_news_goes_out_and_never_more_than_the_server_takes() {
        let mut latest = Runs::new();
        for began in 0..=MAX_RUNS as i64 {
            let mut run = NamedRun::default();
            run.run.began = began;
            latest.insert(began.to_string(), run);
        }
        let first = news(&latest, &Runs::new());
        assert!(first.len() == MAX_RUNS && !first.contains_key("0"));
        let told = latest.clone();
        latest.get_mut("7").unwrap().run.done = 1;
        assert!(news(&latest, &told).keys().eq(["7"]));
    }
}
