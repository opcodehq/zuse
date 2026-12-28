//! Building a section out of what the readers find.
//!
//! The formats differ in how they describe a document but not in what comes
//! out: a sequence of blocks, with lists nested, tables squared up and no
//! block so large that a client can't draw it in one go.
use std::{collections::HashMap, iter::Peekable, mem, sync::Arc};
use zuse_markdown::{
    Block, BlockTree, InlineRun, InlineStyle, ListMarker, TopBlock, parser::InlineImage,
};

/// A block weighs its text in bytes and this much for each run in it, which
/// follows both the memory it takes and the work of drawing it.
const RUN_WEIGHT: usize = 256;
/// Clients draw the blocks they show one at a time, each of them whole.
const MAX_BLOCK_WEIGHT: usize = 512 << 10;
/// Far past any real chapter, with nearly 200,000 runs.
const MAX_SECTION_WEIGHT: usize = 48 << 20;
/// The longest paragraph, row of a table or code block. The rest is cut with
/// an ellipsis.
const MAX_PARAGRAPH_TEXT: usize = 64 << 10;
const MAX_PARAGRAPH_RUNS: usize = 2_000;
/// Longer lists and tables become several blocks.
const MAX_LIST_ITEMS: usize = 50;
const MAX_NESTED_ITEMS: usize = 200;
const MAX_TABLE_ROWS: usize = 100;
/// More than Word allows, and a bound on what a book can ask for.
pub(crate) const MAX_TABLE_COLUMNS: usize = 100;
/// How deep lists and quotes are kept inside one another.
const MAX_LEVEL: usize = 8;

/// One chapter of a book, or all of a Word document.
#[derive(Debug, Default)]
pub struct Section {
    pub tree: BlockTree,
    /// The block each named place starts at, for links written `#name`.
    pub anchors: HashMap<String, usize>,
    /// The end is missing because the section is too long to draw.
    pub truncated: bool,
}

#[derive(Default)]
pub(crate) struct SectionBuilder {
    section: Section,
    weight: usize,
}

impl SectionBuilder {
    pub fn is_empty(&self) -> bool {
        self.section.tree.blocks.is_empty()
    }

    pub fn truncate(&mut self) {
        self.section.truncated = true;
    }

    /// Moves what `flow` has finished into the section. False once the
    /// section is full and nothing more will fit.
    pub fn take(&mut self, flow: &mut Flow) -> bool {
        for placed in flow.placed.drain(..) {
            self.weight += weight(&placed.block);
            if self.weight > MAX_SECTION_WEIGHT {
                self.truncate();
                return false;
            }
            let index = self.section.tree.blocks.len();
            for name in placed.names {
                self.section.anchors.entry(name).or_insert(index);
            }
            self.section.tree.blocks.push(Arc::new(TopBlock {
                range: 0..0,
                block: placed.block,
                centered: placed.centered,
            }));
        }
        true
    }

    pub fn finish(mut self, mut flow: Flow) -> Section {
        flow.end_list();
        if !self.section.truncated {
            self.take(&mut flow);
        }
        // A place named after the last block is the end of that block.
        if let Some(last) = self.section.tree.blocks.len().checked_sub(1) {
            for name in flow.names {
                self.section.anchors.entry(name).or_insert(last);
            }
        }
        self.section
    }
}

fn weight(block: &Block) -> usize {
    match block {
        Block::Paragraph { runs } | Block::Heading { runs, .. } => weight_of_runs(runs),
        Block::Table { header, rows, .. } => {
            weight_of_row(header) + rows.iter().map(|row| weight_of_row(row)).sum::<usize>()
        }
        Block::CodeBlock { code, .. } => RUN_WEIGHT + code.len(),
        Block::List { items, .. } => items.iter().flatten().map(weight).sum(),
        Block::BlockQuote { children }
        | Block::Callout { children, .. }
        | Block::Details { children, .. } => children.iter().map(weight).sum(),
        Block::Math { .. } | Block::Rule => RUN_WEIGHT,
    }
}

fn weight_of_row(cells: &[Vec<InlineRun>]) -> usize {
    cells.iter().map(|cell| weight_of_runs(cell)).sum()
}

fn weight_of_runs(runs: &[InlineRun]) -> usize {
    RUN_WEIGHT * (runs.len() + 1) + runs.iter().map(|run| run.text.len()).sum::<usize>()
}

/// How many lists and quotes are inside one another in `blocks`.
fn levels(blocks: &[Block]) -> usize {
    let deepest = blocks.iter().map(|block| match block {
        Block::List { items, .. } => 1 + items.iter().map(|item| levels(item)).max().unwrap_or(0),
        Block::BlockQuote { children } => 1 + levels(children),
        _ => 0,
    });
    deepest.max().unwrap_or(0)
}

