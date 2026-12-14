//! Read-only PPTX preview. Resolve slide order and embedded pictures from the
//! package itself. Never follow external relationships or execute deck content.
use super::{escape, mime};
use base64::{Engine, engine::general_purpose::STANDARD};
use roxmltree::{Document, Node};
use std::{
    collections::HashMap,
    io::{Read, Seek},
    path::Path,
};
use zip::ZipArchive;

struct Deck<R> {
    archive: ZipArchive<R>,
    remaining: usize,
}

impl<R: Read + Seek> Deck<R> {
    fn part(&mut self, name: &str, limit: usize) -> Option<Vec<u8>> {
        let file = self.archive.by_name(name).ok()?;
        let limit = limit.min(self.remaining);
        if file.size() > limit as u64 {
            return None;
        }
        let mut bytes = Vec::new();
        let result = file.take(limit as u64 + 1).read_to_end(&mut bytes);
        self.remaining = self.remaining.saturating_sub(bytes.len());
        result.ok()?;
        (bytes.len() <= limit).then_some(bytes)
    }

    fn xml(&mut self, path: &str) -> Option<String> {
        String::from_utf8(self.part(path, 2 << 20)?).ok()
    }

    fn relationships(&mut self, path: &str) -> HashMap<String, String> {
        let xml = self.xml(path).unwrap_or_default();
        let Some(doc) = parse(&xml) else {
            return HashMap::new();
        };
        doc.root_element()
            .children()
            .filter(|n| {
                n.has_tag_name("Relationship") && n.attribute("TargetMode") != Some("External")
            })
            .filter_map(|n| {
                Some((
                    n.attribute("Id")?.to_owned(),
                    n.attribute("Target")?.to_owned(),
                ))
            })
            .collect()
    }

    fn slides(&mut self) -> Option<String> {
        let xml = self.xml("ppt/presentation.xml")?;
        let doc = parse(&xml)?;
        let size = find(doc.root_element(), "sldSz")?;
        let width = points(size, "cx")?.clamp(72., 4096.);
        let height = points(size, "cy")?.clamp(72., 4096.);
        let rels = self.relationships("ppt/_rels/presentation.xml.rels");
        let mut pages = String::new();
        for (index, id) in doc
            .descendants()
            .filter(|n| n.has_tag_name("sldId"))
            .enumerate()
        {
            pages.push_str(&format!(
                "<section hidden style='width:{width}px;height:{height}px'>"
            ));
            if index >= 300 || pages.len() > 24 << 20 || self.remaining == 0 {
                pages.push_str("<article>Preview limit reached. Open the original to see all slides.</article></section>");
                break;
            }
            let page = id
                .attributes()
                .find(|a| a.name() == "id" && a.namespace().is_some())
                .and_then(|attr| rels.get(attr.value()))
                .and_then(|target| self.slide(target));
            pages.push_str(page.as_deref().unwrap_or(
                "<article>This slide can’t be displayed. Open the original to view it.</article>",
            ));
            pages.push_str("</section>");
        }
        (!pages.is_empty()).then_some(pages)
    }

    fn slide(&mut self, target: &str) -> Option<String> {
        let target = target.strip_prefix("/ppt/").unwrap_or(target);
        let name = target.strip_prefix("slides/")?;
        let xml = self.xml(&format!("ppt/{target}"))?;
        let doc = parse(&xml)?;
        let rels = self.relationships(&format!("ppt/slides/_rels/{name}.rels"));
        let mut html = String::new();
        for shape in find(doc.root_element(), "spTree")?
            .descendants()
            .filter(|n| {
                n.has_tag_name("sp") || n.has_tag_name("pic") || n.has_tag_name("graphicFrame")
            })
        {
            if html.len() > 12 << 20 {
                break;
            }
            let position = geometry(shape).unwrap_or_default();
            if shape.has_tag_name("pic") {
                let Some(path) = find(shape, "blip")
                    .and_then(|n| n.attributes().find(|a| a.name() == "embed"))
                    .and_then(|a| rels.get(a.value()))
                else {
                    continue;
                };
                let path = path
                    .strip_prefix("../")
                    .or_else(|| path.strip_prefix("/ppt/"))
                    .unwrap_or("");
                let kind = mime(Path::new(path));
                if path.starts_with("media/")
                    && matches!(
                        kind,
                        "image/jpeg" | "image/png" | "image/gif" | "image/webp"
                    )
                    && let Some(bytes) = self.part(&format!("ppt/{path}"), 8 << 20)
                {
                    html.push_str(&format!(
                        "<img alt='' style='{position}' src='data:{kind};base64,{}'>",
                        STANDARD.encode(bytes)
                    ));
                }
                continue;
            }
            let class = match find(shape, "ph").and_then(|n| n.attribute("type")) {
                Some(kind @ ("title" | "ctrTitle" | "subTitle")) => kind,
                _ => "body",
            };
            let fill = shape
                .children()
                .find(|n| n.has_tag_name("spPr"))
                .map(|n| color(n, "background"))
                .unwrap_or_default();
            let mut text = String::new();
            for p in shape.descendants().filter(|n| n.has_tag_name("p")) {
                text.push_str("<p>");
                for run in p.children() {
                    if run.has_tag_name("br") {
                        text.push_str("<br>");
                        continue;
                    }
                    let Some(value) = find(run, "t").and_then(|n| n.text()) else {
                        continue;
                    };
                    let mut style = String::new();
                    if let Some(props) = find(run, "rPr") {
                        style = color(props, "color");
                        if let Some(size) =
                            props.attribute("sz").and_then(|s| s.parse::<u16>().ok())
                        {
                            style.push_str(&format!("font-size:{}px;", size as f32 / 100.));
                        }
                        if props.attribute("b") == Some("1") {
                            style.push_str("font-weight:bold;");
                        }
                        if props.attribute("i") == Some("1") {
                            style.push_str("font-style:italic;");
                        }
                    }
                    text.push_str(&format!("<span style='{style}'>{}</span>", escape(value)));
                }
                text.push_str("</p>");
            }
            if !fill.is_empty() || text.contains("<span") {
                html.push_str(&format!(
                    "<div class='{class}' style='{position}{fill}'>{text}</div>"
                ));
            }
        }
        (!html.is_empty()).then_some(html)
    }
}

