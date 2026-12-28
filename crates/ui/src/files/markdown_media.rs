//! Collect workspace images and diagrams referenced by Markdown.
use crate::markdown::parser::{Block, BlockTree, InlineRun};
use std::collections::HashSet;

/// Every image in the tree once, in reading order.
pub(super) fn image_sources(tree: &BlockTree) -> Vec<String> {
    let mut seen = HashSet::new();
    let blocks = tree.blocks.iter();
    blocks
        .flat_map(|top| block_images(&top.block))
        .filter(|source| seen.insert(source.clone()))
        .collect()
}

pub(super) fn block_images(b: &Block) -> Vec<String> {
    fn runs(runs: &[InlineRun], out: &mut Vec<String>) {
        for run in runs {
            if let Some(image) = &run.style.image {
                // A `<picture>`'s dark variant loads alongside its default.
                out.extend(
                    std::iter::once(&image.source)
                        .chain(&image.dark_source)
                        .cloned(),
                );
            }
        }
    }
    fn block(b: &Block, out: &mut Vec<String>) {
        match b {
            Block::Paragraph { runs: r } | Block::Heading { runs: r, .. } => runs(r, out),
            Block::BlockQuote { children } | Block::Callout { children, .. } => {
                children.iter().for_each(|b| block(b, out))
            }
            Block::Details {
                summary, children, ..
            } => {
                runs(summary, out);
                children.iter().for_each(|b| block(b, out))
            }
            Block::List { items, .. } => items.iter().flatten().for_each(|b| block(b, out)),
            Block::Table { header, rows, .. } => header
                .iter()
                .chain(rows.iter().flatten())
                .for_each(|r| runs(r, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    block(b, &mut out);
    out
}

pub(super) fn diagram_sources(tree: &BlockTree) -> Vec<String> {
    fn visit(block: &Block, out: &mut Vec<String>) {
        match block {
            Block::CodeBlock { language, code }
                if language
                    .as_deref()
                    .is_some_and(|l| l.eq_ignore_ascii_case("mermaid")) =>
            {
                if !out.contains(code) {
                    out.push(code.clone());
                }
            }
            Block::BlockQuote { children }
            | Block::Callout { children, .. }
            | Block::Details { children, .. } => children.iter().for_each(|b| visit(b, out)),
            Block::List { items, .. } => items.iter().flatten().for_each(|b| visit(b, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for top in &tree.blocks {
        visit(&top.block, &mut out);
    }
    out
}
