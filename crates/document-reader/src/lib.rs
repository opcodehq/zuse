//! Reads Word documents, spreadsheets and books into a model any client can
//! draw.
//!
//! [`Document::open`] takes a file's bytes. Text comes out as the blocks of
//! [`zuse_markdown`], which every client already draws; a spreadsheet comes
//! out as grids of cells with their formatting applied. Chapters, sheets and
//! images are read when they are asked for.
//!
//! Files are untrusted. Everything unpacked from the archive is counted
//! against a limit, links resolve inside the archive or stay plain addresses,
//! nothing outside the file is ever loaded, and a file that breaks the rules
//! is an [`Error`] rather than a panic.

mod blocks;
mod epub;
#[cfg(test)]
mod hostile_tests;
mod numerals;
mod package;
mod sheet;
mod style;
#[cfg(test)]
mod test_support;
mod text;
mod word;
mod xml;

pub use blocks::Section;
pub use sheet::{Align, Cell, Column, Row, Sheet, Workbook};
pub use text::{ContentsEntry, TextDocument};

use std::{io, sync::Arc};

/// Why a file can't be shown. The messages are written for its reader.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Holds what was wrong, for logs.
    #[error("This file is damaged, so it can't be previewed.")]
    Damaged(String),
    /// Needs a password, or a bookshop's own reader.
    #[error("This file is protected, so it can't be previewed.")]
    Protected,
    #[error("This file holds too much to preview.")]
    TooLarge,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    fn damaged(reason: impl ToString) -> Self {
        Self::Damaged(reason.to_string())
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::FileTooLarge => Self::TooLarge,
            _ => Self::damaged(error),
        }
    }
}

/// What kind of file this crate can read, told by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Word,
    Excel,
    Epub,
}

impl Format {
    pub fn of(path: &str) -> Option<Self> {
        let (_, extension) = path.rsplit_once('.')?;
        match extension.to_ascii_lowercase().as_str() {
            // The second of each pair can also hold macros, which never run.
            "docx" | "docm" => Some(Self::Word),
            "xlsx" | "xlsm" => Some(Self::Excel),
            "epub" => Some(Self::Epub),
            _ => None,
        }
    }
}

/// An open file. Cloning shares it.
#[derive(Clone)]
pub enum Document {
    Text(Arc<TextDocument>),
    Workbook(Arc<Workbook>),
}

impl Document {
    pub fn open(format: Format, bytes: Arc<Vec<u8>>) -> Result<Self> {
        let package = package::Package::open(bytes)?;
        Ok(match format {
            Format::Word => Self::Text(Arc::new(word::open(package)?)),
            Format::Epub => Self::Text(Arc::new(epub::open(package)?)),
            Format::Excel => Self::Workbook(Arc::new(Workbook::open(package)?)),
        })
    }

    /// How many chapters or sheets there are. Always at least one.
    pub fn page_count(&self) -> usize {
        match self {
            Self::Text(text) => text.section_count(),
            Self::Workbook(workbook) => workbook.sheet_names().count(),
        }
    }
}
