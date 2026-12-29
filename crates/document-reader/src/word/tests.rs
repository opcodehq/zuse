use crate::{
    Format, Section, TextDocument,
    test_support::{open_text, outline, rels},
};
use std::sync::Arc;

const STYLES: &str = r#"<w:styles>
    <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
    <w:style w:type="paragraph" w:styleId="berschrift1"><w:name w:val="heading 1"/>
        <w:basedOn w:val="Normal"/><w:rPr><w:b/><w:i/></w:rPr></w:style>
    <w:style w:type="paragraph" w:styleId="Chapter"><w:name w:val="Chapter"/>
        <w:pPr><w:outlineLvl w:val="1"/><w:jc w:val="center"/></w:pPr></w:style>
    <w:style w:type="paragraph" w:styleId="Appendix"><w:name w:val="Appendix"/>
        <w:basedOn w:val="Chapter"/></w:style>
    <w:style w:type="paragraph" w:styleId="ListBullet"><w:name w:val="List Bullet"/>
        <w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style>
    <w:style w:type="paragraph" w:styleId="ListBullet2"><w:name w:val="List Bullet 2"/>
        <w:pPr><w:numPr><w:numId w:val="4"/></w:numPr></w:pPr></w:style>
    <w:style w:type="paragraph" w:styleId="ListNumber3"><w:name w:val="List Number 3"/>
        <w:pPr><w:numPr><w:numId w:val="2"/></w:numPr></w:pPr></w:style>
    <w:style w:type="paragraph" w:styleId="ListNumber2"><w:name w:val="List Number 2"/>
        <w:basedOn w:val="ListNumber3"/></w:style>
    <w:style w:type="paragraph" w:styleId="ListNumber"><w:name w:val="List Number"/>
        <w:basedOn w:val="ListNumber2"/></w:style>
    <w:style w:type="paragraph" w:styleId="Remark"><w:name w:val="Remark"/>
        <w:basedOn w:val="ListBullet2"/></w:style>
    <w:style w:type="character" w:styleId="Strong"><w:name w:val="Strong"/>
        <w:rPr><w:b/></w:rPr></w:style>
    <w:style w:type="paragraph" w:styleId="A"><w:name w:val="A"/><w:basedOn w:val="B"/></w:style>
    <w:style w:type="paragraph" w:styleId="B"><w:name w:val="B"/><w:basedOn w:val="A"/></w:style>
    <w:style w:type="table" w:styleId="Grid"><w:name w:val="Grid"/>
        <w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr></w:tblStylePr></w:style>
</w:styles>"#;

const NUMBERING: &str = r#"<w:numbering>
    <w:abstractNum w:abstractNumId="0">
        <w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val=""/></w:lvl>
        <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:lvlText w:val="o"/></w:lvl>
    </w:abstractNum>
    <w:abstractNum w:abstractNumId="1">
        <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
        <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/></w:lvl>
        <w:lvl w:ilvl="2"><w:start w:val="4"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%1.%2.%3"/></w:lvl>
    </w:abstractNum>
    <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
    <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
    <w:num w:numId="4"><w:abstractNumId w:val="0"/></w:num>
    <w:num w:numId="3"><w:abstractNumId w:val="1"/>
        <w:lvlOverride w:ilvl="0"><w:startOverride w:val="7"/></w:lvlOverride></w:num>
</w:numbering>"#;

fn document(body: &str) -> Arc<TextDocument> {
    let root = rels(&[("rId1", "officeDocument", "word/document.xml")]);
    let links = rels(&[
        ("rId1", "styles", "styles.xml"),
        ("rId2", "numbering", "/word/numbering.xml"),
        ("web", "hyperlink", "https://zuse.sh/docs?a=1&amp;b=2"),
        ("script", "hyperlink", "javascript:alert(1)"),
        ("local", "hyperlink", "file:///etc/passwd"),
        ("photo", "image", "media/photo.png"),
        ("remote", "image", "https://example.com/pixel.png"),
        ("escape", "image", "../../etc/passwd"),
    ]);
    let body = format!("<w:document><w:body>{body}</w:body></w:document>");
    open_text(
        Format::Word,
        &[
            ("_rels/.rels", &root),
            ("word/_rels/document.xml.rels", &links),
            ("word/document.xml", &body),
            ("word/styles.xml", STYLES),
            ("word/numbering.xml", NUMBERING),
            ("word/media/photo.png", "not really a picture"),
        ],
    )
}

fn section(body: &str) -> Section {
    document(body).section(0).unwrap()
}

#[track_caller]
fn check(body: &str, expected: &[&str]) {
    assert_eq!(outline(&section(body)), expected.join("\n"));
}