/// Deeper than any real slide nests its groups.
const MAX_DEPTH: usize = 128;

/// Parse a part, refusing deep nesting first: the parser recurses once per
/// element, and running out of stack would take the whole app down.
fn parse(xml: &str) -> Option<Document<'_>> {
    let mut depth = 0usize;
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        let skip_past = |end: &str| rest.find(end).map(|at| at + end.len());
        let end = if rest.starts_with("<!--") {
            skip_past("-->")?
        } else if rest.starts_with("<![CDATA[") {
            skip_past("]]>")?
        } else if rest.starts_with("<?") {
            skip_past("?>")?
        } else if rest.starts_with("</") {
            depth = depth.saturating_sub(1);
            skip_past(">")?
        } else {
            // An attribute may contain `>`.
            let mut quote = None;
            let close = rest.bytes().position(|byte| {
                match quote {
                    Some(open) if byte == open => quote = None,
                    None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
                    _ => {}
                }
                quote.is_none() && byte == b'>'
            })?;
            if rest.as_bytes()[close - 1] != b'/' {
                depth += 1;
                if depth > MAX_DEPTH {
                    return None;
                }
            }
            close + 1
        };
        rest = &rest[end..];
    }
    Document::parse(xml).ok()
}

fn find<'a, 'b>(parent: Node<'a, 'b>, tag: &str) -> Option<Node<'a, 'b>> {
    parent.descendants().find(|n| n.has_tag_name(tag))
}
fn color(node: Node<'_, '_>, property: &str) -> String {
    node.children()
        .find(|n| n.has_tag_name("solidFill"))
        .and_then(|fill| find(fill, "srgbClr"))
        .and_then(|n| n.attribute("val"))
        .filter(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .map(|s| format!("{property}:#{s};"))
        .unwrap_or_default()
}
fn points(node: Node<'_, '_>, attr: &str) -> Option<f32> {
    Some(node.attribute(attr)?.parse::<i32>().ok()? as f32 / 12700.)
}
fn geometry(shape: Node<'_, '_>) -> Option<String> {
    let transform = find(shape, "xfrm")?;
    let off = find(transform, "off")?;
    let ext = find(transform, "ext")?;
    Some(format!(
        "inset:{}px auto auto {}px;width:{}px;height:{}px;",
        points(off, "y")?,
        points(off, "x")?,
        points(ext, "cx")?,
        points(ext, "cy")?
    ))
}

pub(super) fn render(file: impl Read + Seek) -> String {
    let slides = ZipArchive::new(file).ok().and_then(|archive| {
        Deck {
            archive,
            remaining: 32 << 20,
        }
        .slides()
    });
    include_str!("presentation.html").replace(
        "<!--slides-->",
        slides.as_deref().unwrap_or(
            "<article>Couldn’t read this presentation. Open the original in PowerPoint.</article>",
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    #[test]
    fn follows_slide_order_and_escapes_text() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, xml) in [
            (
                "ppt/presentation.xml",
                "<presentation xmlns:r='urn:rel'><sldId id='12' r:id='b'/><sldId id='15' r:id='a'/><sldSz cx='9144000' cy='6858000'/></presentation>",
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                "<Relationships><Relationship Id='a' Target='slides/slide1.xml'/><Relationship Id='b' Target='slides/slide2.xml'/></Relationships>",
            ),
            (
                "ppt/slides/slide1.xml",
                "<spTree><sp><p><r><t>Last slide</t></r></p></sp></spTree>",
            ),
            (
                "ppt/slides/slide2.xml",
                "<spTree><sp><p><r><t>&lt;unsafe&gt;</t></r></p></sp></spTree>",
            ),
        ] {
            zip.start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        let html = render(zip.finish().unwrap());
        assert!(html.find("&lt;unsafe&gt;").unwrap() < html.find("Last slide").unwrap());
        assert_eq!(html.matches("<section hidden").count(), 2);
    }

    #[test]
    fn deep_nesting_is_refused_before_it_can_exhaust_the_stack() {
        let nested = |inner: &str, count: usize| {
            format!("<a>{}{}</a>", inner.repeat(count), "</b>".repeat(count))
        };
        assert!(parse(&nested("<b>", MAX_DEPTH - 1)).is_some());
        assert!(parse(&nested("<b>", 100_000)).is_none());
        // Markup that only looks like a closing tag must not lower the count.
        assert!(parse(&nested("<b><!--</b>-->", 100_000)).is_none());
        assert!(parse(&nested("<b><![CDATA[</b>]]>", 100_000)).is_none());
        assert!(parse(&nested("<b x='/>'>", 100_000)).is_none());
        // Long documents are fine as long as they are shallow.
        let flat = format!("<a>{}</a>", "<b x='>'/><c></c><!-- <d> -->".repeat(1000));
        assert!(parse(&flat).is_some());
    }
}
