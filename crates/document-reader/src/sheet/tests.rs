use crate::{
    Align, Document, Error, Format, Sheet, Workbook,
    test_support::{open, rels},
};
use std::sync::Arc;

const STYLES: &str = r#"<styleSheet>
    <numFmts count="1"><numFmt numFmtId="164" formatCode="&quot;$&quot;#,##0.00"/></numFmts>
    <cellStyleXfs><xf numFmtId="9"/></cellStyleXfs>
    <cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/>
        <xf numFmtId="0"><alignment horizontal="center"/></xf><xf numFmtId="10"/></cellXfs>
    <cellStyles><cellStyle name="Normal" xfId="0"/></cellStyles>
</styleSheet>"#;

const STRINGS: &str = r#"<sst><si><t>Name</t></si>
    <si><r><rPr><b/></rPr><t xml:space="preserve">Rich </t></r><r><t>text</t></r></si>
    <si><t>東京</t><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si>
    <si><t>two_x000D_
lines</t></si></sst>"#;

/// A workbook with this content in its first sheet.
fn workbook(properties: &str, sheet: &str) -> Arc<Workbook> {
    let root = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let links = rels(&[
        ("one", "worksheet", "worksheets/sheet1.xml"),
        ("two", "worksheet", "/xl/worksheets/sheet2.xml"),
        ("chart", "chartsheet", "chartsheets/sheet1.xml"),
        ("styles", "styles", "styles.xml"),
        ("strings", "sharedStrings", "sharedStrings.xml"),
    ]);
    let main = format!(
        r#"<workbook>{properties}<sheets><sheet name="Secret" state="hidden" r:id="two"/>
            <sheet name="Q1 &amp; Q2" r:id="one"/><sheet name="Chart" r:id="chart"/>
            <sheet name="Other" r:id="two"/><sheet name="Gone" r:id="none"/></sheets></workbook>"#
    );
    let sheet = format!("<worksheet>{sheet}</worksheet>");
    let parts = [
        ("_rels/.rels", root.as_str()),
        ("xl/_rels/workbook.xml.rels", &links),
        ("xl/workbook.xml", &main),
        ("xl/worksheets/sheet1.xml", &sheet),
        (
            "xl/worksheets/sheet2.xml",
            "<worksheet><sheetData/></worksheet>",
        ),
        ("xl/styles.xml", STYLES),
        ("xl/sharedStrings.xml", STRINGS),
    ];
    match open(Format::Excel, &parts) {
        Ok(Document::Workbook(workbook)) => workbook,
        Ok(Document::Text(_)) => panic!("text"),
        Err(error) => panic!("{error:?}"),
    }
}

fn sheet(content: &str) -> Sheet {
    workbook("", content).sheet(0).unwrap()
}

/// Every row that shows something, as `3: B=text`.
fn cells(sheet: &Sheet) -> Vec<String> {
    let rows = sheet.rows.iter().filter(|row| !row.cells.is_empty());
    rows.map(|row| {
        let cells = row.cells.iter().map(|cell| {
            let name = &sheet.columns[cell.column].name;
            format!(" {name}={}", cell.text)
        });
        format!("{}:{}", row.number, cells.collect::<String>())
    })
    .collect()
}

#[test]
fn only_sheets_that_show_get_a_tab() {
    let workbook = workbook("", "<sheetData/>");
    let names: Vec<&str> = workbook.sheet_names().collect();
    assert_eq!(names, ["Q1 & Q2", "Other"]);
    let empty = workbook.sheet(1).unwrap();
    assert!(empty.rows.is_empty() && empty.columns.is_empty() && !empty.truncated);
}