/// A paragraph with these properties and one run of text.
fn paragraph(properties: &str, text: &str) -> String {
    format!("<w:p><w:pPr>{properties}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn item(list: usize, level: usize, text: &str) -> String {
    let properties =
        format!(r#"<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{list}"/></w:numPr>"#);
    paragraph(&properties, text)
}

#[test]
fn headings_follow_the_style_name_or_its_outline_level() {
    let styled = |style, text| paragraph(&format!(r#"<w:pStyle w:val="{style}"/>"#), text);
    let body = [
        styled("berschrift1", "One"),
        styled("Chapter", "Two"),
        styled("Appendix", "Three"),
        styled("Missing", "Plain"),
        styled("A", "In circles"),
        paragraph(r#"<w:outlineLvl w:val="8"/>"#, "Deep"),
        paragraph(r#"<w:outlineLvl w:val="9"/>"#, "Body text"),
    ];
    let section = section(&body.concat());
    assert_eq!(
        outline(&section),
        "# /One/\n## Two\n## Three\nPlain\nIn circles\n###### Deep\nBody text"
    );
    let centered: Vec<bool> = section.tree.blocks.iter().map(|top| top.centered).collect();
    assert_eq!(centered, [false, true, true, false, false, false, false]);
}

#[test]
fn text_keeps_its_emphasis_and_nothing_hidden() {
    let run = |properties, text| {
        format!(r#"<w:r><w:rPr>{properties}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
    };
    let body = [
        run("", "plain "),
        run("<w:b/>", "bold "),
        run(r#"<w:b w:val="true"/><w:color w:val="FF0000"/>"#, "still"),
        run(r#"<w:b w:val="0"/>"#, " not "),
        run(r#"<w:rStyle w:val="Strong"/><w:i/>"#, "both"),
        run(r#"<w:u w:val="single"/>"#, "under"),
        run(r#"<w:u w:val="none"/>"#, "-"),
        run("<w:strike/>", "gone"),
        run("<w:vanish/>", "secret"),
        run(r#"<w:vertAlign w:val="superscript"/>"#, "2"),
        run(r#"<w:vertAlign w:val="superscript"/>"#, "th"),
        "<w:r><w:br/><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br w:type=\"page\"/><w:noBreakHyphen/></w:r>".into(),
        r#"<w:r><w:sym w:font="Wingdings" w:char="F0E0"/><w:sym w:char="2022"/></w:r>"#.into(),
        "<w:r><w:ruby><w:rt><w:r><w:t>zi</w:t></w:r></w:rt>
            <w:rubyBase><w:r><w:t>字</w:t></w:r></w:rubyBase></w:ruby></w:r>".into(),
    ];
    check(
        &format!("<w:p>{}</w:p>", body.concat()),
        &["plain *bold still* not /*both*/_under_-~gone~²th⏎a    b\u{2011}•字(zi)"],
    );
}

#[test]
fn links_open_the_web_or_a_place_in_the_document() {
    let link = |attributes, text| {
        format!("<w:hyperlink {attributes}><w:r><w:t>{text}</w:t></w:r></w:hyperlink>")
    };
    let body = [
        link(r#"r:id="web""#, "site"),
        link(r#"r:id="web" w:anchor="part""#, "part"),
        link(r#"w:anchor="_Toc 1""#, "below"),
        link(r#"r:id="script""#, "script"),
        link(r#"r:id="local""#, "local"),
        link(r#"r:id="missing""#, "missing"),
    ];
    check(
        &format!("<w:p>{}</w:p>", body.concat()),
        &[concat!(
            "[site](https://zuse.sh/docs?a=1&b=2)",
            "[part](https://zuse.sh/docs?a=1&b=2#part)",
            "[below](#_Toc 1)",
            "scriptlocalmissing"
        )],
    );
}

#[test]
fn fields_show_their_result_and_link_where_they_say() {
    let char = |kind| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
    let code = |code| format!("<w:r><w:instrText>{code}</w:instrText></w:r>");
    let text = |text| format!("<w:r><w:t>{text}</w:t></w:r>");
    let (begin, separate, end) = (char("begin"), char("separate"), char("end"));
    let body = [
        "<w:p>".into(),
        begin.clone(),
        code(r#" HYPERLINK "https://zuse.sh" \o "Tip" "#),
        separate.clone(),
        text("site"),
        end.clone(),
        begin.clone(),
        code(r#"HYPERLINK \l "later""#),
        separate.clone(),
        begin.clone(),
        code("PAGE"),
        separate.clone(),
        text("12"),
        end.clone(),
        "</w:p><w:p>".into(),
        text("next"),
        end.clone(),
        text("after"),
        r#"<w:fldSimple w:instr="HYPERLINK &quot;https://b.example&quot;">"#.into(),
        text("simple"),
        "</w:fldSimple></w:p><w:p>".into(),
        // One that is never closed must not hide what follows.
        begin,
        code("HYPERLINK"),
        "</w:p><w:p>".into(),
        text("rest"),
        "</w:p>".into(),
    ];
    check(
        &body.concat(),
        &[
            "[site](https://zuse.sh)[12](#later)",
            "[next](#later)after[simple](https://b.example)",
            "rest",
        ],
    );
}

#[test]
fn bookmarks_name_the_block_they_are_in() {
    let mark = |name| format!(r#"<w:bookmarkStart w:id="1" w:name="{name}"/>"#);
    let body = [
        paragraph("", "zero"),
        mark("between"),
        format!("<w:p>{}<w:r><w:t>one</w:t></w:r></w:p>", mark("inside")),
        format!(
            "<w:tbl><w:tr><w:tc><w:p>{}<w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc/></w:tr></w:tbl>",
            mark("cell")
        ),
        mark("end"),
    ];
    let section = section(&body.concat());
    let mut anchors: Vec<_> = section.anchors.iter().collect();
    anchors.sort();
    let expected = [("between", 1), ("cell", 2), ("end", 2), ("inside", 1)];
    assert_eq!(anchors.len(), expected.len());
    for ((name, block), expected) in anchors.into_iter().zip(expected) {
        assert_eq!((name.as_str(), *block), expected);
    }
}

#[test]
fn lists_nest_and_count_like_word() {
    let body = [
        paragraph(r#"<w:pStyle w:val="ListBullet"/>"#, "from the style"),
        item(1, 1, "deeper"),
        item(2, 0, "one"),
        item(2, 1, "a"),
        item(2, 1, "b"),
        item(2, 2, "four"),
        item(2, 1, ""),
        item(2, 1, "d"),
        paragraph("", "between"),
        item(2, 0, "two"),
        item(2, 1, "a again"),
        item(3, 0, "seven"),
        item(3, 0, "eight"),
        item(0, 0, "no list"),
        item(99, 0, "unknown list"),
    ];
    check(
        &body.concat(),
        &[
            "- from the style",
            "  - deeper",
            "1. one",
            "  a) a",
            "  b) b",
            "    1.b.IV four",
            "  d) d",
            "between",
            "2. two",
            "  a) a again",
            "7. seven",
            "8. eight",
            "no list",
            "unknown list",
        ],
    );
}

#[test]
fn list_styles_nest_by_their_name() {
    let styled =
        |style: &str, text: &str| paragraph(&format!(r#"<w:pStyle w:val="{style}"/>"#), text);
    let body = [
        styled("ListBullet", "one"),
        styled("ListBullet2", "deeper"),
        styled("Remark", "based on it"),
        styled("ListNumber3", "deepest"),
        styled("ListNumber2", "based on a deeper one"),
        styled("ListNumber", "based on both"),
        styled("ListBullet", "two"),
        paragraph("", "between"),
        styled("ListBullet2", "nothing above it"),
    ];
    check(
        &body.concat(),
        &[
            "- one",
            "  - deeper",
            "  - based on it",
            "    1. deepest",
            "  2. based on a deeper one",
            "3. based on both",
            "- two",
            "between",
            "- nothing above it",
        ],
    );
}

#[test]
fn numbered_headings_carry_their_number() {
    let properties = r#"<w:outlineLvl w:val="0"/><w:numPr><w:numId w:val="2"/></w:numPr>"#;
    let body = [
        paragraph(properties, "Scope"),
        paragraph(properties, ""),
        paragraph(properties, "Terms"),
    ];
    check(&body.concat(), &["# 1. Scope", "# 3. Terms"]);
}

#[test]
fn tables_line_up_and_mark_their_header() {
    let cell = |properties, text: &str| {
        format!(
            "<w:tc><w:tcPr>{properties}</w:tcPr>{}</w:tc>",
            paragraph("", text)
        )
    };
    let row = |properties, cells: &[String]| {
        format!(
            "<w:tr><w:trPr>{properties}</w:trPr>{}</w:tr>",
            cells.concat()
        )
    };
    let rows = [
        row(
            "",
            &[cell("", "Name"), cell("", "Amount"), cell("", "Note")],
        ),
        row(
            "",
            &[cell(r#"<w:gridSpan w:val="2"/>"#, "wide"), cell("", "x")],
        ),
        row("<w:del/>", &[cell("", "deleted")]),
        row(
            r#"<w:gridBefore w:val="1"/>"#,
            &[cell("", "1"), cell("", "2")],
        ),
    ];
    let styled = format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="Grid"/><w:tblLook w:val="04A0"/></w:tblPr>{}</w:tbl>"#,
        rows.concat()
    );
    check(
        &styled,
        &["|Name|Amount|Note| header", "|wide||x|", "||1|2|"],
    );
    let marked = format!(
        "<w:tbl>{}{}</w:tbl>",
        row("<w:tblHeader/>", &[cell("", "a"), cell("", "b")]),
        row("", &[cell("", "1"), cell("", "2")])
    );
    check(&marked, &["|a|b| header", "|1|2|"]);
}

#[test]
fn cells_keep_lists_and_breaks_and_a_cell_across_the_table_is_text() {
    let cell = [paragraph("", "Steps"), item(2, 0, "one"), item(1, 0, "dot")].concat();
    let table = |cells: &str| format!("<w:tbl><w:tr>{cells}</w:tr></w:tbl>");
    check(
        &table(&format!("<w:tc>{cell}</w:tc><w:tc><w:p/></w:tc>")),
        &["|Steps⏎1. one⏎• dot||"],
    );
    check(
        &table(&format!("<w:tc>{cell}</w:tc>")),
        &["Steps", "1. one", "- dot"],
    );
    let title = |text| {
        let properties = r#"<w:tcPr><w:gridSpan w:val="2"/></w:tcPr>"#;
        format!("<w:tc>{properties}{}</w:tc>", paragraph("", text))
    };
    let cell = |text| format!("<w:tc>{}</w:tc>", paragraph("", text));
    let rows = [
        title("First part"),
        [cell("a"), cell("b")].concat(),
        title("Second part"),
        [cell("c"), cell("d")].concat(),
        cell("short"),
    ];
    check(
        &format!("<w:tbl><w:tr>{}</w:tr></w:tbl>", rows.join("</w:tr><w:tr>")),
        &["First part", "|a|b|", "Second part", "|c|d|", "|short|"],
    );
}

#[test]
fn pictures_come_from_inside_the_file() {
    let picture = |id, extent| {
        format!(
            r#"<w:r><w:drawing><wp:inline>{extent}<wp:docPr id="1" name="Picture 1" descr="A cat"/>
            <a:graphic><a:blip r:embed="{id}"/></a:graphic></wp:inline></w:drawing></w:r>"#
        )
    };
    let size = r#"<wp:extent cx="1905000" cy="952500"/>"#;
    let body = format!(
        "<w:p>{}{}{}{}</w:p>",
        picture("photo", size),
        picture("remote", ""),
        picture("escape", ""),
        picture("missing", ""),
    );
    let document = document(&body);
    let section = document.section(0).unwrap();
    assert_eq!(
        outline(&section),
        "![A cat](word/media/photo.png, 200x100)![A cat](https://example.com/pixel.png)"
    );
    assert_eq!(
        document.image("word/media/photo.png").unwrap(),
        b"not really a picture"
    );
    assert!(document.image("https://example.com/pixel.png").is_err());
}

#[test]
fn text_boxes_follow_their_paragraph() {
    let content = paragraph("", "in the box");
    let shape = format!(
        "<w:r><mc:AlternateContent>
            <mc:Choice><w:drawing><wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx></w:drawing></mc:Choice>
            <mc:Fallback><w:pict><w:txbxContent>{content}</w:txbxContent></w:pict></mc:Fallback>
        </mc:AlternateContent></w:r>"
    );
    check(
        &format!("<w:p><w:r><w:t>before </w:t></w:r>{shape}<w:r><w:t>after</w:t></w:r></w:p>"),
        &["before after", "in the box"],
    );
}

#[test]
fn tracked_changes_read_as_accepted() {
    let run = |name, text| format!("<w:r><w:{name}>{text}</w:{name}></w:r>");
    let body = format!(
        "<w:p><w:ins>{}</w:ins><w:del>{}</w:del><w:moveFrom>{}</w:moveFrom><w:moveTo>{}</w:moveTo></w:p>
        <w:sdt><w:sdtPr><w:alias w:val=\"x\"/></w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt>",
        run("t", "added "),
        run("delText", "removed"),
        run("t", "old place"),
        run("t", "new place"),
        paragraph("", "in a form control"),
    );
    check(&body, &["added new place", "in a form control"]);
}

#[test]
fn a_document_needs_only_its_main_part() {
    let root = rels(&[("a", "officeDocument", "/doc.xml")]);
    let paragraph = paragraph(r#"<w:pStyle w:val="Title"/>"#, "Alone");
    let main = format!("<w:document><w:body>{paragraph}</w:body></w:document>");
    let document = open_text(Format::Word, &[("_rels/.rels", &root), ("doc.xml", &main)]);
    assert_eq!(outline(&document.section(0).unwrap()), "Alone");
    assert_eq!(document.section_count(), 1);
    assert!(document.contents().is_empty());
}
