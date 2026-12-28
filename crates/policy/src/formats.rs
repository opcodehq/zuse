//! The two ways a policy is written in a file: JSON, and a property list.
use crate::document::Entries;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::Value;
use std::fmt;

pub(crate) fn json(bytes: &[u8]) -> Result<Entries, String> {
    serde_json::Deserializer::from_slice(bytes)
        .deserialize_map(Names)
        .and_then(|entries| {
            // Nothing may follow it: half a second policy is a mistake.
            serde_json::from_slice::<serde::de::IgnoredAny>(bytes).map(|_| entries)
        })
        .map_err(|error| error.to_string())
}

pub(crate) fn plist(bytes: &[u8]) -> Result<Entries, String> {
    plist::from_bytes::<plist::Dictionary>(bytes)
        .map(|values| {
            values
                .into_iter()
                .map(|(name, value)| (name, from_plist(value)))
                .collect()
        })
        .map_err(|error| error.to_string())
}

/// Keeps a name that is there twice, where a map would quietly take the last.
struct Names;
impl<'de> Visitor<'de> for Names {
    type Value = Entries;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object with one entry per rule")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry()? {
            entries.push(entry);
        }
        Ok(entries)
    }
}

/// Only what a rule can be; anything else reads as `null`, which none can.
fn from_plist(value: plist::Value) -> Value {
    match value {
        plist::Value::Boolean(value) => value.into(),
        plist::Value::String(value) => value.into(),
        plist::Value::Integer(value) => value.as_unsigned().into(),
        plist::Value::Array(items) => items.into_iter().map(from_plist).collect(),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_name_that_is_there_twice_is_kept_twice() {
        let entries = json(br#"{"sharing":false,"sharing":true}"#).unwrap();
        assert_eq!(
            entries,
            [
                ("sharing".to_owned(), json!(false)),
                ("sharing".to_owned(), json!(true))
            ]
        );
    }

    #[test]
    fn managed_preferences_read_like_a_json_policy() {
        let entries = plist(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>allowedAgents</key><array><string>codex</string></array>
<key>maxAccess</key><string>ask</string>
<key>sharing</key><false/>
<key>usageData</key><integer>0</integer>
<key>cloudComputers</key><real>0.5</real>
</dict></plist>"#,
        )
        .unwrap();
        assert_eq!(
            Value::Object(entries.into_iter().collect()),
            json!({
                "allowedAgents": ["codex"], "maxAccess": "ask", "sharing": false,
                "usageData": 0, "cloudComputers": null,
            })
        );
    }
}