#[test]
fn cells_show_what_their_type_and_format_say() {
    let sheet = sheet(
        r#"<sheetData>
        <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c>
            <c r="D1" t="s"><v>3</v></c><c r="E1" t="s"><v>99</v></c></row>
        <row r="2"><c r="A2"><v>45351</v></c><c r="B2" s="1"><v>45351</v></c>
            <c r="C2" s="2"><v>1234.5</v></c><c r="D2" s="4"><v>0.125</v></c><c r="E2" s="99"><v>1.10</v></c></row>
        <row r="3"><c r="A3" t="b"><v>1</v></c><c r="B3" t="b"><v>0</v></c><c r="C3" t="e"><v>#N/A</v></c>
            <c r="D3" t="inlineStr"><is><t>inline</t></is></c><c r="E3" t="n"><v>twelve</v></c></row>
        <row r="4"><c r="A4"><f>SUM(A1:A3)</f><v>6</v></c><c r="B4" t="str"><f>A1&amp;"!"</f><v>Name!</v></c>
            <c r="C4"><f>NOW()</f><v></v></c><c r="D4" t="str"><f>""</f><v></v></c><c r="E4" s="1"/></row>
        </sheetData>"#,
    );
    assert_eq!(
        cells(&sheet),
        [
            "1: A=Name B=Rich text C=東京 D=two\nlines E=…",
            "2: A=45351 B=2024-02-29 C=$1,234.50 D=12.50% E=1.1",
            "3: A=TRUE B=FALSE C=#N/A D=inline E=twelve",
            "4: A=6 B=Name! C==NOW()",
        ]
    );
}

#[test]
fn values_line_up_by_kind_unless_the_style_says_otherwise() {
    let sheet = sheet(
        r#"<sheetData><row><c><v>1</v></c><c t="str"><v>text</v></c><c t="b"><v>1</v></c>
            <c s="3"><v>1</v></c></row></sheetData>"#,
    );
    let sides: Vec<Align> = sheet.rows[0].cells.iter().map(|cell| cell.align).collect();
    assert_eq!(
        sides,
        [Align::Right, Align::Left, Align::Center, Align::Center]
    );
}

#[test]
fn a_workbook_can_count_days_from_1904() {
    let content = r#"<sheetData><row><c s="1"><v>0</v></c></row></sheetData>"#;
    let sheet = workbook(r#"<workbookPr date1904="1"/>"#, content).sheet(0);
    assert_eq!(cells(&sheet.unwrap()), ["1: A=1904-01-01"]);
}

#[test]
fn empty_rows_are_filled_in_and_hidden_ones_left_out() {
    let sheet = sheet(
        r#"<cols><col min="2" max="2" width="20" customWidth="1"/><col min="3" max="3" hidden="1"/>
            <col min="0" max="9" width="1"/><col min="5" max="16384" width="NaN"/></cols>
        <sheetData>
        <row r="2"><c r="A2"><v>1</v></c><c r="C2"><v>2</v></c><c r="D2" t="str"><v>a text of 24 characters </v></c></row>
        <row r="3" hidden="1"><c r="A3"><v>3</v></c></row>
        <row r="6"><c r="D6"><v>5</v></c><c r="B6"><v>4</v></c><c r="B6"><v>again</v></c></row>
        <row r="4"><c r="A4"><v>out of order</v></c></row>
        <row r="9"/><row r="1048576"/>
        </sheetData>"#,
    );
    assert_eq!(
        cells(&sheet),
        [
            "2: A=1 D=a text of 24 characters ",
            "6: B=4 D=5",
            "7: A=out of order"
        ]
    );
    let numbers: Vec<usize> = sheet.rows.iter().map(|row| row.number).collect();
    assert_eq!(numbers, [1, 2, 4, 5, 6, 7]);
    let columns: Vec<_> = sheet
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column.width))
        .collect();
    assert_eq!(columns, [("A", 8.43), ("B", 20.0), ("D", 24.0)]);
    assert!(!sheet.truncated);
}

#[test]
fn a_column_is_never_too_narrow_for_its_numbers() {
    let sheet = sheet(
        r#"<cols><col min="1" max="2" width="4"/></cols><sheetData><row>
            <c s="2"><v>1234567.5</v></c><c t="str"><v>a text can be cut</v></c></row></sheetData>"#,
    );
    let widths: Vec<f32> = sheet.columns.iter().map(|column| column.width).collect();
    assert_eq!(widths, ["$1,234,567.50".len() as f32, 4.0]);
}

