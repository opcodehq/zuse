//! Files built in memory, small enough to read in the test that uses them.
use crate::{Document, Format, Result, Section, TextDocument};
use std::{
    io::{Cursor, Write},
    sync::Arc,
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
use zuse_markdown::{Block, InlineRun};

/// A file with these parts, which are stored as they are. Compressing them
/// would take longer than reading them.
pub(crate) fn archive(parts: &[(&str, impl AsRef<str>)]) -> Vec<u8> {
    pack(parts, CompressionMethod::Stored)
}

/// A file with these parts, as other programs write it.
pub(crate) fn compressed(parts: &[(&str, impl AsRef<str>)]) -> Vec<u8> {
    pack(parts, CompressionMethod::Deflated)
}

fn pack(parts: &[(&str, impl AsRef<str>)], method: CompressionMethod) -> Vec<u8> {
    let options = SimpleFileOptions::default().compression_method(method);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content.as_ref().as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

pub(crate) fn open(format: Format, parts: &[(&str, &str)]) -> Result<Document> {
    Document::open(format, Arc::new(archive(parts)))
}

pub(crate) fn open_text(format: Format, parts: &[(&str, &str)]) -> Arc<TextDocument> {
    match open(format, parts) {
        Ok(Document::Text(document)) => document,
        Ok(Document::Workbook(_)) => panic!("a workbook"),
        Err(error) => panic!("{error:?}"),
    }
}

/// `Relationships` for a `.rels` file, from ids, kinds and targets. Targets
/// with a scheme are outside the file.
pub(crate) fn rels(entries: &[(&str, &str, &str)]) -> String {
    let entries = entries.iter().map(|(id, kind, target)| {
        let mode = if target.contains(':') {
            r#" TargetMode="External""#
        } else {
            ""
        };
        format!(
            r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"{mode}/>"#
        )
    });
    format!(
        "<Relationships>{}</Relationships>",
        entries.collect::<String>()
    )
}

/// A section's blocks, written much like Markdown so that a test can compare
/// them at a glance.
pub(crate) fn outline(section: &Section) -> String {
    let blocks = section.tree.blocks.iter();
    lines(blocks.map(|top| &top.block)).join("\n")
}

fn lines<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<String> {
    let mut out = Vec::new();
    for block in blocks {
        match block {
            Block::Paragraph { runs } => out.push(line(runs)),
            Block::Heading { level, runs } => {
                out.push(format!("{} {}", "#".repeat(*level as usize), line(runs)));
            }
            Block::List { marker, items } => {
                for (index, item) in items.iter().enumerate() {
                    let marker = marker.label(index).unwrap_or_else(|| "-".into());
                    let mut lines = lines(item).into_iter();
                    out.push(format!("{marker} {}", lines.next().unwrap_or_default()));
                    out.extend(lines.map(|line| format!("  {line}")));
                }
            }
            Block::BlockQuote { children } => {
                out.extend(lines(children).into_iter().map(|line| format!("> {line}")));
            }
            Block::Table { header, rows, .. } => {
                let row = |cells: &Vec<Vec<InlineRun>>| {
                    let cells: Vec<String> = cells.iter().map(|cell| line(cell)).collect();
                    format!("|{}|", cells.join("|"))
                };
                if !header.is_empty() {
                    out.push(format!("{} header", row(header)));
                }
                out.extend(rows.iter().map(row));
            }
            Block::CodeBlock { code, .. } => out.push(format!("```{code}```")),
            Block::Rule => out.push("---".into()),
            other => out.push(format!("{other:?}")),
        }
    }
    out
}

/// `*bold*`, `/italic/`, `_underline_`, `~strikethrough~`, `` `code` ``,
/// `[link](target)` and `![alt](source, width x height)`.
fn line(runs: &[InlineRun]) -> String {
    let mut out = String::new();
    for run in runs {
        let style = &run.style;
        let mut text = run.text.replace('\n', "⏎");
        if let Some(image) = &style.image {
            let size = match (image.width, image.height) {
                (Some(width), Some(height)) => format!(", {width}x{height}"),
                _ => String::new(),
            };
            text = format!("![{}]({}{size})", image.alt, image.source);
        }
        for (set, mark) in [
            (style.bold, "*"),
            (style.italic, "/"),
            (style.underline, "_"),
            (style.strikethrough, "~"),
            (style.code, "`"),
        ] {
            if set {
                text = format!("{mark}{text}{mark}");
            }
        }
        let link = style
            .link
            .as_ref()
            .or(style.image.as_ref().and_then(|image| image.link.as_ref()));
        if let Some(link) = link {
            text = format!("[{text}]({link})");
        }
        out.push_str(&text);
    }
    out
}
