//! Keyed presentation lists. Legacy arrays remain accepted during mixed upgrades.
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub fn apply(current: &mut Vec<Value>, frame: &Value, key: &str) -> Result<(), &'static str> {
    apply_with(
        current,
        frame,
        |row| Ok(row.clone()),
        |row| row.get(key).and_then(Value::as_str),
        false,
    )
}

/// Apply a keyed delta frame (or legacy array snapshot) onto a typed entity list atomically.
pub fn apply_typed<T: DeserializeOwned>(
    current: &mut Vec<T>,
    frame: &Value,
    id_of: impl Fn(&T) -> &str,
) -> Result<(), &'static str> {
    apply_with(
        current,
        frame,
        |row| serde_json::from_value(row.clone()).map_err(|_| "Invalid list row"),
        |row| Some(id_of(row)).filter(|id| !id.is_empty()),
        true,
    )
}

fn apply_with<T>(
    current: &mut Vec<T>,
    frame: &Value,
    mut parse_row: impl FnMut(&Value) -> Result<T, &'static str>,
    id_of: impl Fn(&T) -> Option<&str>,
    strict_array_reset: bool,
) -> Result<(), &'static str> {
    let mut parse_reset = |rows: &[Value], check_ids: bool| -> Result<Vec<T>, &'static str> {
        let mut parsed = Vec::with_capacity(rows.len());
        let mut seen = HashSet::with_capacity(rows.len());
        for row in rows {
            let item = parse_row(row)?;
            if check_ids {
                let id = id_of(&item).ok_or("Missing list row id")?.to_owned();
                if !seen.insert(id) {
                    return Err("Duplicate reset list id");
                }
            }
            parsed.push(item);
        }
        Ok(parsed)
    };
    if let Some(rows) = frame.as_array() {
        *current = parse_reset(rows, strict_array_reset)?;
        return Ok(());
    }
    if let Some(rows) = frame.get("reset").and_then(Value::as_array) {
        if let Some(count) = frame.get("count").and_then(Value::as_u64)
            && count != rows.len() as u64
        {
            return Err("List count mismatch");
        }
        *current = parse_reset(rows, strict_array_reset)?;
        return Ok(());
    }
    let upsert = frame
        .get("upsert")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let remove = frame
        .get("remove")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut parsed_upserts = Vec::with_capacity(upsert.len());
    let mut updates = HashSet::with_capacity(upsert.len());
    for row in upsert {
        let item = parse_row(row)?;
        let key = id_of(&item).ok_or("Missing list row id")?.to_owned();
        if !updates.insert(key.clone()) {
            return Err("Duplicate updated list id");
        }
        parsed_upserts.push((key, item));
    }
    let mut ids = current
        .iter()
        .map(|row| id_of(row).map(str::to_owned).ok_or("Missing list row id"))
        .collect::<Result<Vec<_>, _>>()?;
    let removed = remove
        .iter()
        .map(|v| v.as_str().ok_or("Invalid removed id"))
        .collect::<Result<HashSet<_>, _>>()?;
    ids.retain(|id| !removed.contains(id.as_str()));
    let mut seen: HashSet<String> = ids.iter().cloned().collect();
    if seen.len() != ids.len() {
        return Err("Duplicate existing list id");
    }
    for (key, _) in &parsed_upserts {
        if seen.insert(key.clone()) {
            ids.push(key.clone());
        }
    }
    if let Some(order) = frame.get("order").and_then(Value::as_array) {
        let order = order
            .iter()
            .map(|v| v.as_str().map(str::to_owned).ok_or("Invalid ordered id"))
            .collect::<Result<Vec<_>, _>>()?;
        if order.len() != ids.len()
            || order.iter().collect::<HashSet<_>>().len() != order.len()
            || order.iter().any(|id| !seen.contains(id))
        {
            return Err("List order mismatch");
        }
        ids = order;
    }
    if frame.get("count").and_then(Value::as_u64) != Some(ids.len() as u64) {
        return Err("List count mismatch");
    }
    // Validation finishes before mutation. Move existing rows instead of deep
    // copying every sidebar row on every status update.
    let mut rows: HashMap<String, T> = std::mem::take(current)
        .into_iter()
        .map(|row| {
            let id = id_of(&row).unwrap().to_owned();
            (id, row)
        })
        .collect();
    for (key, item) in parsed_upserts {
        rows.insert(key, item);
    }
    *current = ids
        .into_iter()
        .map(|id| rows.remove(&id).unwrap())
        .collect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SpaceRow {
        id: String,
        device_id: String,
        path: String,
        name: Option<String>,
    }

    #[test]
    fn apply_typed_handles_reset_upserts_removals_and_desync() {
        let full: Vec<SpaceRow> = (0..40)
            .map(|i| SpaceRow {
                id: format!("space-{i:02}"),
                device_id: format!("dev-{}", i % 3),
                path: format!("/Users/dev/workspace/project-repo-{i}"),
                name: Some(format!("Project {i}")),
            })
            .collect();
        let full_bytes = serde_json::to_vec(&full).unwrap().len();

        let mut list: Vec<SpaceRow> = Vec::new();
        apply_typed(&mut list, &json!({ "reset": full, "count": 40 }), |row| {
            &row.id
        })
        .unwrap();
        assert_eq!(list.len(), 40);

        let delta = json!({
            "upsert": [{
                "id": "space-07",
                "deviceId": "dev-1",
                "path": "/Users/dev/workspace/project-repo-7",
                "name": "Renamed Project 7"
            }],
            "count": 40
        });
        let delta_bytes = serde_json::to_vec(&delta).unwrap().len();
        apply_typed(&mut list, &delta, |row| &row.id).unwrap();
        assert_eq!(list[7].name.as_deref(), Some("Renamed Project 7"));

        let saved = 100.0 * (1.0 - delta_bytes as f64 / full_bytes as f64);
        println!(
            "MEASURED_PR14_TYPED_DELTA full={full_bytes} delta={delta_bytes} saved={saved:.1}%"
        );
        assert!(delta_bytes * 10 < full_bytes);

        let order: Vec<String> = list
            .iter()
            .map(|s| s.id.clone())
            .filter(|id| id != "space-02")
            .collect();
        apply_typed(
            &mut list,
            &json!({ "remove": ["space-02"], "order": order, "count": 39 }),
            |row| &row.id,
        )
        .unwrap();
        assert_eq!(list.len(), 39);
        assert!(list.iter().all(|s| s.id != "space-02"));

        let snapshot = list.clone();
        assert!(
            apply_typed(
                &mut list,
                &json!({ "upsert": [snapshot[0].clone()], "count": 99 }),
                |row| &row.id,
            )
            .is_err()
        );
        assert!(
            apply_typed(
                &mut list,
                &json!({ "remove": ["space-03"], "order": ["space-00", "missing"], "count": 38 }),
                |row| &row.id,
            )
            .is_err()
        );
        assert!(
            apply_typed(
                &mut list,
                &json!({ "reset": [{ "id": "", "deviceId": "d", "path": "/p", "name": null }], "count": 1 }),
                |row| &row.id,
            )
            .is_err()
        );
        assert_eq!(list, snapshot);
    }
}
