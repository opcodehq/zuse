use crate::{
    ContentsEntry, Document, Error, Format, TextDocument,
    test_support::{open, open_text, outline},
};
use std::sync::Arc;

const CONTAINER: &str = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
    <rootfiles><rootfile full-path="OEBPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

/// A book with these files, all of them chapters in this order except for
/// the ones that don't end in `.xhtml`.
fn parts<'a>(files: &[(&'a str, &'a str)], manifest: &str) -> Vec<(String, String)> {
    let chapters: Vec<&str> = files
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| name.ends_with(".xhtml"))
        .collect();
    let items = chapters.iter().map(|name| {
        format!(r#"<item id="{name}" href="{name}" media-type="application/xhtml+xml"/>"#)
    });
    let spine = chapters
        .iter()
        .map(|name| format!(r#"<itemref idref="{name}"/>"#));
    let book = format!(
        r#"<package><manifest>{}{manifest}</manifest><spine>{}</spine></package>"#,
        items.collect::<String>(),
        spine.collect::<String>()
    );
    let mut parts = vec![
        ("mimetype".to_owned(), "application/epub+zip".to_owned()),
        ("META-INF/container.xml".to_owned(), CONTAINER.to_owned()),
        ("OEBPS/book.opf".to_owned(), book),
    ];
    parts.extend(
        files
            .iter()
            .map(|(name, content)| (format!("OEBPS/{name}"), content.to_string())),
    );
    parts
}

fn borrowed(parts: &[(String, String)]) -> Vec<(&str, &str)> {
    parts
        .iter()
        .map(|(name, content)| (name.as_str(), content.as_str()))
        .collect()
}

fn book(files: &[(&str, &str)], manifest: &str) -> Arc<TextDocument> {
    open_text(Format::Epub, &borrowed(&parts(files, manifest)))
}

/// Checks a page with this body, in a book that also has a picture.
#[track_caller]
fn check(body: &str, expected: &[&str]) {
    let page = format!("<html><head><title>Title</title></head><body>{body}</body></html>");
    let files = [("one.xhtml", page.as_str()), ("img/a b.png", "picture")];
    let section = book(&files, "").section(0).unwrap();
    assert_eq!(outline(&section), expected.join("\n"));
}

fn entry(title: &str, depth: usize, section: usize, anchor: Option<&str>) -> ContentsEntry {
    ContentsEntry {
        title: title.into(),
        depth,
        section,
        anchor: anchor.map(str::to_owned),
    }
}

#[test]
fn text_reads_as_a_page_shows_it() {
    check(
        r#"<h1>Down the
             <em>Rabbit</em> Hole</h1>
        loose text
        <p>Alice was <i>beginning</i> to get <b>very <i>tired</i></b>&nbsp;of&#160;sitting &mdash; so<br/>she left.</p>
        <p>   </p>
        <div><div>inner</div> tail <span>end</span></div>
        <p><u>u</u><del>d</del><code>c</code> H<sub>2</sub>O x<sup>2</sup> <q>said</q> <ruby>字<rp>(</rp><rt>zi</rt><rp>)</rp></ruby></p>
        <p><math alttext="no text"><mi>x</mi><mo>=</mo><mn>1</mn></math>,
            <math alttext="a over b"><mfrac><mi>a</mi><mi>b</mi></mfrac></math></p>
        <hr/>
        <script>alert(1)</script><style>p { color: red }</style><p hidden="">not here</p>"#,
        &[
            "# Down the /Rabbit/ Hole",
            "loose text",
            "Alice was /beginning/ to get *very */*tired*/\u{a0}of\u{a0}sitting — so⏎she left.",
            "inner",
            "tail end",
            "_u_~d~`c` H₂O x² “said” 字(zi)",
            "x=1, a over b",
            "---",
        ],
    );
}

#[test]
fn lists_and_quotes_nest() {
    check(
        r#"<ul><li>dot<ol type="a" start="3"><li>c</li><li><p>d</p><p>more</p></li></ol></li><li/></ul>
        <ol><li value="5">five</li><li>six</li><ol type="I"><li>loose</li></ol></ol>
        <blockquote><p>said</p><footer>who</footer></blockquote>
        <dl><dt>term</dt><dd>meaning</dd></dl>
        <pre>
  fn main() {
  }
</pre>"#,
        &[
            "- dot",
            "  c. c",
            "  d. d",
            "    more",
            "- ",
            "5. five",
            "6. six",
            "  I. loose",
            "> said",
            "> who",
            "*term*",
            "meaning",
            "```  fn main() {\n  }```",
        ],
    );
}

#[test]
fn tables_make_room_for_cells_that_span() {
    check(
        r#"<table><caption>Sizes</caption>
            <thead><tr><th>A</th><th colspan="2">B</th></tr></thead>
            <tbody><tr><td rowspan="2">tall</td><td>1</td><td rowspan="2">right</td></tr>
            <tr><td>2</td></tr><tr><td>3</td></tr></tbody></table>
        <table><tr><td><p>framed</p><p>text</p></td></tr></table>
        <table><tr><th>row head</th><td>1</td></tr></table>"#,
        &[
            "Sizes",
            "|A|B|| header",
            "|tall|1|right|",
            "||2||",
            "|3|",
            "> framed",
            "> text",
            "|*row head*|1|",
        ],
    );
}

#[test]
fn pictures_and_links_resolve_inside_the_book() {
    check(
        r##"<p id="top"><img src="img/a%20b.png" alt="A" width="20" height="10px"/>
        <svg><image xlink:href="img/a%20b.png"/></svg>
        <img src="missing.png" alt="words instead"/><img src="../../etc/passwd" alt=""/>
        <img src="https://example.com/pixel.png" alt="web"/></p>
        <p><a href="#top">here</a> <a href="one.xhtml#top">here too</a> <a href="one.xhtml">page</a>
        <a href="https://zuse.sh">web</a> <a href="javascript:x()">script</a> <a href="gone.xhtml">gone</a></p>"##,
        &[
            concat!(
                "![A](OEBPS/img/a b.png, 20x10) ![](OEBPS/img/a b.png) words instead ",
                "![web](https://example.com/pixel.png)"
            ),
            concat!(
                "[here](#top) [here too](#top) [page](OEBPS/one.xhtml) ",
                "[web](https://zuse.sh) script gone"
            ),
        ],
    );
}

#[test]
fn emphasis_can_come_from_the_stylesheet() {
    let page = r#"<html><head><link rel="stylesheet" href="css/book.css"/>
        <style>.gone { display: none }</style></head>
        <body><p class="c">centered</p><p>a <span class="i">b</span> <em class="n">c</em></p>
        <span class="block">own line</span><p class="gone">hidden</p></body></html>"#;
    let css = ".i { font-style: italic } .n { font-style: normal } .c { text-align: center }
        .block { display: block }";
    let section = book(&[("one.xhtml", page), ("css/book.css", css)], "")
        .section(0)
        .unwrap();
    assert_eq!(outline(&section), "centered\na /b/ c\nown line");
    assert!(section.tree.blocks[0].centered);
    assert!(!section.tree.blocks[1].centered);
}

#[test]
fn lists_can_go_without_marks() {
    check(
        r#"<nav><ol><li><a href="one.xhtml">1 One</a><ol><li>1.1 Two</li></ol></li></ol></nav>
        <ol style="list-style: none"><li>a</li><li style="list-style-type: decimal">b</li></ol>"#,
        &[" [1 One](OEBPS/one.xhtml)", "   1.1 Two", " a", "2. b"],
    );
}

#[test]
fn a_chapter_can_be_a_picture() {
    let files = [
        ("one.xhtml", "<p>1</p>"),
        ("page.JPG", "photo"),
        ("page.svg", "<svg><image xlink:href='page.JPG'/></svg>"),
        ("art.svg", "<svg><path d='M0 0'/></svg>"),
    ];
    let mut parts = parts(&files, "");
    let (_, package) = parts
        .iter_mut()
        .find(|(name, _)| name == "OEBPS/book.opf")
        .unwrap();
    for name in ["page.JPG", "page.svg", "art.svg"] {
        let item = format!(r#"<manifest><item id="{name}" href="{name}"/>"#);
        *package = package.replace("<manifest>", &item);
        *package = package.replace("</spine>", &format!(r#"<itemref idref="{name}"/></spine>"#));
    }
    let book = open_text(Format::Epub, &borrowed(&parts));
    let pages: Vec<String> = (1..4).map(|i| outline(&book.section(i).unwrap())).collect();
    assert_eq!(
        pages,
        [
            "![](OEBPS/page.JPG)",
            "![](OEBPS/page.JPG)",
            "![](OEBPS/art.svg)"
        ]
    );
}

#[test]
fn pages_written_like_web_pages_are_repaired() {
    check(
        "<p>one<br>two <img src=img/a%20b.png alt=x> & three <b>bold</p><p>AT&T &unknown;</p></div><ul><li>a<li>b</ul>",
        &[
            "one⏎two ![x](OEBPS/img/a b.png) & three *bold*",
            "AT&T &unknown;",
            "- a",
            "  b",
        ],
    );
}

#[test]
fn contents_come_from_the_navigation_page() {
    let navigation = r##"<html><body><nav epub:type="landmarks"><ol><li><a href="two.xhtml">Start</a></li></ol></nav>
        <section><nav epub:type="toc"><h2>Contents</h2><ol>
            <li><a href="one.xhtml">One</a></li>
            <li><span>Part  Two</span><ol>
                <li><a href="two.xhtml#a%20b"><b>Two</b> A</a></li>
                <li><a href="elsewhere.xhtml">Nowhere</a></li>
            </ol></li>
        </ol></nav></section></body></html>"##;
    let files = [
        ("one.xhtml", "<p>1</p>"),
        ("two.xhtml", r#"<h2 id="a b">2</h2>"#),
        ("nav.html", navigation),
    ];
    let book = book(&files, r#"<item id="n" href="nav.html" properties="nav"/>"#);
    assert_eq!(
        book.contents(),
        [
            entry("One", 0, 0, None),
            entry("Part Two", 0, 1, Some("a b")),
            entry("Two A", 1, 1, Some("a b")),
        ]
    );
    assert_eq!(book.section_count(), 2);
    assert_eq!(book.section_at("OEBPS/two.xhtml"), Some(1));
    assert_eq!(book.section(1).unwrap().anchors["a b"], 0);
}

#[test]
fn contents_of_older_books_come_from_their_own_file() {
    let ncx = r#"<ncx><navMap>
        <navPoint><navLabel><text>One</text></navLabel><content src="one.xhtml"/>
            <navPoint><navLabel><text>One B</text></navLabel><content src="one.xhtml#b"/></navPoint>
        </navPoint></navMap></ncx>"#;
    let files = [("one.xhtml", "<p>1</p>"), ("toc.ncx", ncx)];
    let manifest = r#"<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>"#;
    assert_eq!(
        book(&files, manifest).contents(),
        [entry("One", 0, 0, None), entry("One B", 1, 0, Some("b"))]
    );
}

#[test]
fn a_book_without_contents_numbers_its_chapters() {
    let files = [("one.xhtml", "<p>1</p>"), ("two.xhtml", "<p>2</p>")];
    let broken = r#"<item id="n" href="nav.html" properties="nav"/>"#;
    assert_eq!(
        book(&files, broken).contents(),
        [
            entry("Chapter 1", 0, 0, None),
            entry("Chapter 2", 0, 1, None)
        ]
    );
}

#[test]
fn protected_books_say_so_but_scrambled_fonts_do_not_matter() {
    let encryption = |method: &str, part: &str| {
        format!(
            r#"<encryption><EncryptedData><EncryptionMethod Algorithm="{method}"/>
            <CipherData><CipherReference URI="{part}"/></CipherData></EncryptedData></encryption>"#
        )
    };
    let open_with = |encryption: &str| {
        let mut parts = parts(&[("one.xhtml", "<p>1</p>")], "");
        parts.push(("META-INF/encryption.xml".into(), encryption.into()));
        open(Format::Epub, &borrowed(&parts))
    };
    let aes = "http://www.w3.org/2001/04/xmlenc#aes256-cbc";
    let font = "http://www.idpf.org/2008/embedding";
    assert!(matches!(
        open_with(&encryption(aes, "OEBPS/one.xhtml")),
        Err(Error::Protected)
    ));
    assert!(open_with(&encryption(font, "OEBPS/one.xhtml")).is_ok());
    assert!(open_with(&encryption(aes, "OEBPS/font.otf")).is_ok());
}

#[test]
fn a_book_without_chapters_is_damaged() {
    for parts in [
        parts(&[], ""),
        vec![("META-INF/container.xml".into(), CONTAINER.into())],
        vec![("META-INF/container.xml".into(), "<container/>".into())],
        vec![("mimetype".into(), "application/epub+zip".into())],
    ] {
        let result = open(Format::Epub, &borrowed(&parts));
        assert!(matches!(result, Err(Error::Damaged(_))));
    }
}

#[test]
fn chapters_open_on_their_own() {
    let mut parts = parts(&[("one.xhtml", "<p>1</p>"), ("two.xhtml", "<p>2</p>")], "");
    parts.retain(|(name, _)| name != "OEBPS/one.xhtml");
    let Ok(Document::Text(book)) = open(Format::Epub, &borrowed(&parts)) else {
        panic!("a book with one chapter missing still opens");
    };
    assert_eq!(book.section_count(), 1);
    assert_eq!(outline(&book.section(0).unwrap()), "2");
}
