//! Documents read from top to bottom, whole or a chapter at a time.
use crate::{Result, blocks::Section, epub, package::Package, word};

/// A Word document or a book. A book has one section for each chapter; a
/// Word document is a single section.
pub struct TextDocument {
    package: Package,
    read: fn(&Package, &str) -> Result<Section>,
    /// The parts the sections come from, in reading order.
    parts: Vec<String>,
    contents: Vec<ContentsEntry>,
}

/// One line of a book's table of contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentsEntry {
    pub title: String,
    /// How far it is indented: 0 for a chapter, 1 for a part of one.
    pub depth: usize,
    pub section: usize,
    /// The place in the section it starts at, when that isn't the top.
    pub anchor: Option<String>,
}

impl TextDocument {
    pub(crate) fn word(package: Package, part: String) -> Self {
        Self {
            package,
            read: word::read_section,
            parts: vec![part],
            contents: Vec::new(),
        }
    }

    pub(crate) fn book(package: Package, parts: Vec<String>, contents: Vec<ContentsEntry>) -> Self {
        Self {
            package,
            read: epub::read_section,
            parts,
            contents,
        }
    }

    /// Always at least one.
    pub fn section_count(&self) -> usize {
        self.parts.len()
    }

    pub fn section(&self, index: usize) -> Result<Section> {
        (self.read)(&self.package, &self.parts[index])
    }

    /// The section a link between chapters leads to. Such a link is written
    /// as the chapter's path in the archive.
    pub fn section_at(&self, path: &str) -> Option<usize> {
        self.parts.iter().position(|part| part == path)
    }

    /// A book's table of contents; empty for a Word document.
    pub fn contents(&self) -> &[ContentsEntry] {
        &self.contents
    }

    /// The bytes of an image, named as the section's blocks name it.
    pub fn image(&self, source: &str) -> Result<Vec<u8>> {
        self.package.read(source)
    }
}

/// A link to a place in the document itself: a part, a name in it, or both.
/// Without a part it stays in the one it is written in.
pub(crate) fn inside_link(part: &str, place: Option<&str>) -> String {
    let escaped = |text: &str| text.replace('%', "%25").replace('#', "%23");
    match place {
        Some(place) => format!("{}#{}", escaped(part), escaped(place)),
        None => escaped(part),
    }
}

/// An address a document links to, when it is one a reader may open. Other
/// schemes, and paths to files the document was once next to, lead nowhere.
pub(crate) fn outside_link(address: &str) -> Option<String> {
    let address = address.trim();
    let (scheme, _) = address.split_once(':')?;
    ["http", "https", "mailto"]
        .iter()
        .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
        .then(|| address.to_owned())
}
