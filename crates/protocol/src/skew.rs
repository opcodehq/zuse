//! Version skew: what one side does with a message from a newer peer.
//!
//! The desktop app, the cloud API server and each computer's runtime update
//! on their own schedules, so any of them can read a message written by a
//! newer build. The rules (`internal-docs/version-skew.md`):
//!
//! ```text
//! unknown field          ─▶ ignored        (no `deny_unknown_fields` on a type a peer writes)
//! unknown enum value     ─▶ `Unknown`      (`#[serde(other)]`), or dropped from a list
//! unknown list item      ─▶ dropped        ([`known_items`]), the rest still read
//! new behaviour          ─▶ a capability the reader advertised, never a version compare
//! ```
//!
//! The tests in `crates/protocol/tests/version_skew.rs` decode messages from
//! a newer build with these types and fail when a crossing type turns strict.
use serde::{Deserialize, Deserializer, de::DeserializeOwned};

/// A runtime advertising this reads server messages by the rules above:
/// unknown fields in commands, bindings, catalogs, grants and directives are
/// ignored, and an unknown value in a list is dropped. A server may add an
/// optional field to what it sends such a runtime without asking for another
/// capability. A runtime without it predates the rules: send it only fields
/// it already knows (see the capability list in the contract).
pub const ADDITIVE_WIRE_CAPABILITY: &str = "zuse-additive-wire-v1";

/// Reads a JSON list, keeping the items this build understands and dropping
/// the rest: a reasoning level, plan or event a newer peer added is left out
/// instead of failing every item beside it. `null` reads as empty.
pub fn known_items<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let items = Option::<Vec<serde_json::Value>>::deserialize(deserializer)?;
    Ok(items
        .into_iter()
        .flatten()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

/// [`known_items`] for a JSON object: entries whose value this build can't
/// read are dropped.
pub fn known_entries<'de, D, T>(
    deserializer: D,
) -> Result<std::collections::BTreeMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let entries =
        Option::<serde_json::Map<String, serde_json::Value>>::deserialize(deserializer)?;
    Ok(entries
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some((key, serde_json::from_value(value).ok()?)))
        .collect())
}

/// An optional value this build can't read (a newer peer's plan or reason)
/// reads as absent, so the message around it still reads. Use only where
/// absent already has a meaning the reader handles.
pub fn known_or_none<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// [`known_items`] for a JSON value already in hand.
pub fn known_items_of<T: DeserializeOwned>(value: &serde_json::Value) -> Vec<T> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| serde_json::from_value(item.clone()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Level {
        Low,
        High,
    }
    #[derive(Debug, PartialEq, Deserialize)]
    struct Model {
        #[serde(default, deserialize_with = "known_items")]
        levels: Vec<Level>,
    }

    #[test]
    fn a_newer_value_in_a_list_is_dropped_and_the_rest_are_kept() {
        let model: Model =
            serde_json::from_value(json!({"levels":["low","persistent","high"]})).unwrap();
        assert_eq!(model.levels, [Level::Low, Level::High]);
        let empty: Model = serde_json::from_value(json!({"levels":null})).unwrap();
        assert!(empty.levels.is_empty());
        assert_eq!(
            known_items_of::<Level>(&json!(["high", 7, "low"])),
            [Level::High, Level::Low]
        );
    }
}
