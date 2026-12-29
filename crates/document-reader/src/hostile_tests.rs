//! Files made to break a reader. All of them must end in an error or in
//! less being shown, soon and without a panic.
use crate::{
    Document, Error, Format, Result,
    test_support::{archive, compressed, open_text, outline, rels},
};
use std::sync::Arc;
use zuse_markdown::Block;

const FORMATS: [Format; 3] = [Format::Word, Format::Excel, Format::Epub];

const SHEET: &str = r#"<worksheet><cols><col min="1" max="2" width="9"/></cols><sheetData>
    <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" s="1"><v>45351.5</v></c></row></sheetData>
    <mergeCells><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#;

/// The parts of a small but complete file of each kind.
fn sample(format: Format) -> Vec<(&'static str, String)> {
    let main = match format {
        Format::Word => "word/document.xml",
        Format::Excel => "xl/workbook.xml",
        Format::Epub => "book.opf",
    };
    let root = ("_rels/.rels", rels(&[("a", "officeDocument", main)]));
    let own = |parts: &[(&'static str, &str)]| {
        let parts = parts
            .iter()
            .map(|(name, content)| (*name, content.to_string()));
        parts.collect::<Vec<_>>()
    };
    match format {
        Format::Word => {
            let mut parts = own(&[
                (
                    main,
                    r#"<w:document><w:body><w:p><w:pPr><w:pStyle w:val="H"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Hello</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc><w:tc/></w:tr></w:tbl><w:p><w:r><w:drawing><a:blip r:embed="p"/></w:drawing></w:r></w:p></w:body></w:document>"#,
                ),
                (
                    "word/styles.xml",
                    r#"<w:styles><w:style w:type="paragraph" w:styleId="H"><w:name w:val="heading 1"/></w:style></w:styles>"#,
                ),
                (
                    "word/numbering.xml",
                    r#"<w:numbering><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#,
                ),
                ("word/p.png", "picture"),
            ]);
            let links = [
                ("s", "styles", "styles.xml"),
                ("n", "numbering", "numbering.xml"),
                ("p", "image", "p.png"),
            ];
            parts.extend([root, ("word/_rels/document.xml.rels", rels(&links))]);
            parts
        }
        Format::Excel => {
            let mut parts = own(&[
                (
                    main,
                    r#"<workbook><sheets><sheet name="One" r:id="s"/></sheets></workbook>"#,
                ),
                ("xl/s.xml", SHEET),
                ("xl/t.xml", "<sst><si><t>text</t></si></sst>"),
                (
                    "xl/y.xml",
                    r#"<styleSheet><numFmts><numFmt numFmtId="200" formatCode="[$-409]d mmm yyyy h:mm;@"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="200"/></cellXfs></styleSheet>"#,
                ),
            ]);
            let links = [
                ("s", "worksheet", "s.xml"),
                ("t", "sharedStrings", "t.xml"),
                ("y", "styles", "y.xml"),
            ];
            parts.extend([root, ("xl/_rels/workbook.xml.rels", rels(&links))]);
            parts
        }
        Format::Epub => own(&[
            (
                "META-INF/container.xml",
                r#"<container><rootfile full-path="book.opf"/></container>"#,
            ),
            (
                main,
                r#"<package><manifest><item id="a" href="a.xhtml"/><item id="n" href="n.xhtml" properties="nav"/></manifest><spine><itemref idref="a"/></spine></package>"#,
            ),
            (
                "a.xhtml",
                r##"<html><head><style>.b { font-weight: bold }</style></head><body><h1 id="h">Hi</h1><ol type="i"><li>one</li></ol><table><tr><td colspan="2">a</td></tr><tr><td>1</td><td>2</td></tr></table><p class="b">b<a href="#h">l</a></p></body></html>"##,
            ),
            (
                "n.xhtml",
                r#"<nav><ol><li><a href="a.xhtml#h">Hi</a></li></ol></nav>"#,
            ),
        ]),
    }
}

/// Opens a file and reads all of it, as looking through it would.
fn read_all(format: Format, bytes: Vec<u8>) -> Result<()> {
    match Document::open(format, Arc::new(bytes))? {
        Document::Text(document) => {
            for index in 0..document.section_count() {
                document.section(index)?;
            }
        }
        Document::Workbook(workbook) => {
            for index in 0..workbook.sheet_names().count() {
                workbook.sheet(index)?;
            }
        }
    }
    Ok(())
}

/// The parts of a sample with one of them replaced.
fn with(format: Format, part: &'static str, content: String) -> Vec<(&'static str, String)> {
    let mut parts = sample(format);
    parts.retain(|(name, _)| *name != part);
    parts.push((part, content));
    parts
}

/// The part of each kind of file that holds its text.
fn text_part(format: Format) -> &'static str {
    match format {
        Format::Word => "word/document.xml",
        Format::Excel => "xl/s.xml",
        Format::Epub => "a.xhtml",
    }
}

