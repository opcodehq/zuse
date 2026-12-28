//! Books: which chapters there are, in which order, and what they are
//! called. [`chapter`] reads the chapters themselves.
mod chapter;
mod css;
#[cfg(test)]
mod tests;

pub(crate) use chapter::read_section;

use crate::{
    Error, Result,
    package::{Package, resolve},
    text::{ContentsEntry, TextDocument},
    xml::{self, Element},
};
use std::collections::HashMap;

/// Far more chapters and headings than a real book has.
const MAX_CHAPTERS: usize = 5_000;
const MAX_CONTENTS: usize = 5_000;

/// Ways of scrambling embedded fonts, which leave the text readable.
const FONT_SCRAMBLING: [&str; 2] = [
    "http://www.idpf.org/2008/embedding",
    "http://ns.adobe.com/pdf/enc#RC",
];

struct ManifestItem {
    part: String,
    kind: String,
    is_contents: bool,
}

pub(crate) fn open(package: Package) -> Result<TextDocument> {
    let container = package.xml("META-INF/container.xml")?;
    let book_part = container
        .find("rootfile")
        .and_then(|file| file.attr("full-path"))
        .and_then(|path| resolve("", path))
        .map(|(part, _)| part)
        .ok_or_else(|| Error::damaged("the container names no book"))?;
    let book = package.xml(&book_part)?;
    let items = manifest(&book, &book_part);
    let spine = book
        .child("spine")
        .ok_or_else(|| Error::damaged("the book has no reading order"))?;

    let mut chapters = Vec::new();
    for entry in spine.elements() {
        // An entry whose file is missing is left out, as readers do.
        if let Some(item) = entry.attr("idref").and_then(|id| items.get(id))
            && package.contains(&item.part)
            && !chapters.contains(&item.part)
            && chapters.len() < MAX_CHAPTERS
        {
            chapters.push(item.part.clone());
        }
    }
    if chapters.is_empty() {
        return Err(Error::damaged("the book has no chapters"));
    }
    if is_protected(&package, &chapters)? {
        return Err(Error::Protected);
    }

    let contents = contents(&package, spine, &items, &chapters);
    Ok(TextDocument::book(package, chapters, contents))
}

fn manifest(book: &Element, book_part: &str) -> HashMap<String, ManifestItem> {
    book.child("manifest")
        .into_iter()
        .flat_map(Element::elements)
        .filter_map(|item| {
            Some((
                item.attr("id")?.to_owned(),
                ManifestItem {
                    part: resolve(book_part, item.attr("href")?)?.0,
                    kind: item.attr("media-type").unwrap_or_default().to_owned(),
                    is_contents: item
                        .attr("properties")
                        .is_some_and(|all| all.split_whitespace().any(|one| one == "nav")),
                },
            ))
        })
        .collect()
}

/// Books sold with copy protection keep their chapters encrypted.
fn is_protected(package: &Package, chapters: &[String]) -> Result<bool> {
    const ENCRYPTION: &str = "META-INF/encryption.xml";
    if !package.contains(ENCRYPTION) {
        return Ok(false);
    }
    Ok(package.xml(ENCRYPTION)?.elements().any(|entry| {
        let method = entry
            .find("EncryptionMethod")
            .and_then(|method| method.attr("Algorithm"));
        !method.is_some_and(|method| FONT_SCRAMBLING.contains(&method))
            && entry
                .find("CipherReference")
                .and_then(|reference| resolve("", reference.attr("URI")?))
                .is_some_and(|(part, _)| chapters.contains(&part))
    }))
}

/// The table of contents: a page of nested lists in current books, a file
/// of its own in older ones. A book whose contents can't be read still
/// opens, and its chapters are numbered instead.
fn contents(
    package: &Package,
    spine: &Element,
    items: &HashMap<String, ManifestItem>,
    chapters: &[String],
) -> Vec<ContentsEntry> {
    let sections = chapters
        .iter()
        .enumerate()
        .map(|(index, part)| (part.as_str(), index))
        .collect();
    let mut reader = Contents {
        sections,
        part: "",
        entries: Vec::new(),
    };
    if let Some(page) = items.values().find(|item| item.is_contents)
        && let Ok(bytes) = package.read(&page.part)
        && let Ok(tree) = xml::parse_page(&bytes)
    {
        reader.part = &page.part;
        if let Some(list) = navigation(&tree).and_then(|navigation| navigation.child("ol")) {
            reader.list(list, 0);
        }
    }
    if reader.entries.is_empty()
        && let Some(file) = spine.attr("toc").and_then(|id| items.get(id)).or_else(|| {
            items
                .values()
                .find(|item| item.kind == "application/x-dtbncx+xml")
        })
        && let Ok(root) = package.xml(&file.part)
        && let Some(map) = root.child("navMap")
    {
        reader.part = &file.part;
        reader.points(map, 0);
    }
    if reader.entries.is_empty() {
        return (0..chapters.len())
            .map(|section| ContentsEntry {
                title: format!("Chapter {}", section + 1),
                depth: 0,
                section,
                anchor: None,
            })
            .collect();
    }
    reader.entries
}

/// The page can also list its landmarks and printed pages.
fn navigation(page: &Element) -> Option<&Element> {
    fn collect<'a>(element: &'a Element, out: &mut Vec<&'a Element>) {
        for child in element.elements() {
            if child.name == "nav" {
                out.push(child);
            } else {
                collect(child, out);
            }
        }
    }
    let mut all = Vec::new();
    collect(page, &mut all);
    all.iter()
        .find(|nav| nav.attr("type") == Some("toc"))
        .or(all.first())
        .copied()
}

struct Contents<'a> {
    sections: HashMap<&'a str, usize>,
    /// The file being read, which its links start from.
    part: &'a str,
    entries: Vec<ContentsEntry>,
}

impl Contents<'_> {
    fn list(&mut self, list: &Element, depth: usize) {
        for item in list.elements().filter(|element| element.name == "li") {
            let link = item.child("a");
            let title = link.or_else(|| item.child("span")).map(Element::text);
            let target = link.and_then(|link| link.attr("href"));
            let nested = item.child("ol");
            self.entry(title, target, depth, |reader| {
                if let Some(nested) = nested {
                    reader.list(nested, depth + 1);
                }
            });
        }
    }

    fn points(&mut self, parent: &Element, depth: usize) {
        for point in parent
            .elements()
            .filter(|element| element.name == "navPoint")
        {
            let title = point.child("navLabel").map(Element::text);
            let target = point
                .child("content")
                .and_then(|content| content.attr("src"));
            self.entry(title, target, depth, |reader| {
                reader.points(point, depth + 1);
            });
        }
    }

    /// Adds an entry and then the ones below it. An entry that leads nowhere
    /// itself, like the name of a part, leads to the first of those.
    fn entry(
        &mut self,
        title: Option<String>,
        target: Option<&str>,
        depth: usize,
        below: impl FnOnce(&mut Self),
    ) {
        if self.entries.len() >= MAX_CONTENTS {
            return;
        }
        let title = title
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let place = target
            .and_then(|target| resolve(self.part, target))
            .and_then(|(part, anchor)| Some((*self.sections.get(part.as_str())?, anchor)));
        let index = self.entries.len();
        below(self);
        let place = place.or_else(|| {
            let first = self.entries.get(index)?;
            Some((first.section, first.anchor.clone()))
        });
        if let Some((section, anchor)) = place
            && !title.is_empty()
        {
            self.entries.insert(
                index,
                ContentsEntry {
                    title,
                    depth,
                    section,
                    anchor,
                },
            );
        }
    }
}
