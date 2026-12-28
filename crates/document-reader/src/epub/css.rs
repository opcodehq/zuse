//! What a book's stylesheets say about emphasis.
//!
//! Most exporters mark italics and bold with classes of their own instead of
//! `em` and `strong`, so without the stylesheet they would be lost. Rules
//! for a tag, a class or both are read; any other selector is skipped.
use crate::{
    package::{Package, resolve},
    style::{Shift, TextStyle},
    xml::Element,
};
use std::collections::HashMap;

/// The most stylesheet text read for one chapter.
const MAX_CSS_BYTES: usize = 4 << 20;

/// What rules say about an element, as far as a client can show it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Look {
    pub text: TextStyle,
    pub centered: Option<bool>,
    /// Starts on a line of its own, whatever its tag usually does.
    pub block: Option<bool>,
    /// Lists in it have neither bullets nor numbers.
    pub unmarked: Option<bool>,
}

impl Look {
    fn over(self, base: Self) -> Self {
        Self {
            text: self.text.over(base.text),
            centered: self.centered.or(base.centered),
            block: self.block.or(base.block),
            unmarked: self.unmarked.or(base.unmarked),
        }
    }

    /// From declarations, as in `font-style: italic; text-align: center`.
    fn read(declarations: &str) -> Self {
        let mut look = Self::default();
        for declaration in declarations.split(';') {
            let Some((property, value)) = declaration.split_once(':') else {
                continue;
            };
            let value = value.trim().to_ascii_lowercase();
            let value = value.trim_end_matches("!important").trim_end();
            let text = &mut look.text;
            match property.trim().to_ascii_lowercase().as_str() {
                "font-style" => {
                    text.italic = match value {
                        "italic" | "oblique" => Some(true),
                        "normal" => Some(false),
                        _ => text.italic,
                    };
                }
                "font-weight" => {
                    text.bold = match value {
                        "bold" | "bolder" => Some(true),
                        "normal" | "lighter" => Some(false),
                        _ => value
                            .parse()
                            .map_or(text.bold, |weight: u32| Some(weight >= 600)),
                    };
                }
                "text-decoration" | "text-decoration-line" => {
                    text.underline = Some(value.contains("underline"));
                    text.strikethrough = Some(value.contains("line-through"));
                }
                "vertical-align" => {
                    text.shift = match value {
                        "super" => Some(Shift::Above),
                        "sub" => Some(Shift::Below),
                        "baseline" => Some(Shift::None),
                        _ => text.shift,
                    };
                }
                "text-align" => look.centered = Some(value == "center"),
                "list-style" | "list-style-type" => {
                    look.unmarked = Some(value.split_whitespace().next() == Some("none"));
                }
                "display" => {
                    text.hidden = Some(value == "none");
                    look.block = match value {
                        "block" => Some(true),
                        "inline" => Some(false),
                        _ => None,
                    };
                }
                _ => {}
            }
        }
        look
    }
}

/// The rules that apply to one page.
#[derive(Default)]
pub(super) struct Css {
    /// By selector, with where the latest one stands among all of them.
    rules: HashMap<String, (usize, Look)>,
    count: usize,
}

impl Css {
    /// Reads the stylesheets the page names and the ones it holds.
    pub fn read(package: &Package, part: &str, page: &Element) -> Self {
        let mut css = Self::default();
        let mut room = MAX_CSS_BYTES;
        for element in page.find("head").into_iter().flat_map(Element::elements) {
            let sheet = match element.name.as_str() {
                "style" => element.text(),
                "link" if element.attr("rel") == Some("stylesheet") => {
                    let bytes = element
                        .attr("href")
                        .and_then(|address| resolve(part, address))
                        .and_then(|(sheet, _)| package.read(&sheet).ok());
                    String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned()
                }
                _ => continue,
            };
            let Some(left) = room.checked_sub(sheet.len()) else {
                break;
            };
            room = left;
            css.add(&sheet);
        }
        css
    }