#[test]
fn samples_are_fine() {
    for format in FORMATS {
        read_all(format, archive(&sample(format))).unwrap();
        read_all(format, compressed(&sample(format))).unwrap();
    }
}

#[test]
fn changed_and_missing_bytes_never_panic() {
    for format in FORMATS {
        let bytes = compressed(&sample(format));
        for length in (0..bytes.len()).step_by(7) {
            let _ = read_all(format, bytes[..length].to_vec());
        }
        for index in 0..bytes.len() {
            let mut bytes = bytes.clone();
            bytes[index] ^= 0x41;
            let _ = read_all(format, bytes);
        }
    }
}

/// The archive's checksum hides most changes from the readers, so change
/// what they see as well.
fn change_every_character(format: Format) {
    let mut parts = sample(format);
    for part in 0..parts.len() {
        let content = std::mem::take(&mut parts[part].1);
        for (index, character) in content.char_indices() {
            let (before, after) = content.split_at(index);
            let rest = &after[character.len_utf8()..];
            for changed in [
                before.to_owned(),
                format!("{before}{rest}"),
                format!("{before}<{rest}"),
                format!("{before}\"{rest}"),
                format!("{before}9{after}"),
                format!("{before}99999999999999999999{rest}"),
            ] {
                parts[part].1 = changed;
                let _ = read_all(format, archive(&parts));
            }
        }
        parts[part].1 = content;
    }
}

#[test]
fn changed_text_in_a_document_never_panics() {
    change_every_character(Format::Word);
}

#[test]
fn changed_text_in_a_workbook_never_panics() {
    change_every_character(Format::Excel);
}

#[test]
fn changed_text_in_a_book_never_panics() {
    change_every_character(Format::Epub);
}

#[test]
fn files_of_another_kind_are_damaged() {
    for format in FORMATS {
        for bytes in [&b""[..], b"PK\x03\x04", b"%PDF-1.7", &[0; 100_000]] {
            assert!(matches!(
                read_all(format, bytes.into()),
                Err(Error::Damaged(_))
            ));
        }
        for other in FORMATS.into_iter().filter(|other| *other != format) {
            assert!(read_all(format, archive(&sample(other))).is_err());
        }
    }
}

#[test]
fn office_files_with_a_password_say_so() {
    let mut bytes = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    bytes.extend([0; 600]);
    let old_format = bytes.clone();
    bytes.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
    for format in [Format::Word, Format::Excel] {
        assert!(matches!(
            read_all(format, bytes.clone()),
            Err(Error::Protected)
        ));
        assert!(matches!(
            read_all(format, old_format.clone()),
            Err(Error::Damaged(_))
        ));
    }
}

#[test]
fn a_part_that_holds_too_much_is_refused() {
    let content = format!("<document>{}</document>", " ".repeat(70 << 20));
    for format in FORMATS {
        let parts = with(format, text_part(format), content.clone());
        let result = read_all(format, archive(&parts));
        match format {
            // Sheets show the rows that came before the limit: here, none.
            Format::Excel => result.unwrap(),
            _ => assert!(matches!(result, Err(Error::TooLarge))),
        }
    }
}

#[test]
fn an_image_that_unpacks_to_too_much_is_refused() {
    let bytes = compressed(&with(Format::Word, "word/p.png", "\0".repeat(65 << 20)));
    assert!(bytes.len() < 1 << 20, "it is small until it is unpacked");
    let Ok(Document::Text(document)) = Document::open(Format::Word, Arc::new(bytes)) else {
        panic!("the text itself is fine");
    };
    assert!(document.section(0).is_ok());
    assert!(matches!(document.image("word/p.png"), Err(Error::TooLarge)));
}

#[test]
fn an_archive_with_too_many_entries_is_refused() {
    let names: Vec<String> = (0..10_001).map(|index| index.to_string()).collect();
    let parts: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "")).collect();
    let bytes = archive(&parts);
    for format in FORMATS {
        assert!(matches!(
            read_all(format, bytes.clone()),
            Err(Error::TooLarge)
        ));
    }
}

