//! An agent's error as a person reads it.

const LONGEST: usize = 240;

/// The message inside the JSON an API answered with, wherever it is in it.
fn message(value: &serde_json::Value) -> Option<&str> {
    match value {
        serde_json::Value::Object(fields) => fields
            .get("message")
            .and_then(|text| text.as_str())
            .or_else(|| fields.values().find_map(message)),
        serde_json::Value::Array(values) => values.iter().find_map(message),
        _ => None,
    }
}

/// `error` on one line: what an API said rather than its JSON, without
/// terminal colors, and cut when it is long.
pub(crate) fn plain_error(error: &str) -> String {
    let said = error.find('{').and_then(|start| {
        let json = serde_json::Deserializer::from_str(&error[start..]);
        let value = json.into_iter::<serde_json::Value>().next()?.ok()?;
        let before = error[..start].trim_end_matches([' ', ':', '\n']);
        Some(match message(&value)? {
            said if before.is_empty() => said.to_owned(),
            said => format!("{before}: {said}"),
        })
    });
    let text = said.as_deref().unwrap_or(error);
    let mut plain = String::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            // A color code: everything up to its letter.
            '\x1b' => {
                characters.by_ref().find(char::is_ascii_alphabetic);
            }
            _ if character.is_whitespace() || character.is_control() => {
                if !plain.ends_with(' ') {
                    plain.push(' ');
                }
            }
            _ => plain.push(character),
        }
    }
    let plain = plain.trim();
    match plain.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", plain[..end].trim_end()),
        None => plain.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_reads_as_a_sentence() {
        for (error, plain) in [
            (
                r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
                "API Error: 529: Overloaded",
            ),
            (
                r#"{"detail":[{"message":"No such model"}]}"#,
                "No such model",
            ),
            ("\x1b[31mCould not\n  start\x1b[0m", "Could not start"),
            ("failed at {place}", "failed at {place}"),
            (r#"code {"code":5}"#, r#"code {"code":5}"#),
        ] {
            assert_eq!(plain_error(error), plain);
        }
        let long = plain_error(&"é ".repeat(500));
        assert_eq!(long.chars().count(), LONGEST);
        assert!(long.ends_with('…'));
    }
}