    fn add(&mut self, sheet: &str) {
        let sheet = without_comments(sheet);
        let mut rest = sheet.as_str();
        while let Some((before, after)) = rest.split_once('{') {
            // What stands before a rule can end with a statement like
            // `@import`, or the end of a block that was skipped.
            let selectors = before.rsplit([';', '}']).next().unwrap_or(before);
            if selectors.trim_start().starts_with('@') {
                rest = after_block(after);
                continue;
            }
            let (declarations, after) = after.split_once('}').unwrap_or((after, ""));
            rest = after;
            let look = Look::read(declarations);
            if look == Look::default() {
                continue;
            }
            for selector in selectors.split(',').map(str::trim) {
                let is_simple = selector
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
                if is_simple {
                    self.count += 1;
                    let rule = self.rules.entry(selector.to_owned()).or_default();
                    *rule = (self.count, look.over(rule.1));
                }
            }
        }
    }

    pub fn look(&self, element: &Element) -> Look {
        let tag = element.name.as_str();
        let classes = element.attr("class").unwrap_or_default();
        let mut found: Vec<(u8, usize, Look)> = Vec::new();
        let mut find = |rank, selector: &str| {
            if let Some((position, look)) = self.rules.get(selector) {
                found.push((rank, *position, *look));
            }
        };
        find(0, tag);
        for class in classes.split_ascii_whitespace() {
            find(1, &format!(".{class}"));
            find(2, &format!("{tag}.{class}"));
        }
        found.sort_by_key(|(rank, position, _)| (*rank, *position));
        let own = element.attr("style").map(Look::read).unwrap_or_default();
        found
            .into_iter()
            .rev()
            .fold(own, |look, (_, _, base)| look.over(base))
    }
}

fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, comment)) = rest.split_once("/*") {
        out.push_str(before);
        rest = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

/// What follows the block `css` starts inside of.
fn after_block(css: &str) -> &str {
    let mut depth = 1;
    for (index, character) in css.char_indices() {
        match character {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &css[index + 1..];
        }
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(css: &str, tag: &str, attributes: &[(&str, &str)]) -> Look {
        let mut rules = Css::default();
        rules.add(css);
        rules.look(&Element {
            name: tag.into(),
            attributes: attributes
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            nodes: Vec::new(),
        })
    }

    #[test]
    fn emphasis_comes_from_tags_classes_and_the_element_itself() {
        let css = r#"@charset "utf-8";
            /* p.a { font-weight: bold } */
            p, .plain { font-style: normal }
            .a { font-style: italic; font-weight: 700 !important }
            span.a { text-decoration: underline }
            @media print { .a { display: none } }
            div .a, .a:hover { display: none }"#;
        let paragraph = look(css, "p", &[("class", "x a")]);
        assert_eq!(paragraph.text.italic, Some(true));
        assert_eq!(paragraph.text.bold, Some(true));
        assert_eq!(paragraph.text.underline, None);
        assert_eq!(paragraph.text.hidden, None);

        let span = look(
            css,
            "span",
            &[("class", "a"), ("style", "font-weight: normal")],
        );
        assert_eq!(span.text.underline, Some(true));
        assert_eq!(span.text.bold, Some(false));
    }

    #[test]
    fn the_later_of_two_equal_rules_wins() {
        let css = ".a { font-weight: bold } .b { font-weight: normal }";
        assert_eq!(look(css, "p", &[("class", "b a")]).text.bold, Some(false));
        let again = format!("{css} .a {{ font-weight: bold }}");
        assert_eq!(look(&again, "p", &[("class", "a b")]).text.bold, Some(true));
        let last = format!("{again} .c {{ font-weight: normal }}");
        assert_eq!(look(&last, "p", &[("class", "c a")]).text.bold, Some(false));
    }

    #[test]
    fn a_stylesheet_that_ends_early_keeps_what_came_before() {
        for end in ["", ".b { font-style", "@media x { .a {", "/* .a {", "}}"] {
            let css = format!(".a {{ font-weight: bold }} {end}");
            assert_eq!(
                look(&css, "p", &[("class", "a")]).text.bold,
                Some(true),
                "{end}"
            );
        }
    }
}