#[test]
fn titles_run_on_instead_of_widening_their_column() {
    let text = |text: &str| format!(r#"<c t="str"><v>{text}</v></c>"#);
    let row = |cells: &[&str]| {
        let cells = cells.iter().map(|cell| text(cell));
        format!("<row>{}</row>", cells.collect::<String>())
    };
    let sheet = sheet(&format!(
        r#"<cols><col min="3" max="3" hidden="1"/></cols><sheetData>
        <row><c s="3" t="str"><v>A title in the middle of the table</v></c></row>{}{}{}</sheetData>
        <mergeCells><mergeCell ref="A1:E1"/><mergeCell ref="B2:C2"/><mergeCell ref="D3:XFD3"/>
        <mergeCell ref="E3:A3"/><mergeCell ref="A9:B9"/><mergeCell ref="A3"/><mergeCell ref=":"/></mergeCells>"#,
        row(&["Item", "Cost", "hidden", "Due", "Note"]),
        row(&["Dredging", "12", "hidden", "May", "Done"]),
        row(&["A remark that stands below the table and is long"]),
    ));
    let spans = |row: usize| -> Vec<usize> {
        let cells = sheet.rows[row].cells.iter();
        cells.map(|cell| cell.span).collect()
    };
    assert_eq!(spans(0), [4]);
    assert_eq!(spans(1), [1, 1, 1, 1]);
    assert_eq!(spans(2), [1, 1, 2, 1]);
    // The remark counts as 40 characters, and three usual columns follow.
    let widths: Vec<f32> = sheet.columns.iter().map(|column| column.width).collect();
    assert!((widths[0] - (40.0 - 3.0 * 8.43)).abs() < 0.01, "{widths:?}");
    assert_eq!(widths[1..], [8.43; 3]);
}

#[test]
fn a_header_over_merged_columns_fits_them() {
    let sheet = sheet(
        r#"<cols><col min="4" max="4" width="5"/></cols><sheetData>
        <row><c t="str"><v>Paid in the second half</v></c><c r="C1" t="str"><v>Left</v></c>
            <c r="D1" t="str"><v>Checked and signed by</v></c></row></sheetData>
        <mergeCells><mergeCell ref="A1:B1"/><mergeCell ref="D1:E1"/></mergeCells>"#,
    );
    let widths: Vec<f32> = sheet.columns.iter().map(|column| column.width).collect();
    let header = "Paid in the second half".len() as f32;
    // The last one has a width, which stays as it is.
    assert_eq!(widths, [header - 8.43, 8.43, 8.43, 5.0]);
}

#[test]
fn a_large_sheet_shows_its_beginning() {
    let row = |number: usize| format!(r#"<row r="{number}"><c><v>{number}</v></c></row>"#);
    let long = |rows: usize| {
        let rows = (1..=rows).map(row).collect::<String>();
        sheet(&format!("<sheetData>{rows}</sheetData>"))
    };
    let full = long(10_000);
    assert_eq!((full.rows.len(), full.truncated), (10_000, false));
    let cut = long(10_001);
    assert_eq!((cut.rows.len(), cut.truncated), (10_000, true));

    let wide = sheet(r#"<sheetData><row><c r="IV1"><v>256</v></c><c r="IW1"/></row></sheetData>"#);
    assert_eq!((wide.columns.len(), wide.truncated), (256, false));
    let wider = sheet(
        r#"<sheetData><row><c r="A1"><v>1</v></c><c r="IW1"><v>257</v></c><c r="ZZZZZZZZ1"><v>1</v></c></row></sheetData>"#,
    );
    assert_eq!((wider.columns.len(), wider.truncated), (1, true));

    let cells = r#"<c><v>1</v></c>"#.repeat(256);
    let rows = format!("<row>{cells}</row>").repeat(2_000);
    let many = sheet(&format!("<sheetData>{rows}</sheetData>"));
    assert_eq!((many.rows.len(), many.truncated), (1_954, true));
}

#[test]
fn a_long_text_is_cut() {
    let text = "é".repeat(5_000);
    let sheet = sheet(&format!(
        r#"<sheetData><row><c t="str"><v>{text}</v></c></row></sheetData>"#
    ));
    let shown = &sheet.rows[0].cells[0].text;
    assert_eq!(shown.chars().count(), 1_001);
    assert!(shown.ends_with("é…"));
    assert_eq!(sheet.columns[0].width, 40.0);
}

#[test]
fn a_workbook_without_sheets_is_damaged() {
    let root = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    for main in ["<workbook/>", "<workbook><sheets/></workbook>"] {
        let parts = [("_rels/.rels", root.as_str()), ("xl/workbook.xml", main)];
        assert!(matches!(
            open(Format::Excel, &parts),
            Err(Error::Damaged(_))
        ));
    }
}
