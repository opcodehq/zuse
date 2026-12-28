//! A Word document, a spreadsheet and a book, built in memory.
use anyhow::Result;
use std::{
    io::{Cursor, Write},
    path::Path,
};

pub fn write_all(project: &Path) -> Result<()> {
    for (name, bytes) in [
        ("harbour-survey.docx", word()?),
        ("budget.xlsx", spreadsheet()?),
        ("lighthouse.epub", book()?),
        ("damaged.docx", b"PK\x03\x04 cut off".to_vec()),
    ] {
        std::fs::write(project.join(name), bytes)?;
    }
    Ok(())
}

fn archive(parts: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        writer.start_file(*name, zip::write::SimpleFileOptions::default())?;
        writer.write_all(content)?;
    }
    Ok(writer.finish()?.into_inner())
}

fn relationships(entries: &[(&str, &str, &str)]) -> String {
    let entries = entries.iter().map(|(id, kind, target)| {
        let mode = if target.starts_with("https:") {
            r#" TargetMode="External""#
        } else {
            ""
        };
        format!(r#"<Relationship Id="{id}" Type="office/{kind}" Target="{target}"{mode}/>"#)
    });
    format!(
        "<Relationships>{}</Relationships>",
        entries.collect::<String>()
    )
}

/// A bar chart, as a picture.
fn chart(width: u32, height: u32) -> Result<Vec<u8>> {
    let bars = [0.35, 0.5, 0.42, 0.68, 0.61, 0.83, 0.77, 0.94];
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        let slot = x * bars.len() as u32 / width;
        let across = (x * bars.len() as u32 % width) as f32 / width as f32;
        let up = 1.0 - y as f32 / height as f32;
        if (0.18..0.82).contains(&across) && up < bars[slot as usize] {
            image::Rgb([48, 110 + (slot * 14) as u8, 160])
        } else if (up * 5.0).fract() < 0.012 {
            image::Rgb([214, 220, 226])
        } else {
            image::Rgb([246, 248, 250])
        }
    });
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

