//! How AppKit spells a key in a menu.

/// The character for `key`, a single character or a name such as `space`, `f5`
/// or `pageup`.
pub(crate) fn key_equivalent(key: &str) -> Option<char> {
    let mut chars = key.chars();
    if let (Some(only), None) = (chars.next(), chars.next()) {
        return Some(only.to_ascii_lowercase());
    }
    Some(match key {
        "space" => ' ',
        "enter" => '\r',
        "tab" => '\t',
        "backspace" => '\u{8}',
        "delete" => '\u{7f}',
        // The rest are AppKit's own, NSUpArrowFunctionKey and on.
        "up" => '\u{f700}',
        "down" => '\u{f701}',
        "left" => '\u{f702}',
        "right" => '\u{f703}',
        "insert" => '\u{f727}',
        "home" => '\u{f729}',
        "end" => '\u{f72b}',
        "pageup" => '\u{f72c}',
        "pagedown" => '\u{f72d}',
        _ => {
            let number: u32 = key.strip_prefix('f')?.parse().ok()?;
            (1..=35).contains(&number).then_some(0xf703 + number)
        }
        .and_then(char::from_u32)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_characters_appkit_draws_them_from() {
        for (key, character) in [
            ("a", 'a'),
            ("K", 'k'),
            ("7", '7'),
            ("space", ' '),
            ("insert", '\u{f727}'),
            ("f1", '\u{f704}'),
            ("f5", '\u{f708}'),
            ("f20", '\u{f717}'),
        ] {
            assert_eq!(key_equivalent(key), Some(character), "{key}");
        }
        for key in ["", "f0", "f36", "fn", "capslock"] {
            assert_eq!(key_equivalent(key), None, "{key}");
        }
    }
}
