//! The ZIP archive all of these formats are stored in, read with limits.
//!
//! Sizes an archive declares are claims, so every read counts the bytes that
//! come out instead of trusting them.
use crate::{
    Error, Result,
    xml::{self, Element},
};
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Cursor, Read},
    sync::Arc,
};
use zip::{ZipArchive, read::ZipFile, result::ZipError};

const MAX_ENTRIES: usize = 10_000;
/// The most one part may hold once it is unpacked.
const MAX_PART_BYTES: u64 = 64 << 20;

/// The file's bytes, shared by every clone of its [`Package`].
#[derive(Clone)]
struct Bytes(Arc<Vec<u8>>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// An open archive. Cloning shares the bytes and the index.
#[derive(Clone)]
pub(crate) struct Package {
    archive: ZipArchive<Cursor<Bytes>>,
}

impl Package {
    pub fn open(bytes: Arc<Vec<u8>>) -> Result<Self> {
        if is_encrypted_office_file(&bytes) {
            return Err(Error::Protected);
        }
        let archive = ZipArchive::new(Cursor::new(Bytes(bytes)))
            .map_err(|error| Error::damaged(format!("not a ZIP archive: {error}")))?;
        if archive.len() > MAX_ENTRIES {
            return Err(Error::TooLarge);
        }
        Ok(Self { archive })
    }

    pub fn contains(&self, part: &str) -> bool {
        self.archive.index_for_name(part).is_some()
    }

    /// Everything in `part`.
    pub fn read(&self, part: &str) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.clone()
            .stream(part)?
            .read_to_end(&mut bytes)
            .map_err(Error::from)?;
        Ok(bytes)
    }

    /// `part`, unpacked as it is read. Reading past the limit fails.
    pub fn stream(&mut self, part: &str) -> Result<impl BufRead + '_> {
        let file = self.archive.by_name(part).map_err(|error| match error {
            ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => Error::Protected,
            error => Error::damaged(format!("{part}: {error}")),
        })?;
        Ok(BufReader::new(Limited {
            file,
            left: MAX_PART_BYTES,
        }))
    }

    /// A small XML part as a tree.
    pub fn xml(&self, part: &str) -> Result<Element> {
        xml::parse(&self.read(part)?)
    }

    /// Where an Office file's main part is: the one its root relationships
    /// name, whatever it is called.
    pub fn main_part(&self) -> Result<String> {
        self.relationships("")?
            .first("officeDocument")
            .map(str::to_owned)
            .ok_or_else(|| Error::damaged("no main part"))
    }

    /// What `part` refers to, from the `.rels` file kept beside it.
    pub fn relationships(&self, part: &str) -> Result<Relationships> {
        let (folder, name) = part.rsplit_once('/').unwrap_or(("", part));
        let rels = format!("{folder}/_rels/{name}.rels");
        let rels = rels.trim_start_matches('/');
        if !self.contains(rels) {
            return Ok(Relationships::default());
        }
        let root = self.xml(rels)?;
        let entries = root
            .elements()
            .filter_map(|entry| {
                let target = entry.attr("Target")?;
                let target = if entry.attr("TargetMode") == Some("External") {
                    Target::Outside(target.to_owned())
                } else {
                    Target::Part(resolve(part, target)?.0)
                };
                // The kind is a URL that differs between editions of the
                // standard, except for how it ends.
                let kind = entry.attr("Type")?.rsplit('/').next()?.to_owned();
                Some((entry.attr("Id")?.to_owned(), Relationship { kind, target }))
            })
            .collect();
        Ok(Relationships(entries))
    }
}

/// The part `reference` leads to from `part`, and the place named after `#`.
/// A leading slash starts at the archive's root; nothing leads outside it.
pub(crate) fn resolve(part: &str, reference: &str) -> Option<(String, Option<String>)> {
    match reference.strip_prefix('/') {
        Some(reference) => zuse_markdown::relative_target("", reference),
        None => zuse_markdown::relative_target(part, reference),
    }
}

/// Office files with a password are not ZIP archives but the older container
/// format, holding one encrypted stream under this name.
fn is_encrypted_office_file(bytes: &[u8]) -> bool {
    const CONTAINER: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    let name: Vec<u8> = "EncryptedPackage"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    bytes.starts_with(&CONTAINER) && bytes.windows(name.len()).any(|window| window == name)
}

struct Limited<'a> {
    file: ZipFile<'a, Cursor<Bytes>>,
    left: u64,
}

impl Read for Limited<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(buffer)?;
        self.left = self
            .left
            .checked_sub(read as u64)
            .ok_or_else(|| io::Error::from(io::ErrorKind::FileTooLarge))?;
        Ok(read)
    }
}

struct Relationship {
    kind: String,
    target: Target,
}

pub(crate) enum Target {
    Part(String),
    /// An address outside the file, which is never opened from here.
    Outside(String),
}

/// What one part refers to, by the ids it uses.
#[derive(Default)]
pub(crate) struct Relationships(HashMap<String, Relationship>);

impl Relationships {
    pub fn get(&self, id: &str) -> Option<&Target> {
        self.0.get(id).map(|relationship| &relationship.target)
    }

    /// The part `id` stands for, when it is inside the file.
    pub fn part(&self, id: &str) -> Option<&str> {
        match self.get(id)? {
            Target::Part(part) => Some(part),
            Target::Outside(_) => None,
        }
    }

    /// The part of this kind, for kinds a file has one of.
    pub fn first(&self, kind: &str) -> Option<&str> {
        self.0
            .values()
            .filter(|relationship| relationship.kind == kind)
            .find_map(|relationship| match &relationship.target {
                Target::Part(part) => Some(part.as_str()),
                Target::Outside(_) => None,
            })
    }

    pub fn kind(&self, id: &str) -> Option<&str> {
        self.0
            .get(id)
            .map(|relationship| relationship.kind.as_str())
    }
}