/// A block, with the names of the places that start at it.
struct Placed {
    block: Block,
    centered: bool,
    names: Vec<String>,
}

/// An entry of a list, before the list is put together.
struct ListItem {
    level: usize,
    label: Option<String>,
    blocks: Vec<Block>,
}

/// A cell of a table, and how many of its columns it takes up.
pub(crate) struct Cell {
    pub content: Flow,
    pub span: usize,
}

impl Cell {
    /// One column with nothing in it.
    pub fn empty() -> Self {
        Self {
            content: Flow::default(),
            span: 1,
        }
    }
}

/// Blocks in the order they are read.
#[derive(Default)]
pub(crate) struct Flow {
    placed: Vec<Placed>,
    items: Vec<ListItem>,
    items_weight: usize,
    /// Names that belong to the list still being gathered.
    item_names: Vec<String>,
    names: Vec<String>,
}

impl Flow {
    /// Names the place where the next block starts.
    pub fn mark(&mut self, name: Option<&str>) {
        self.names.extend(name.map(str::to_owned));
    }

    pub fn push(&mut self, block: Block, centered: bool) {
        self.place(Placed {
            block,
            centered,
            names: Vec::new(),
        });
    }

    /// Adds everything in `content`, as if it had been read here.
    pub fn append(&mut self, mut content: Flow) {
        content.end_list();
        for placed in content.placed {
            self.place(placed);
        }
        self.names.append(&mut content.names);
    }

    fn place(&mut self, mut placed: Placed) {
        self.end_list();
        placed.names.append(&mut self.names);
        self.placed.push(placed);
    }

    /// Adds a paragraph, unless there is nothing to see in it.
    pub fn paragraph(&mut self, runs: Runs, centered: bool) {
        if !runs.is_blank() {
            self.push(
                Block::Paragraph {
                    runs: runs.finish(),
                },
                centered,
            );
        }
    }

    pub fn heading(&mut self, level: u8, runs: Runs, centered: bool) {
        if !runs.is_blank() {
            self.push(
                Block::Heading {
                    level: level.clamp(1, 6),
                    runs: unbolded(runs.finish()),
                },
                centered,
            );
        }
    }

    pub fn quote(&mut self, content: Flow) {
        if let Some(children) = self.contain(content) {
            self.push(Block::BlockQuote { children }, false);
        }
    }

    /// Adds to the list being gathered, which ends at the next other block.
    /// The item has a bullet unless a `label` stands before it.
    pub fn item(&mut self, level: usize, label: Option<String>, content: Flow) {
        let Some(blocks) = self.contain(content) else {
            return;
        };
        let level = level.min(MAX_LEVEL);
        let weight = blocks.iter().map(weight).sum::<usize>();
        let is_long = match self.items.first() {
            // Better to part a list between its own items than within one.
            Some(first) if level > first.level => self.items.len() >= MAX_NESTED_ITEMS,
            _ => self.items.len() >= MAX_LIST_ITEMS,
        };
        if is_long || self.items_weight + weight > MAX_BLOCK_WEIGHT {
            self.end_list();
        }
        self.items_weight += weight;
        self.items.push(ListItem {
            level,
            label,
            blocks,
        });
        self.item_names.append(&mut self.names);
    }

    pub fn end_list(&mut self) {
        self.items_weight = 0;
        let mut items = mem::take(&mut self.items).into_iter().peekable();
        for block in nest(&mut items, 0) {
            self.placed.push(Placed {
                block,
                centered: false,
                names: mem::take(&mut self.item_names),
            });
        }
    }

    /// Adds a table from the cells of its rows.
    ///
    /// A row with one cell across all columns has nothing to line up with. It
    /// is a title within the table, or the table is only a frame. It reads as
    /// ordinary text between the parts of the table.
    pub fn table(&mut self, rows: Vec<Vec<Cell>>, mut has_header: bool) {
        let widths = rows
            .iter()
            .map(|row| row.iter().map(|cell| cell.span).sum::<usize>());
        let columns = widths.max().unwrap_or(0);
        let mut header = Vec::new();
        let mut lines = Vec::new();
        for mut row in rows.into_iter().filter(|row| !row.is_empty()) {
            if row.len() == 1 && row[0].span == columns {
                self.table_part(mem::take(&mut header), mem::take(&mut lines));
                self.append(row.remove(0).content);
            } else if mem::take(&mut has_header) {
                header = self.row(row).into_iter().map(unbolded).collect();
            } else {
                lines.push(self.row(row));
            }
        }
        self.table_part(header, lines);
    }