#[test]
fn entities_a_file_declares_are_never_expanded() {
    let bomb = r#"<!DOCTYPE x [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;"><!ENTITY c SYSTEM "file:///etc/passwd">]>"#;
    let body = "<w:p><w:r><w:t>1&b;2&c;3&amp;</w:t></w:r></w:p>";
    let root = rels(&[("a", "officeDocument", "d.xml")]);
    let main = format!("{bomb}<w:document><w:body>{body}</w:body></w:document>");
    let document = open_text(Format::Word, &[("_rels/.rels", &root), ("d.xml", &main)]);
    assert_eq!(outline(&document.section(0).unwrap()), "1&b;2&c;3&");

    let page = format!("{bomb}<p>1&b;2&c;3&amp;&nbsp;4</p>");
    let bytes = archive(&with(Format::Epub, "a.xhtml", page));
    let Ok(Document::Text(book)) = Document::open(Format::Epub, Arc::new(bytes)) else {
        panic!("the book opens");
    };
    assert_eq!(outline(&book.section(0).unwrap()), "1&b;2&c;3&\u{a0}4");
}

#[test]
fn nesting_has_a_limit() {
    let nested = |tag: &str, inside: &str| {
        // Enough to use up the stack if every level took some of it.
        let depth = 20_000;
        format!(
            "{}{inside}{}",
            format!("<{tag}>").repeat(depth),
            format!("</{tag}>").repeat(depth)
        )
    };
    let word = format!(
        "<w:document><w:p>{}</w:p></w:document>",
        nested("w:ins", "<w:r/>")
    );
    let word = archive(&with(Format::Word, "word/document.xml", word));
    assert!(matches!(
        read_all(Format::Word, word),
        Err(Error::Damaged(_))
    ));

    let sheet = format!("<row>{}</row>", nested("c", "<v>1</v>"));
    let sheet = archive(&with(Format::Excel, "xl/s.xml", sheet));
    assert!(matches!(
        read_all(Format::Excel, sheet),
        Err(Error::Damaged(_))
    ));

    // Pages are repaired instead, and what they say is kept.
    for tag in ["div", "blockquote", "span", "li"] {
        let page = nested(tag, "deep inside");
        let bytes = archive(&with(Format::Epub, "a.xhtml", page));
        let Ok(Document::Text(book)) = Document::open(Format::Epub, Arc::new(bytes)) else {
            panic!("the book opens");
        };
        let section = book.section(0).unwrap();
        assert!(outline(&section).contains("deep inside"), "{tag}");
    }
    for tags in ["table><tr><td", "ul><li", "ol", "svg", "pre"] {
        let page = nested(tags, "deep inside");
        read_all(Format::Epub, archive(&with(Format::Epub, "a.xhtml", page))).unwrap();
    }
}

#[test]
fn a_long_document_shows_its_beginning() {
    let paragraph = format!("<w:p><w:r><w:t>{}</w:t></w:r></w:p>", "word ".repeat(2_000));
    let body = format!("<w:document>{}</w:document>", paragraph.repeat(6_000));
    let bytes = archive(&with(Format::Word, "word/document.xml", body));
    let Ok(Document::Text(document)) = Document::open(Format::Word, Arc::new(bytes)) else {
        panic!("the document opens");
    };
    let section = document.section(0).unwrap();
    assert!(section.truncated);
    assert!((4_000..6_000).contains(&section.tree.blocks.len()));
}

#[test]
fn no_block_grows_past_what_can_be_drawn() {
    let row = "<tr><td>cell</td><td>cell</td></tr>";
    let page = format!(
        "<p>{}</p><ol>{}</ol><table>{}</table><table><tr><td>a</td><td colspan='99999999'>b</td></tr></table>",
        "long ".repeat(50_000),
        "<li>item</li>".repeat(120),
        row.repeat(250),
    );
    let bytes = archive(&with(Format::Epub, "a.xhtml", page));
    let Ok(Document::Text(book)) = Document::open(Format::Epub, Arc::new(bytes)) else {
        panic!("the book opens");
    };
    let section = book.section(0).unwrap();
    let sizes: Vec<usize> = section
        .tree
        .blocks
        .iter()
        .map(|top| match &top.block {
            Block::Paragraph { runs } => runs.iter().map(|run| run.text.len()).sum(),
            Block::List { items, .. } => items.len(),
            Block::Table { rows, .. } => rows.len() * rows[0].len(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(sizes, [65_536 + "…".len(), 50, 50, 20, 200, 200, 100, 100]);
    let Block::List { marker, .. } = &section.tree.blocks[2].block else {
        panic!("a list");
    };
    assert_eq!(marker.label(0).as_deref(), Some("51."));
}
