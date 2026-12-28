//! The numbers and letters Word puts before list items and headings. The
//! file only stores how to count; the labels have to be worked out in order.
use crate::{numerals::roman, xml::Element};
use std::collections::HashMap;

/// Word lists have nine levels.
pub(super) const LEVELS: usize = 9;

/// What stands before a paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Label {
    Bullet,
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counting {
    Bullet,
    /// Counted, but nothing is shown.
    Hidden,
    Decimal,
    PaddedDecimal,
    Letter {
        upper: bool,
    },
    Roman {
        upper: bool,
    },
}

#[derive(Debug, Clone)]
struct Level {
    start: u64,
    counting: Counting,
    /// The label's text, where `%1` stands for the number at the first level.
    template: String,
    /// Shows the numbers of the levels above as plain digits.
    plain_parents: bool,
}

/// A numbering definition the document's lists point to.
struct List {
    definition: String,
    /// Levels this list changes.
    levels: HashMap<usize, Level>,
    /// Where this list starts over instead of counting on.
    starts: HashMap<usize, u64>,
}

#[derive(Default)]
pub(super) struct Numbering {
    definitions: HashMap<String, HashMap<usize, Level>>,
    lists: HashMap<String, List>,
    /// How far each definition has counted. Lists that share a definition
    /// continue one another.
    counters: HashMap<String, [Option<u64>; LEVELS]>,
}

impl Numbering {
    pub fn read(root: &Element) -> Self {
        let mut numbering = Self::default();
        for element in root.elements() {
            match element.name.as_str() {
                "abstractNum" => {
                    if let Some(id) = element.attr("abstractNumId") {
                        numbering
                            .definitions
                            .insert(id.to_owned(), read_levels(element).collect());
                    }
                }
                "num" => {
                    let definition = element.child("abstractNumId").and_then(|id| id.attr("val"));
                    if let (Some(id), Some(definition)) = (element.attr("numId"), definition) {
                        let overrides = || {
                            element
                                .elements()
                                .filter(|child| child.name == "lvlOverride")
                        };
                        numbering.lists.insert(
                            id.to_owned(),
                            List {
                                definition: definition.to_owned(),
                                levels: overrides().flat_map(read_levels).collect(),
                                starts: overrides()
                                    .filter_map(|level| {
                                        Some((level_index(level)?, number(level, "startOverride")?))
                                    })
                                    .collect(),
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        numbering
    }

    /// Counts one more paragraph in `list` and returns what stands before
    /// it. `None` when the list doesn't exist, which is how a paragraph opts
    /// out of the list its style is in, or when it shows nothing.
    pub fn next(&mut self, list: &str, level: usize) -> Option<Label> {
        let level = level.min(LEVELS - 1);
        let list = self.lists.get_mut(list)?;
        let definition = self.definitions.get(&list.definition)?;
        let find = |level: usize| list.levels.get(&level).or_else(|| definition.get(&level));
        let own = find(level)?.clone();
        let counters = self
            .counters
            .entry(list.definition.clone())
            .or_insert([None; LEVELS]);
        // The first paragraph of a list that starts over resets the count.
        let start = list.starts.get(&level).copied();
        counters[level] = Some(match (start, counters[level]) {
            (Some(start), _) => start,
            (None, Some(count)) => count.saturating_add(1),
            (None, None) => own.start,
        });
        counters[level + 1..].fill(None);
        let label = match own.counting {
            Counting::Bullet => Some(Label::Bullet),
            Counting::Hidden => None,
            _ => {
                let mut text = String::new();
                let mut template = own.template.chars().peekable();
                while let Some(character) = template.next() {
                    let place = (character == '%')
                        .then(|| template.peek()?.to_digit(10))
                        .flatten()
                        .filter(|place| (1..=LEVELS as u32).contains(place));
                    let Some(place) = place else {
                        text.push(character);
                        continue;
                    };
                    template.next();
                    let place = place as usize - 1;
                    let shown = find(place);
                    let count = counters[place]
                        .or_else(|| shown.map(|level| level.start))
                        .unwrap_or(1);
                    let counting = match shown {
                        Some(shown) if !own.plain_parents => shown.counting,
                        _ => Counting::Decimal,
                    };
                    text.push_str(&counting.show(count));
                }
                (!text.trim().is_empty()).then_some(Label::Text(text))
            }
        };
        list.starts.remove(&level);
        label
    }
}

impl Counting {
    fn show(self, count: u64) -> String {
        let text = match self {
            Self::PaddedDecimal => Some(format!("{count:02}")),
            // After z come aa and bb.
            Self::Letter { .. } if (1..=26 * 8).contains(&count) => {
                let letter = char::from(b'a' + ((count - 1) % 26) as u8);
                Some(letter.to_string().repeat((count as usize - 1) / 26 + 1))
            }
            Self::Roman { .. } => roman(count),
            _ => None,
        }
        .unwrap_or_else(|| count.to_string());
        match self {
            Self::Letter { upper: true } | Self::Roman { upper: true } => text.to_uppercase(),
            _ => text,
        }
    }
}

fn read_levels(parent: &Element) -> impl Iterator<Item = (usize, Level)> {
    parent
        .elements()
        .filter(|child| child.name == "lvl")
        .filter_map(|level| {
            let value = |name| level.child(name).and_then(|child| child.attr("val"));
            let counting = match value("numFmt").unwrap_or("decimal") {
                "bullet" => Counting::Bullet,
                "none" => Counting::Hidden,
                "decimalZero" => Counting::PaddedDecimal,
                "lowerLetter" => Counting::Letter { upper: false },
                "upperLetter" => Counting::Letter { upper: true },
                "lowerRoman" => Counting::Roman { upper: false },
                "upperRoman" => Counting::Roman { upper: true },
                _ => Counting::Decimal,
            };
            Some((
                level_index(level)?,
                Level {
                    start: number(level, "start").unwrap_or(1),
                    counting,
                    template: value("lvlText").unwrap_or_default().to_owned(),
                    plain_parents: level.child("isLgl").is_some(),
                },
            ))
        })
}

fn level_index(level: &Element) -> Option<usize> {
    level
        .attr("ilvl")?
        .parse()
        .ok()
        .filter(|index| *index < LEVELS)
}

fn number(parent: &Element, name: &str) -> Option<u64> {
    parent.child(name)?.attr("val")?.parse().ok()
}
