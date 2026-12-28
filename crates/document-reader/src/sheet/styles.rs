//! The styles a workbook gives its cells: how numbers are written, and on
//! which side text stands.
use super::{Align, format::NumberFormat};
use crate::{Result, package::Package, xml::XmlStream};
use std::{collections::HashMap, sync::Arc};

/// Programs allow about 250 formats and 65,000 styles.
const MAX_FORMATS: usize = 1_000;
const MAX_STYLES: usize = 100_000;

pub(super) struct Style {
    pub format: Arc<NumberFormat>,
    /// `None` leaves it to the kind of value.
    pub align: Option<Align>,
}

/// The styles, in the order cells number them.
#[derive(Default)]
pub(super) struct Styles(Vec<Style>);

impl Styles {
    pub fn read(package: &Package, part: &str) -> Result<Self> {
        let mut package = package.clone();
        let mut xml = XmlStream::new(package.stream(part)?);
        let mut formats = HashMap::new();
        let mut styles = Vec::new();
        let mut in_styles = false;
        while let Some(tag) = xml.next_tag()? {
            let format = || tag.attr("numFmtId")?.parse::<u32>().ok();
            match tag.name.as_str() {
                "numFmt" if formats.len() < MAX_FORMATS => {
                    if let (Some(id), Some(code)) = (format(), tag.attr("formatCode")) {
                        formats.insert(id, Arc::new(NumberFormat::parse(code)));
                    }
                }
                "cellXfs" => in_styles = true,
                "xf" if in_styles && styles.len() < MAX_STYLES => {
                    let id = format().unwrap_or(0);
                    let format = formats
                        .entry(id)
                        .or_insert_with(|| Arc::new(NumberFormat::parse(built_in(id))));
                    styles.push(Style {
                        format: format.clone(),
                        align: None,
                    });
                }
                "alignment" => {
                    if let Some(style) = styles.last_mut() {
                        style.align = match tag.attr("horizontal") {
                            Some("left") => Some(Align::Left),
                            Some("center" | "centerContinuous") => Some(Align::Center),
                            Some("right") => Some(Align::Right),
                            _ => None,
                        };
                    }
                }
                // What follows are styles to pick from, not the ones in use.
                "cellStyles" | "dxfs" => break,
                _ => {}
            }
        }
        Ok(Self(styles))
    }

    pub fn get(&self, index: usize) -> Option<&Style> {
        self.0.get(index)
    }
}

/// The formats every program knows by number. Where they depend on the
/// reader's country, dates are written year first and currencies without
/// their sign.
fn built_in(id: u32) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 | 6 | 37 | 38 | 41 | 42 => "#,##0;(#,##0)",
        7 | 8 | 39 | 40 | 43 | 44 => "#,##0.00;(#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        14 | 27..=31 | 34..=36 | 50..=58 => "yyyy-mm-dd",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 | 32 | 33 => "h:mm:ss",
        22 => "yyyy-mm-dd h:mm",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => "General",
    }
}