fn run(properties: &str, text: &str) -> String {
    format!(r#"<w:r><w:rPr>{properties}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn paragraph(properties: &str, runs: &[String]) -> String {
    format!("<w:p><w:pPr>{properties}</w:pPr>{}</w:p>", runs.concat())
}

fn styled(style: &str, text: &str) -> String {
    paragraph(&format!(r#"<w:pStyle w:val="{style}"/>"#), &[run("", text)])
}

fn item(list: usize, level: usize, text: &str) -> String {
    let properties =
        format!(r#"<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{list}"/></w:numPr>"#);
    paragraph(&properties, &[run("", text)])
}

fn table(rows: &[&[&str]]) -> String {
    let rows = rows.iter().map(|cells| {
        let cells = cells
            .iter()
            .map(|text| format!("<w:tc>{}</w:tc>", paragraph("", &[run("", text)])));
        format!("<w:tr>{}</w:tr>", cells.collect::<String>())
    });
    format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="Grid"/><w:tblLook w:firstRow="1"/></w:tblPr>{}</w:tbl>"#,
        rows.collect::<String>()
    )
}

fn word() -> Result<Vec<u8>> {
    let styles = r#"<w:styles>
        <w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/></w:style>
        <w:style w:type="paragraph" w:styleId="H1"><w:name w:val="heading 1"/>
            <w:pPr><w:numPr><w:numId w:val="2"/></w:numPr></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="H2"><w:name w:val="heading 2"/></w:style>
        <w:style w:type="table" w:styleId="Grid"><w:tblStylePr w:type="firstRow"/></w:style>
    </w:styles>"#;
    let level = |level: usize, format: &str, text: &str| {
        format!(
            r#"<w:lvl w:ilvl="{level}"><w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/></w:lvl>"#
        )
    };
    let numbering = format!(
        r#"<w:numbering><w:abstractNum w:abstractNumId="0">{}{}</w:abstractNum>
        <w:abstractNum w:abstractNumId="1">{}</w:abstractNum>
        <w:abstractNum w:abstractNumId="2">{}{}</w:abstractNum>
        <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
        <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
        <w:num w:numId="3"><w:abstractNumId w:val="2"/></w:num></w:numbering>"#,
        level(0, "bullet", "•"),
        level(1, "bullet", "o"),
        level(0, "decimal", "%1."),
        level(0, "decimal", "%1."),
        level(1, "lowerLetter", "%2)"),
    );
    let picture = r#"<w:r><w:drawing><wp:inline><wp:extent cx="5486400" cy="2286000"/>
        <wp:docPr id="1" name="Chart" descr="Vessels per month"/><a:graphic><a:blip r:embed="chart"/></a:graphic>
        </wp:inline></w:drawing></w:r>"#;
    let link = r#"<w:hyperlink r:id="site"><w:r><w:t>the harbour office</w:t></w:r></w:hyperlink>"#;
    let body = [
        styled("Title", "Harbour survey 2026"),
        paragraph(
            "",
            &[
                run("", "This report covers the outer harbour between "),
                run("<w:b/>", "March and October"),
                run("", ". It replaces the "),
                run("<w:strike/>", "2019 estimate"),
                run("", " and was agreed with "),
                link.into(),
                run("", ". Depths are in metres below "),
                run("<w:i/>", "chart datum"),
                run("", "; areas are in km"),
                run(r#"<w:vertAlign w:val="superscript"/>"#, "2"),
                run("", ". "),
                run(
                    r#"<w:u w:val="single"/>"#,
                    "Read the limits in section 3 first.",
                ),
            ],
        ),
        styled("H1", "What was measured"),
        item(1, 0, "Depth along four channels"),
        item(1, 1, "North and south approach"),
        item(1, 1, "Both ferry lanes"),
        item(1, 0, "Wear on the breakwater"),
        item(1, 0, "Traffic, counted by the hour"),
        styled("H1", "Results"),
        paragraph(
            "",
            &[run(
                "",
                "Traffic grew through the season, as the chart shows.",
            )],
        ),
        paragraph(r#"<w:jc w:val="center"/>"#, &[picture.into()]),
        styled("H2", "Channels"),
        table(&[
            &["Channel", "Least depth", "Change since 2019", "Note"],
            &["North approach", "11.4", "-0.2", "Dredged in May"],
            &[
                "South approach",
                "9.8",
                "-0.9",
                "Silting near the third buoy; survey again before winter",
            ],
            &["Ferry lane A", "7.1", "0.0", ""],
            &["Ferry lane B", "6.9", "+0.1", "Rock removed"],
        ]),
        styled("H1", "Next steps"),
        item(3, 0, "Mark the shoal at the third buoy"),
        item(3, 1, "Order two lateral marks"),
        item(3, 1, "Tell the ferry operators"),
        item(3, 0, "Repeat the count next summer"),
    ];
    let document = format!(
        "<w:document><w:body>{}</w:body></w:document>",
        body.concat()
    );
    let links = relationships(&[
        ("styles", "styles", "styles.xml"),
        ("numbering", "numbering", "numbering.xml"),
        ("chart", "image", "media/chart.png"),
        ("site", "hyperlink", "https://example.com/harbour"),
    ]);
    let root = relationships(&[("main", "officeDocument", "word/document.xml")]);
    archive(&[
        ("_rels/.rels", root.as_bytes()),
        ("word/_rels/document.xml.rels", links.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
        ("word/numbering.xml", numbering.as_bytes()),
        ("word/media/chart.png", &chart(1152, 480)?),
    ])
}

fn spreadsheet() -> Result<Vec<u8>> {
    let text = |cell: &str, text: &str| format!(r#"<c r="{cell}" t="str"><v>{text}</v></c>"#);
    let number = |cell: &str, style: usize, value: &str| {
        format!(r#"<c r="{cell}" s="{style}"><v>{value}</v></c>"#)
    };
    let mut rows = vec![
        format!(
            r#"<row r="1">{}</row>"#,
            text(
                "A1",
                "Harbour works, budget and spending by item for the year"
            )
        ),
        format!(
            r#"<row r="3">{}</row>"#,
            [
                "Item", "Start", "Budget", "Spent", "Share", "Approved", "Note"
            ]
            .iter()
            .enumerate()
            .map(|(index, name)| text(&format!("{}3", char::from(b'A' + index as u8)), name))
            .collect::<String>()
        ),
    ];
    let items = [
        (
            "Dredging",
            46_082,
            480_000.0,
            431_250.5,
            true,
            "Done in May",
        ),
        (
            "Breakwater repair",
            46_113,
            1_250_000.0,
            612_400.0,
            true,
            "Second half starts in autumn, after the storms",
        ),
        ("Lateral marks", 46_174, 18_500.0, 0.0, false, ""),
        ("Traffic count", 46_082, 9_800.0, 9_732.25, true, ""),
        (
            "Ferry ramp",
            46_204,
            210_000.0,
            236_900.0,
            false,
            "Over budget",
        ),
    ];
    for (index, (item, start, budget, spent, approved, note)) in items.iter().enumerate() {
        let row = index + 4;
        rows.push(format!(
            r#"<row r="{row}">{}{}{}{}{}<c r="F{row}" t="b"><v>{}</v></c>{}</row>"#,
            text(&format!("A{row}"), item),
            number(&format!("B{row}"), 1, &start.to_string()),
            number(&format!("C{row}"), 2, &budget.to_string()),
            number(&format!("D{row}"), 2, &spent.to_string()),
            number(&format!("E{row}"), 3, &(spent / budget).to_string()),
            u8::from(*approved),
            text(&format!("G{row}"), note),
        ));
    }
    rows.push(format!(
        r#"<row r="10">{}<c r="C10" s="2"><f>SUM(C4:C8)</f><v>1968300</v></c>
            <c r="D10" s="2"><f>SUM(D4:D8)</f><v>1290282.75</v></c><c r="E10" t="e"><f>D10/0</f><v>#DIV/0!</v></c>
            <c r="F10"><f>COUNTIF(F4:F8,TRUE)</f></c></row>"#,
        text("A10", "Total")
    ));
    let budget = format!(
        r#"<worksheet><cols><col min="1" max="1" width="19"/><col min="2" max="2" width="12"/>
        <col min="3" max="4" width="15"/></cols><sheetData>{}</sheetData></worksheet>"#,
        rows.concat()
    );
    let readings = (1..=10_400).map(|row| {
        let cells =
            (0..40).map(|column| format!("<c><v>{}</v></c>", (row * 7 + column * 13) % 997));
        format!("<row>{}</row>", cells.collect::<String>())
    });
    let readings = format!(
        "<worksheet><sheetData>{}</sheetData></worksheet>",
        readings.collect::<String>()
    );
    let styles = r#"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="[$€-407]\ #,##0.00;[Red]\-[$€-407]\ #,##0.00"/>
        <numFmt numFmtId="165" formatCode="d mmm yyyy"/></numFmts>
        <cellXfs><xf numFmtId="0"/><xf numFmtId="165"/><xf numFmtId="164"/><xf numFmtId="9"/></cellXfs></styleSheet>"#;
    let main = r#"<workbook><sheets><sheet name="Budget" r:id="one"/><sheet name="Readings" r:id="two"/>
        <sheet name="Notes" r:id="three"/></sheets></workbook>"#;
    let links = relationships(&[
        ("one", "worksheet", "one.xml"),
        ("two", "worksheet", "two.xml"),
        ("three", "worksheet", "three.xml"),
        ("styles", "styles", "styles.xml"),
    ]);
    let root = relationships(&[("main", "officeDocument", "xl/workbook.xml")]);
    archive(&[
        ("_rels/.rels", root.as_bytes()),
        ("xl/_rels/workbook.xml.rels", links.as_bytes()),
        ("xl/workbook.xml", main.as_bytes()),
        ("xl/styles.xml", styles.as_bytes()),
        ("xl/one.xml", budget.as_bytes()),
        ("xl/two.xml", readings.as_bytes()),
        ("xl/three.xml", b"<worksheet><sheetData/></worksheet>"),
    ])
}

fn book() -> Result<Vec<u8>> {
    let page = |body: &str| {
        format!(
            r#"<html><head><link rel="stylesheet" href="book.css"/></head><body>{body}</body></html>"#
        )
    };
    let filler = "<p>The lamp turned above the sea and the sea did not answer. Mara counted the seconds between one sweep and the next, as her mother had, and wrote the number down.</p>".repeat(9);
    let chapters = [
        (
            "cover",
            page(
                r#"<h1>The Lighthouse Keeper’s Ledger</h1><p class="c">A short novel</p><img src="cover.png" alt="Cover"/>"#,
            ),
        ),
        (
            "one",
            page(&format!(
                r#"<h1>One</h1><h2>The north light</h2>
            <p>It had been <em>nine years</em> since anyone climbed the stair for pleasure. The <strong>iron rail</strong> was cold, and the wind found every gap in the <span class="ship">Halcyon’s</span> old timbers.</p>
            <blockquote><p>Keep the light and the light will keep you.</p><p>From the keeper’s ledger, 1871</p></blockquote>
            <p>She made a list before the oil ran out:</p><ol type="i"><li>trim the wick</li><li>wind the clock<ul><li>twice, if the glass falls</li></ul></li><li>write it down</li></ol>
            {filler}<h2 id="storm">The storm</h2>{filler}"#
            )),
        ),
        (
            "two",
            page(&format!(
                r##"<h1>Two</h1><p>See again <a href="one.xhtml#storm">the storm</a>. The tides that week:</p>
            <table><tr><th>Day</th><th>High</th><th>Low</th></tr><tr><td>Monday</td><td>06:12</td><td>12:31</td></tr>
            <tr><td>Tuesday</td><td>06:58</td><td>13:15</td></tr></table>{filler}"##
            )),
        ),
        ("three", page(&format!("<h1>Three</h1>{filler}"))),
    ];
    let items = chapters
        .iter()
        .map(|(name, _)| format!(r#"<item id="{name}" href="{name}.xhtml"/>"#));
    let spine = chapters
        .iter()
        .map(|(name, _)| format!(r#"<itemref idref="{name}"/>"#));
    let package = format!(
        r#"<package><manifest>{}<item id="nav" href="nav.xhtml" properties="nav"/></manifest><spine>{}</spine></package>"#,
        items.collect::<String>(),
        spine.collect::<String>()
    );
    let navigation = r##"<html><body><nav epub:type="toc"><ol><li><a href="cover.xhtml">Cover</a></li>
        <li><a href="one.xhtml">One: The north light</a><ol><li><a href="one.xhtml#storm">The storm</a></li></ol></li>
        <li><a href="two.xhtml">Two: Tides</a></li><li><a href="three.xhtml">Three: A letter from the mainland that came a year late</a></li></ol></nav></body></html>"##;
    let files: Vec<(String, &str)> = chapters
        .iter()
        .map(|(name, content)| (format!("{name}.xhtml"), content.as_str()))
        .collect();
    let cover = chart(700, 900)?;
    let mut parts: Vec<(&str, &[u8])> = vec![
        (
            "META-INF/container.xml",
            br#"<container><rootfile full-path="book.opf"/></container>"#,
        ),
        ("book.opf", package.as_bytes()),
        ("nav.xhtml", navigation.as_bytes()),
        (
            "book.css",
            b".ship { font-style: italic } .c { text-align: center }",
        ),
        ("cover.png", &cover),
    ];
    parts.extend(
        files
            .iter()
            .map(|(name, content)| (name.as_str(), content.as_bytes())),
    );
    archive(&parts)
}
