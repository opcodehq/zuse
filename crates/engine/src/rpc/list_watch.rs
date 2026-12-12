//! Opt-in keyed list updates: keep all rows, send only changed ones after opening.
use futures::{StreamExt, stream::BoxStream};
use serde::Serialize;
use std::collections::HashMap;
use tokio::sync::watch;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListFrame<T> {
    #[serde(skip_serializing_if = "Option::is_none")]
    reset: Option<Vec<T>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    upsert: Vec<T>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    remove: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<Vec<String>>,
    count: usize,
}

pub(super) fn stream<T>(
    rx: watch::Receiver<Vec<T>>,
    key: fn(&T) -> &str,
) -> BoxStream<'static, zuse_rpc::RpcStreamItem>
where
    T: Serialize + Clone + PartialEq + Send + Sync + 'static,
{
    futures::stream::unfold(
        (rx, None::<Vec<T>>),
        move |(mut rx, mut previous)| async move {
            loop {
                if previous.is_some() {
                    rx.changed().await.ok()?;
                }
                let current = rx.borrow_and_update().clone();
                let count = current.len();
                let frame = if let Some(previous) = &previous {
                    let by_id: HashMap<_, _> = previous.iter().map(|row| (key(row), row)).collect();
                    let now: HashMap<_, _> = current.iter().map(|row| (key(row), row)).collect();
                    let upsert = current
                        .iter()
                        .filter(|row| by_id.get(key(row)).copied() != Some(*row))
                        .cloned()
                        .collect::<Vec<_>>();
                    let remove = previous
                        .iter()
                        .filter(|row| !now.contains_key(key(row)))
                        .map(|row| key(row).to_owned())
                        .collect::<Vec<_>>();
                    let order = (!previous.iter().map(key).eq(current.iter().map(key)))
                        .then(|| current.iter().map(|row| key(row).to_owned()).collect());
                    if upsert.is_empty() && remove.is_empty() && order.is_none() {
                        continue;
                    }
                    ListFrame {
                        reset: None,
                        upsert,
                        remove,
                        order,
                        count,
                    }
                } else {
                    ListFrame {
                        reset: Some(current.clone()),
                        upsert: Vec::new(),
                        remove: Vec::new(),
                        order: None,
                        count,
                    }
                };
                previous = Some(current);
                return Some((zuse_rpc::RpcStreamItem::new(frame), (rx, previous)));
            }
        },
    )
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    #[derive(Clone, Debug, PartialEq, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct SpaceRow {
        id: String,
        device_id: String,
        path: String,
        name: Option<String>,
        git_detected: bool,
        created_at: String,
    }

    fn make_spaces(count: usize) -> Vec<SpaceRow> {
        (0..count)
            .map(|i| SpaceRow {
                id: format!("space-{i:03}"),
                device_id: format!("device-{}", i % 3),
                path: format!("/Users/developer/workspace/project-repo-{i}"),
                name: Some(format!("Project {i}")),
                git_detected: i % 2 == 0,
                created_at: "2026-12-09T12:00:00Z".into(),
            })
            .collect()
    }

    fn decode_item(item: zuse_rpc::RpcStreamItem) -> serde_json::Value {
        let encoded = item.encode(1).unwrap();
        let frame: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        frame["item"].clone()
    }

    #[tokio::test]
    async fn emits_reset_then_minimal_upserts_dedup_and_removals() {
        let initial = make_spaces(50);
        let full_bytes = serde_json::to_vec(&initial).unwrap().len();
        let (tx, rx) = watch::channel(initial.clone());
        let mut s = stream(rx, |row| &row.id);

        let first = decode_item(s.next().await.expect("initial reset"));
        assert_eq!(first["count"], 50);
        assert_eq!(first["reset"].as_array().unwrap().len(), 50);
        assert!(first.get("upsert").is_none());
        assert!(first.get("remove").is_none());

        // Sending an identical snapshot must not emit anything; follow immediately with 1 changed row.
        tx.send(initial.clone()).unwrap();
        let mut updated = initial.clone();
        updated[12].name = Some("Renamed Project 12".into());
        tx.send(updated.clone()).unwrap();

        let second = decode_item(s.next().await.expect("single-row upsert"));
        let delta_bytes = serde_json::to_vec(&second).unwrap().len();
        assert_eq!(second["count"], 50);
        assert!(second.get("reset").is_none());
        assert!(second.get("remove").is_none());
        assert!(second.get("order").is_none());
        let upserts = second["upsert"].as_array().unwrap();
        assert_eq!(upserts.len(), 1);
        assert_eq!(upserts[0]["id"], "space-012");
        assert_eq!(upserts[0]["name"], "Renamed Project 12");

        let saved = 100.0 * (1.0 - delta_bytes as f64 / full_bytes as f64);
        println!(
            "MEASURED_PR11_ENGINE_DELTA full={full_bytes} delta={delta_bytes} saved={saved:.1}%"
        );
        assert!(delta_bytes * 10 < full_bytes);

        let mut removed = updated;
        let gone = removed.remove(5).id;
        tx.send(removed).unwrap();
        let third = decode_item(s.next().await.expect("removal frame"));
        assert_eq!(third["count"], 49);
        assert_eq!(third["remove"], serde_json::json!([gone]));
        assert_eq!(third["order"].as_array().unwrap().len(), 49);
    }
}
