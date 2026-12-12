//! File references emitted by the Visualize plugin. Only complete, standalone
//! references are executable; examples in code or prose stay ordinary Markdown.
use crate::Block;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visualization {
    pub path: String,
    pub wide: bool,
}

pub fn parse(source: &str) -> Option<Visualization> {
    let json = source
        .trim()
        .strip_prefix("\u{e200}visualize\u{e202}")?
        .strip_suffix('\u{e201}')?;
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let path = value.get("path")?.as_str()?;
    if !path.starts_with('/')
        || path.contains(['\0', '\n', '\r', '\\'])
        || !path.rsplit_once('.').is_some_and(|(_, ext)| {
            ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")
        })
    {
        return None;
    }
    Some(Visualization {
        path: path.to_owned(),
        wide: value.get("mode").and_then(|mode| mode.as_str()) == Some("wide"),
    })
}

pub fn from_block(block: &Block) -> Option<Visualization> {
    let Block::Paragraph { runs } = block else {
        return None;
    };
    if runs.iter().any(|run| run.style != Default::default()) {
        return None;
    }
    parse(&runs.iter().map(|run| run.text.as_str()).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_references_only() {
        let source =
            "\u{e200}visualize\u{e202}{\"path\":\"/tmp/a file.html\",\"mode\":\"wide\"}\u{e201}";
        assert_eq!(
            parse(source),
            Some(Visualization {
                path: "/tmp/a file.html".into(),
                wide: true
            })
        );
        let tree = crate::parse_full(source);
        assert!(from_block(&tree.blocks[0].block).is_some());
        for source in [
            "\u{e200}visualize\u{e202}{\"path\":\"/tmp/a.html\"}",
            "\u{e200}visualize\u{e202}{\"path\":\"https://example.com/a.html\"}\u{e201}",
            "\u{e200}visualize\u{e202}{\"path\":\"/tmp/a.js\"}\u{e201}",
            "\u{e200}visualize\u{e202}{bad}\u{e201}",
        ] {
            assert!(parse(source).is_none(), "{source}");
        }
        for source in [
            format!("`{source}`"),
            format!("```text\n{source}\n```"),
            format!("Example: {source}"),
        ] {
            assert!(from_block(&crate::parse_full(&source).blocks[0].block).is_none());
        }
    }
}
