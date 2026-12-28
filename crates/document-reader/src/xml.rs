//! XML as small trees, read one piece of a part at a time.
//!
//! Names lose their prefixes, since files pick their own. Entities a file
//! declares are never expanded, and depth and size are limited, so a file
//! cannot make reading it cost more than its own length.
use crate::{Error, Result};
use quick_xml::{Reader, XmlVersion, escape::resolve_html5_entity, events::Event};
use std::io::BufRead;

/// How deep elements may nest. Real files stay far below it, and the code
/// that walks a tree relies on it to recurse safely.
pub(crate) const MAX_DEPTH: usize = 128;
/// The most elements and attributes one tree may hold.
pub(crate) const MAX_TREE_SIZE: usize = 500_000;
/// The most attributes kept of one element.
const MAX_ATTRIBUTES: usize = 200;

/// Elements of a page that have no content, even where nothing closes them.
const EMPTY_ELEMENTS: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

#[derive(Debug, Default)]
pub(crate) struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub nodes: Vec<Node>,
}

#[derive(Debug)]
pub(crate) enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Whether an attribute that is a yes or a no says yes.
    pub fn flag(&self, name: &str) -> bool {
        matches!(self.attr(name), Some("1" | "true" | "on"))
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.nodes.iter().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        })
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|element| element.name == name)
    }

    /// The first element with this name anywhere below, in document order.
    pub fn find(&self, name: &str) -> Option<&Element> {
        self.elements().find_map(|element| {
            if element.name == name {
                Some(element)
            } else {
                element.find(name)
            }
        })
    }

    /// All the text below.
    pub fn text(&self) -> String {
        fn collect(element: &Element, out: &mut String) {
            for node in &element.nodes {
                match node {
                    Node::Element(element) => collect(element, out),
                    Node::Text(text) => out.push_str(text),
                }
            }
        }
        let mut out = String::new();
        collect(self, &mut out);
        out
    }

    fn push_text(&mut self, text: &str) {
        match self.nodes.last_mut() {
            Some(Node::Text(last)) => last.push_str(text),
            _ => self.nodes.push(Node::Text(text.to_owned())),
        }
    }

    /// What this element adds to the size of a tree.
    fn size(&self) -> usize {
        1 + self.attributes.len()
    }
}

/// A whole part as one tree.
pub(crate) fn parse(bytes: &[u8]) -> Result<Element> {
    let mut stream = XmlStream::new(bytes);
    let root = stream
        .next_tag()?
        .ok_or_else(|| Error::damaged("no root element"))?;
    stream.read(root)
}

/// A page of a book, inside an element without a name.
///
/// Pages are meant to be proper XML, but many are written as loosely as web
/// pages. Mistakes are repaired here instead of refused: an element ends
/// where its parent does, and an end tag that closes nothing is skipped. An
/// element that is nested too deeply gives its content to its parent.
pub(crate) fn parse_page(bytes: &[u8]) -> Result<Element> {
    let mut stream = XmlStream::new(bytes);
    let config = stream.reader.config_mut();
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    config.allow_dangling_amp = true;

    let mut open = vec![Element::default()];
    let mut size = 0;
    // A mistake that can't be repaired ends the page.
    while let Ok(piece) = stream.piece() {
        let depth = open.len();
        let innermost = open.last_mut().expect("the page itself stays open");
        match piece {
            Piece::Text(text) => innermost.push_text(&text),
            Piece::Open(tag) => {
                size += tag.size();
                if size > MAX_TREE_SIZE {
                    return Err(Error::TooLarge);
                }
                if depth == MAX_DEPTH || EMPTY_ELEMENTS.contains(&tag.name.as_str()) {
                    innermost.nodes.push(Node::Element(tag));
                } else {
                    open.push(tag);
                }
            }
            Piece::Close(name) => {
                let closed = open
                    .iter()
                    .skip(1)
                    .rposition(|element| element.name == name);
                if let Some(index) = closed {
                    close(&mut open, index + 1);
                }
            }
            Piece::End => break,
        }
    }
    close(&mut open, 1);
    Ok(open.pop().expect("the page itself stays open"))
}