    /// Adds rows as one table, or as several when there are too many to draw
    /// in one go.
    fn table_part(&mut self, mut header: Vec<Vec<InlineRun>>, rows: Vec<Vec<Vec<InlineRun>>>) {
        let mut rows = rows.into_iter().peekable();
        while !header.is_empty() || rows.peek().is_some() {
            let mut weight = weight_of_row(&header);
            let mut part = Vec::new();
            while part.len() < MAX_TABLE_ROWS
                && let Some(row) = rows.next_if(|row| {
                    weight += weight_of_row(row);
                    part.is_empty() || weight <= MAX_BLOCK_WEIGHT
                })
            {
                part.push(row);
            }
            let table = Block::Table {
                header: mem::take(&mut header),
                rows: part,
                align: Vec::new(),
            };
            self.push(table, false);
        }
    }

    fn row(&mut self, cells: Vec<Cell>) -> Vec<Vec<InlineRun>> {
        let mut room = MAX_PARAGRAPH_TEXT;
        let mut row = Vec::new();
        for cell in cells {
            row.push(self.cell(cell.content, &mut room));
            // The other columns it takes up stay empty.
            row.resize(row.len() + cell.span.saturating_sub(1), Vec::new());
        }
        row.truncate(MAX_TABLE_COLUMNS);
        row
    }

    /// Blocks as the lines of a table cell, which holds only text and images.
    fn cell(&mut self, content: Flow, room: &mut usize) -> Vec<InlineRun> {
        let mut lines = Runs::with_room(*room);
        write_lines(self.blocks_of(content), 0, &mut lines);
        *room = lines.room.unwrap_or(0);
        lines.finish()
    }

    /// What a list item or quote holds, or `None` if that is so much that it
    /// went into this flow by itself, where it can be drawn piece by piece.
    fn contain(&mut self, mut content: Flow) -> Option<Vec<Block>> {
        content.end_list();
        let total = content.placed.iter().map(|placed| weight(&placed.block));
        if total.sum::<usize>() > MAX_BLOCK_WEIGHT {
            self.append(content);
            return None;
        }
        let blocks = self.blocks_of(content);
        if levels(&blocks) >= MAX_LEVEL {
            blocks.into_iter().for_each(|block| self.push(block, false));
            return None;
        }
        Some(blocks)
    }

    /// The blocks in `content`. Places named among them start where the
    /// block they go into does.
    fn blocks_of(&mut self, mut content: Flow) -> Vec<Block> {
        content.end_list();
        self.names.append(&mut content.names);
        content
            .placed
            .into_iter()
            .map(|mut placed| {
                self.names.append(&mut placed.names);
                placed.block
            })
            .collect()
    }
}

/// Headings are set in bold already, which leaves nothing for more of it.
fn unbolded(mut runs: Vec<InlineRun>) -> Vec<InlineRun> {
    runs.iter_mut().for_each(|run| run.style.bold = false);
    runs
}

/// Lists out of items that only say how deep they are.
fn nest(items: &mut Peekable<impl Iterator<Item = ListItem>>, level: usize) -> Vec<Block> {
    let mut lists: Vec<Block> = Vec::new();
    while let Some(item) = items.next_if(|item| item.level >= level) {
        let mut content = item.blocks;
        content.extend(nest(items, item.level + 1));
        match (lists.last_mut(), item.label) {
            (
                Some(Block::List {
                    marker: ListMarker::Bullet,
                    items,
                }),
                None,
            ) => items.push(content),
            (
                Some(Block::List {
                    marker: ListMarker::Labels(labels),
                    items,
                }),
                Some(label),
            ) => {
                labels.push(label);
                items.push(content);
            }
            (_, label) => lists.push(Block::List {
                marker: label.map_or(ListMarker::Bullet, |label| ListMarker::Labels(vec![label])),
                items: vec![content],
            }),
        }
    }
    lists
}

/// Text and images on one line, with neighbours of the same style joined.
pub(crate) struct Runs {
    runs: Vec<InlineRun>,
    /// How much more text fits. `None` once some was cut.
    room: Option<usize>,
}

impl Default for Runs {
    fn default() -> Self {
        Self::with_room(MAX_PARAGRAPH_TEXT)
    }
}

impl Runs {
    fn with_room(room: usize) -> Self {
        Self {
            runs: Vec::new(),
            room: Some(room),
        }
    }

    pub fn text(&mut self, text: &str, style: &InlineStyle) {
        let Some(room) = self.room.filter(|_| !text.is_empty()) else {
            return;
        };
        let shown = &text[..text.floor_char_boundary(room)];
        self.append(shown, style);
        self.room = Some(room - shown.len());
        if shown.len() < text.len() {
            self.append("…", style);
            self.room = None;
        }
    }

