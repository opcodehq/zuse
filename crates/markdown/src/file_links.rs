//! Links from one file to another, the way documents write them:
//! `../images/a%20b.png`, `chapter-2.xhtml#start`.

/// The file `target` leads to from `document`, and the place named after `#`.
///
/// Both paths start at the root the files share and use `/`, whatever the
/// host's filesystem does. A target that leaves that root, or that names a
/// scheme or another host, leads nowhere.
pub fn relative_target(document: &str, target: &str) -> Option<(String, Option<String>)> {
    let (path, anchor) = target
        .split_once('#')
        .map_or((target, None), |(path, anchor)| (path, Some(anchor)));
    let anchor = anchor.and_then(percent_decode);
    let path = percent_decode(path)?;
    if path.contains(['\\', ':', '\0']) || path.starts_with('/') {
        return None;
    }
    if path.is_empty() {
        return Some((document.into(), anchor));
    }
    let mut parts: Vec<&str> = document.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some((parts.join("/"), anchor))
}

fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let high = (rest.next()? as char).to_digit(16)?;
            let low = (rest.next()? as char).to_digit(16)?;
            bytes.push((high * 16 + low) as u8);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::relative_target;

    fn target(document: &str, target: &str) -> Option<(String, Option<String>)> {
        relative_target(document, target)
    }

    fn path(text: &str) -> Option<(String, Option<String>)> {
        Some((text.into(), None))
    }

    #[test]
    fn targets_resolve_from_the_folder_the_document_is_in() {
        assert_eq!(target("docs/guide.md", "api.md"), path("docs/api.md"));
        assert_eq!(
            target("docs/guide.md", "./img/a%20b.png"),
            path("docs/img/a b.png")
        );
        assert_eq!(target("docs/guide.md", "../README.md"), path("README.md"));
        assert_eq!(
            target("docs/guide.md", "api.md#get%20started"),
            Some(("docs/api.md".into(), Some("get started".into())))
        );
        for place in ["top", "fn:1"] {
            assert_eq!(
                target("docs/guide.md", &format!("#{place}")),
                Some(("docs/guide.md".into(), Some(place.into())))
            );
        }
    }

    #[test]
    fn targets_never_leave_the_root_or_name_another_place() {
        for escape in [
            "../../secret",
            "%2e%2e/%2e%2e/secret",
            "/etc/passwd",
            "%2fetc/passwd",
            "https://example.com/a.png",
            "file:///etc/passwd",
            "C%3a/secret",
            "..\\secret",
            "%5c%5chost/share",
            "a%00b",
            "broken%2",
            "..",
        ] {
            assert_eq!(target("docs/guide.md", escape), None, "{escape}");
        }
    }
}