/// Closes elements until `count` are left open.
fn close(open: &mut Vec<Element>, count: usize) {
    while open.len() > count
        && let Some(done) = open.pop()
        && let Some(parent) = open.last_mut()
    {
        parent.nodes.push(Node::Element(done));
    }
}

/// Walks a part without holding all of it, so a long one costs no more
/// memory than its largest paragraph or row.
pub(crate) struct XmlStream<R> {
    reader: Reader<R>,
    buffer: Vec<u8>,
}

enum Piece {
    /// A tag with its attributes.
    Open(Element),
    Close(String),
    Text(String),
    End,
}

impl<R: BufRead> XmlStream<R> {
    pub fn new(source: R) -> Self {
        let mut reader = Reader::from_reader(source);
        // One shape for `<a/>` and `<a></a>`.
        reader.config_mut().expand_empty_elements = true;
        Self {
            reader,
            buffer: Vec::new(),
        }
    }

    /// The next opening tag, going into every element that [`Self::read`]
    /// did not take. It has attributes but no content yet.
    pub fn next_tag(&mut self) -> Result<Option<Element>> {
        loop {
            match self.piece()? {
                Piece::Open(tag) => return Ok(Some(tag)),
                Piece::Close(_) | Piece::Text(_) => {}
                Piece::End => return Ok(None),
            }
        }
    }

    /// Everything inside `tag`, which [`Self::next_tag`] just returned.
    pub fn read(&mut self, tag: Element) -> Result<Element> {
        let mut size = tag.size();
        let mut open = vec![tag];
        loop {
            let depth = open.len();
            let innermost = open.last_mut().expect("the outermost tag is still open");
            match self.piece()? {
                Piece::Text(text) => innermost.push_text(&text),
                Piece::Open(child) => {
                    size += child.size();
                    if depth == MAX_DEPTH {
                        return Err(Error::damaged("elements nest too deeply"));
                    }
                    if size > MAX_TREE_SIZE {
                        return Err(Error::TooLarge);
                    }
                    open.push(child);
                }
                Piece::Close(_) if depth == 1 => return Ok(open.remove(0)),
                Piece::Close(_) => close(&mut open, depth - 1),
                Piece::End => return Err(Error::damaged("the part ends early")),
            }
        }
    }

    fn piece(&mut self) -> Result<Piece> {
        loop {
            self.buffer.clear();
            return Ok(match self.reader.read_event_into(&mut self.buffer)? {
                Event::Start(tag) => {
                    let mut element = Element {
                        name: text(tag.local_name().as_ref()),
                        ..Element::default()
                    };
                    // Checking for repeated names would compare each with all
                    // the others.
                    let mut attributes = tag.html_attributes();
                    let attributes = attributes.with_checks(false).flatten();
                    for attribute in attributes.take(MAX_ATTRIBUTES) {
                        let value = attribute
                            .normalized_value(XmlVersion::Implicit1_0)
                            .map_or_else(|_| text(&attribute.value), |value| value.into_owned());
                        element
                            .attributes
                            .push((text(attribute.key.local_name().as_ref()), value));
                    }
                    Piece::Open(element)
                }
                Event::End(tag) => Piece::Close(text(tag.local_name().as_ref())),
                Event::Text(content) => Piece::Text(text(&content)),
                Event::CData(content) => Piece::Text(text(&content)),
                Event::GeneralRef(reference) => {
                    let name = text(&reference);
                    Piece::Text(match reference.resolve_char_ref() {
                        Ok(Some(character)) => character.into(),
                        // An entity the file declared itself stays as written.
                        _ => resolve_html5_entity(&name)
                            .map_or_else(|| format!("&{name};"), str::to_owned),
                    })
                }
                Event::Eof => Piece::End,
                _ => continue,
            });
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl From<quick_xml::Error> for Error {
    fn from(error: quick_xml::Error) -> Self {
        match error {
            quick_xml::Error::Io(error) => match std::sync::Arc::try_unwrap(error) {
                Ok(error) => error.into(),
                Err(error) => Self::damaged(error),
            },
            error => Self::damaged(error),
        }
    }
}
