use zuse_sensitive::{Match, find};

/// Characters a generated key could have. Tests write them as `#`, so no
/// file here holds what a secret scanner takes for a leaked key.
const KEY: &str = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";

/// `text` with every match in `«…»`.
pub fn mark(text: &str, found: &[Match]) -> String {
    let mut marked = String::new();
    let mut at = 0;
    for part in found {
        marked += &text[at..part.range.start];
        marked += &format!("«{}»", &text[part.range.clone()]);
        at = part.range.end;
    }
    marked + &text[at..]
}

/// Asserts that [`find`] matches what `marked` puts in `«…»`, and nothing
/// else.
pub fn expect(marked: &str) {
    let marked = marked.replace('#', KEY);
    let text = marked.replace(['«', '»'], "");
    assert_eq!(mark(&text, &find(&text)), marked);
}
