//! Joining spoken words with the text around them.
use unicode_normalization::char::is_combining_mark;

/// Whether two pieces of text need a space between them. Chinese, Japanese,
/// Thai, Lao, Khmer and Burmese write none.
pub fn need_space(before: &str, after: &str) -> bool {
    let mut back = before.chars().rev().filter(|c| !is_combining_mark(*c));
    let ends = match back.next() {
        // A straight quote closes when something stands before it.
        Some('"' | '\'') => back
            .next()
            .is_some_and(|c| !c.is_whitespace() && !"([".contains(c)),
        Some(c) => spaced(c) || ".,;:!?)]،؛؟”’»".contains(c),
        None => false,
    };
    let starts = |c: char| spaced(c) || "([“¿¡".contains(c);
    ends && after.chars().next().is_some_and(starts)
}

fn spaced(c: char) -> bool {
    let unspaced = matches!(c,
        '\u{0e00}'..='\u{0eff}' // Thai and Lao
        | '\u{1000}'..='\u{109f}' // Burmese
        | '\u{1780}'..='\u{17ff}' // Khmer
        | '\u{3005}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9f}' // Japanese
        | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}' // Chinese
    );
    c.is_alphanumeric() && !unspaced
}

#[cfg(test)]
mod tests {
    use super::need_space;

    #[test]
    fn words_that_would_touch_get_a_space_where_their_script_writes_one() {
        for (before, after) in [
            ("Please", "open it"),
            ("Done.", "Open it"),
            ("Say \"hello\"", "next"),
            ("said.”", "Next"),
            ("cafe\u{301}", "please"),
            ("Привет", "мир"),
            ("파일을", "열어"),
            ("مرحبا", "بالعالم"),
        ] {
            assert!(need_space(before, after), "{before} | {after}");
        }
        for (before, after) in [
            ("", "Open it"),
            ("Please ", "open it"),
            ("(", "see"),
            ("Say \"", "hello"),
            ("the file", ", then"),
            ("確認", "してください"),
            ("สวัสดี", "ครับ"),
        ] {
            assert!(!need_space(before, after), "{before} | {after}");
        }
    }
}