    fn append(&mut self, text: &str, style: &InlineStyle) {
        let is_full = self.runs.len() >= MAX_PARAGRAPH_RUNS;
        match self.runs.last_mut() {
            Some(last) if last.style == *style => last.text.push_str(text),
            Some(last) if is_full && last.style.image.is_none() => last.text.push_str(text),
            _ => self.runs.push(InlineRun {
                text: text.to_owned(),
                style: style.clone(),
            }),
        }
    }

    pub fn image(&mut self, image: InlineImage) {
        if self.runs.len() < MAX_PARAGRAPH_RUNS {
            self.runs.push(InlineRun {
                text: image.alt.clone(),
                style: InlineStyle {
                    image: Some(image),
                    ..InlineStyle::default()
                },
            });
        }
    }

    pub fn extend(&mut self, runs: Vec<InlineRun>) {
        for run in runs {
            match run.style.image {
                Some(image) => self.image(image),
                None => self.text(&run.text, &run.style),
            }
        }
    }

    /// Whether another space here would add nothing.
    pub fn ends_with_space(&self) -> bool {
        self.runs
            .last()
            .is_none_or(|run| run.style.image.is_none() && run.text.ends_with(char::is_whitespace))
    }

    pub fn is_blank(&self) -> bool {
        self.runs.iter().all(is_space)
    }

    /// The runs, without the space around them.
    pub fn finish(mut self) -> Vec<InlineRun> {
        let start = self.runs.iter().take_while(|run| is_space(run)).count();
        self.runs.drain(..start);
        let end = self
            .runs
            .iter()
            .rev()
            .take_while(|run| is_space(run))
            .count();
        self.runs.truncate(self.runs.len() - end);
        if let Some(first) = self.runs.first_mut()
            && first.style.image.is_none()
        {
            first.text = first.text.trim_start().to_owned();
        }
        if let Some(last) = self.runs.last_mut()
            && last.style.image.is_none()
        {
            last.text.truncate(last.text.trim_end().len());
        }
        self.runs
    }
}

fn is_space(run: &InlineRun) -> bool {
    run.style.image.is_none() && run.text.trim().is_empty()
}

/// An image of which nothing more is known than where it is.
pub(crate) fn picture(source: String, alt: &str) -> InlineImage {
    InlineImage {
        source,
        alt: alt.to_owned(),
        title: String::new(),
        link: None,
        width: None,
        height: None,
        dark_source: None,
    }
}

/// Code, cut to what a client can lay out in one go.
pub(crate) fn code(text: String) -> Block {
    Block::CodeBlock {
        language: None,
        code: cut(text, MAX_PARAGRAPH_TEXT),
    }
}

/// `text` up to `limit` bytes, with an ellipsis for the rest.
pub(crate) fn cut(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        text.truncate(text.floor_char_boundary(limit));
        text.push('…');
    }
    text
}

fn write_lines(blocks: Vec<Block>, indent: usize, out: &mut Runs) {
    let plain = InlineStyle::default();
    let new_line = |out: &mut Runs| out.text(&format!("\n{}", "  ".repeat(indent)), &plain);
    for (index, block) in blocks.into_iter().enumerate() {
        // The first block continues the line its list marker is on.
        if index > 0 {
            new_line(out);
        }
        match block {
            Block::Paragraph { runs } => out.extend(runs),
            Block::Heading { mut runs, .. } => {
                runs.iter_mut().for_each(|run| run.style.bold = true);
                out.extend(runs);
            }
            Block::List { marker, items } => {
                for (index, item) in items.into_iter().enumerate() {
                    if index > 0 {
                        new_line(out);
                    }
                    let marker = marker.label(index).unwrap_or_else(|| "•".into());
                    out.text(&format!("{marker} "), &plain);
                    write_lines(item, indent + 1, out);
                }
            }
            Block::Table { header, rows, .. } => {
                let rows = std::iter::once(header).chain(rows);
                for (index, row) in rows.filter(|row| !row.is_empty()).enumerate() {
                    if index > 0 {
                        new_line(out);
                    }
                    for (index, cell) in row.into_iter().enumerate() {
                        if index > 0 {
                            out.text(" | ", &plain);
                        }
                        out.extend(cell);
                    }
                }
            }
            Block::CodeBlock { code, .. } => out.text(
                &code,
                &InlineStyle {
                    code: true,
                    ..InlineStyle::default()
                },
            ),
            Block::BlockQuote { children }
            | Block::Callout { children, .. }
            | Block::Details { children, .. } => write_lines(children, indent, out),
            Block::Math { .. } | Block::Rule => {}
        }
    }
}
