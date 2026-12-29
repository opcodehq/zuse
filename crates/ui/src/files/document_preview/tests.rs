use super::*;
use gpui::{TestAppContext, VisualTestContext};
use std::{
    io::{Cursor, Write},
    sync::Arc,
};

fn archive(parts: &[(&str, &[u8])]) -> Source {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(content).unwrap();
    }
    Source::Embedded(Arc::new(writer.finish().unwrap().into_inner()))
}

fn relationships(entries: &[(&str, &str, &str)]) -> String {
    let entries = entries.iter().map(|(id, kind, target)| {
        format!(r#"<Relationship Id="{id}" Type="x/{kind}" Target="{target}"/>"#)
    });
    format!(
        "<Relationships>{}</Relationships>",
        entries.collect::<String>()
    )
}

/// A book whose chapters have these bodies.
fn book(chapters: &[&str]) -> Source {
    let names: Vec<String> = (0..chapters.len()).map(|i| format!("{i}.xhtml")).collect();
    let items = names
        .iter()
        .map(|name| format!(r#"<item id="{name}" href="{name}"/>"#));
    let spine = names
        .iter()
        .map(|name| format!(r#"<itemref idref="{name}"/>"#));
    let package = format!(
        r#"<package><manifest>{}</manifest><spine>{}</spine></package>"#,
        items.collect::<String>(),
        spine.collect::<String>()
    );
    let container = br#"<container><rootfile full-path="book.opf"/></container>"#;
    let mut parts: Vec<(&str, &[u8])> = vec![
        ("META-INF/container.xml", container),
        ("book.opf", package.as_bytes()),
    ];
    for (name, chapter) in names.iter().zip(chapters) {
        parts.push((name, chapter.as_bytes()));
    }
    archive(&parts)
}

/// A workbook with this many rows in each of its sheets.
fn workbook(sheets: &[usize]) -> Source {
    let root = relationships(&[("a", "officeDocument", "book.xml")]);
    let names: Vec<String> = (0..sheets.len()).map(|i| format!("sheet{i}")).collect();
    let tabs = names
        .iter()
        .map(|name| format!(r#"<sheet name="{name}" id="{name}"/>"#));
    let main = format!(
        "<workbook><sheets>{}</sheets></workbook>",
        tabs.collect::<String>()
    );
    let files: Vec<String> = names.iter().map(|name| format!("{name}.xml")).collect();
    let links = files.iter().zip(&names);
    let links: Vec<_> = links
        .map(|(file, name)| (name.as_str(), "worksheet", file.as_str()))
        .collect();
    let links = relationships(&links);
    let contents: Vec<String> = sheets
        .iter()
        .map(|rows| {
            let row = "<row><c><v>1</v></c><c t=\"str\"><v>text that runs on</v></c></row>";
            format!("<worksheet>{}</worksheet>", row.repeat(*rows))
        })
        .collect();
    let mut parts: Vec<(&str, &[u8])> = vec![
        ("_rels/.rels", root.as_bytes()),
        ("_rels/book.xml.rels", links.as_bytes()),
        ("book.xml", main.as_bytes()),
    ];
    for (file, content) in files.iter().zip(&contents) {
        parts.push((file, content.as_bytes()));
    }
    archive(&parts)
}

fn open<'a>(
    path: &str,
    source: Source,
    cx: &'a mut TestAppContext,
) -> (Entity<DocumentPreview>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_base::init(cx);
        cx.set_global(Theme::dark());
    });
    let path = path.to_owned();
    let format = Format::of(&path).unwrap();
    let (view, cx) = cx.add_window_view(|window, cx| {
        let view = DocumentPreview::new(path, format, source, Rc::new(|_, _| {}), cx);
        view.focus.focus(window, cx);
        view
    });
    // Draws what the preview asks for, and no more: nobody has touched it yet.
    cx.run_until_parked();
    (view, cx)
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
}

fn press(key: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(key);
    settle(cx);
}

fn page(view: &Entity<DocumentPreview>, cx: &mut VisualTestContext) -> (usize, Option<String>) {
    view.read_with(cx, |view, _| (view.page, view.error.clone()))
}

#[gpui::test]
fn chapters_turn_and_follow_links_between_them(cx: &mut TestAppContext) {
    let long = "<p>line</p>".repeat(100);
    let first = format!("<h1>One</h1>{long}<p><a href='2.xhtml#deep'>on</a></p>");
    let last = format!("<h1>Three</h1>{long}<p id='deep'>deep</p>{long}");
    let source = book(&[&first, "<h1>Two</h1>", &last]);
    let (view, cx) = open("novel.epub", source, cx);
    assert_eq!(page(&view, cx), (0, None));
    press("left", cx);
    assert_eq!(page(&view, cx), (0, None));
    press("right", cx);
    press("right", cx);
    press("right", cx);
    assert_eq!(page(&view, cx), (2, None));

    let top = |view: &DocumentPreview, cx: &App| view.text.read(cx).first_block();
    assert_eq!(view.read_with(cx, top), 0);
    view.update(cx, |view, cx| {
        view.follow("2.xhtml", Some("deep".into()), cx)
    });
    settle(cx);
    assert_eq!(view.read_with(cx, top), 101);
    view.update(cx, |view, cx| view.follow("gone.xhtml", None, cx));
    settle(cx);
    assert_eq!(page(&view, cx), (2, None));
}

/// Opens a book at its list of three chapters.
fn open_contents(cx: &mut TestAppContext) -> (Entity<DocumentPreview>, &mut VisualTestContext) {
    let source = book(&["<h1>One</h1>", "<h1>Two</h1>", "<h1>Three</h1>"]);
    let (view, cx) = open("novel.epub", source, cx);
    // The name of the chapter shows while the pointer is over the page.
    let center = cx.update(|window, _| {
        let size = window.viewport_size();
        gpui::point(size.width / 2., size.height / 2.)
    });
    cx.simulate_mouse_move(center, None, gpui::Modifiers::default());
    settle(cx);
    let title = cx
        .debug_bounds("document-contents")
        .expect("the chapter's name shows");
    cx.simulate_click(title.center(), gpui::Modifiers::default());
    settle(cx);
    (view, cx)
}

#[gpui::test]
fn a_chapter_can_be_chosen_with_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open_contents(cx);
    press("down", cx);
    press("down", cx);
    press("down", cx);
    assert_eq!(page(&view, cx), (0, None));
    press("enter", cx);
    assert_eq!(page(&view, cx), (2, None));
    // The keyboard is back on the page.
    press("left", cx);
    assert_eq!(page(&view, cx), (1, None));
}

#[gpui::test]
fn a_chapter_can_be_chosen_with_the_pointer(cx: &mut TestAppContext) {
    let (view, cx) = open_contents(cx);
    let entry = cx
        .debug_bounds("document-chapter-1")
        .expect("the list shows");
    cx.simulate_click(entry.center(), gpui::Modifiers::default());
    settle(cx);
    assert_eq!(page(&view, cx), (1, None));
}

#[gpui::test]
fn a_preview_put_away_comes_back_at_the_same_place(cx: &mut TestAppContext) {
    let long = "<p>line</p>".repeat(200);
    let (view, cx) = open("novel.epub", book(&["<h1>One</h1>", &long]), cx);
    press("right", cx);
    view.update(cx, |view, cx| {
        view.text
            .update(cx, |text, cx| text.scroll_to_block(120, cx));
    });
    settle(cx);
    view.update(cx, |view, cx| view.suspend(cx));
    settle(cx);
    assert!(view.read_with(cx, |view, _| view.document.is_none()));
    view.update(cx, |view, cx| view.activate(cx));
    settle(cx);
    assert_eq!(page(&view, cx), (1, None));
    assert_eq!(
        view.read_with(cx, |view, cx| view.text.read(cx).first_block()),
        120
    );
}

#[gpui::test]
fn a_file_that_changes_keeps_its_place_until_it_ends_before_it(cx: &mut TestAppContext) {
    let (view, cx) = open("budget.xlsx", workbook(&[5, 5, 5]), cx);
    press("ctrl-pagedown", cx);
    press("ctrl-pagedown", cx);
    assert_eq!(page(&view, cx), (2, None));
    view.update(cx, |view, cx| view.reload_from(workbook(&[5, 5, 9]), cx));
    settle(cx);
    assert_eq!(page(&view, cx), (2, None));
    view.update(cx, |view, cx| view.reload_from(workbook(&[5]), cx));
    settle(cx);
    assert_eq!(page(&view, cx), (0, None));
}

#[gpui::test]
fn a_sheet_shows_its_cells_by_itself(cx: &mut TestAppContext) {
    let (_, cx) = open("budget.xlsx", workbook(&[500]), cx);
    assert!(cx.debug_bounds("sheet-column-0").is_some());
}

#[gpui::test]
fn sheets_switch_by_their_tabs_and_scroll_by_keys(cx: &mut TestAppContext) {
    let (view, cx) = open("budget.xlsx", workbook(&[500, 3]), cx);
    press("end", cx);
    let offset = |view: &DocumentPreview, cx: &App| view.grid.read(cx).offset().y;
    assert!(view.read_with(cx, offset) < px(-5_000.));
    press("home", cx);
    assert_eq!(view.read_with(cx, offset), px(0.));
    press("down", cx);
    assert!(view.read_with(cx, offset) < px(0.));

    let tab = cx
        .debug_bounds("document-sheet-1")
        .expect("two sheets have tabs");
    cx.simulate_click(tab.center(), gpui::Modifiers::default());
    settle(cx);
    assert_eq!(page(&view, cx), (1, None));
    assert_eq!(view.read_with(cx, offset), px(0.));
}

#[gpui::test]
fn a_damaged_file_says_so_and_can_be_read_again(cx: &mut TestAppContext) {
    let junk = Source::Embedded(Arc::new(b"not a document".to_vec()));
    let (view, cx) = open("novel.epub", junk, cx);
    let (_, error) = page(&view, cx);
    assert!(error.unwrap().contains("damaged"));
    let retry = cx
        .debug_bounds("files-document-retry")
        .expect("an error offers Retry");
    // The computer it is on has a good copy by now.
    view.update(cx, |view, _| view.source = book(&["<h1>One</h1>"]));
    cx.simulate_click(retry.center(), gpui::Modifiers::default());
    settle(cx);
    assert_eq!(page(&view, cx), (0, None));
    assert!(view.read_with(cx, |view, _| view.document.is_some()));
}

#[gpui::test]
fn a_removed_file_is_not_read_again(cx: &mut TestAppContext) {
    let (view, cx) = open("novel.epub", book(&["<h1>One</h1>"]), cx);
    view.update(cx, |view, cx| {
        view.deleted(cx);
        view.activate(cx);
    });
    settle(cx);
    assert!(page(&view, cx).1.unwrap().contains("removed"));
}

/// Every picture of a long report shows once it is reached, although they
/// don't all fit in memory.
#[gpui::test]
fn pictures_out_of_view_make_room_for_those_in_view(cx: &mut TestAppContext) {
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(1600, 1200)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let names: Vec<String> = (0..12).map(|index| format!("{index}.png")).collect();
    let body = names.iter().map(|name| {
        format!(
            "<p><img src='{name}' width='400' height='300'/></p><p>{}</p>",
            "text ".repeat(400)
        )
    });
    let page = format!("<body>{}</body>", body.collect::<String>());
    let container = br#"<container><rootfile full-path="book.opf"/></container>"#;
    let package = br#"<package><manifest><item id="a" href="a.xhtml"/></manifest>
        <spine><itemref idref="a"/></spine></package>"#;
    let mut parts: Vec<(&str, &[u8])> = vec![
        ("META-INF/container.xml", container),
        ("book.opf", package),
        ("a.xhtml", page.as_bytes()),
    ];
    parts.extend(
        names
            .iter()
            .map(|name| (name.as_str(), png.get_ref().as_slice())),
    );
    let (view, cx) = open("report.epub", archive(&parts), cx);
    for (index, name) in names.iter().enumerate() {
        view.update(cx, |view, cx| {
            view.text
                .update(cx, |text, cx| text.scroll_to_block(index * 2, cx));
        });
        settle(cx);
        view.read_with(cx, |view, cx| {
            let (state, kept) = view.text.read(cx).image_memory(name);
            assert_eq!(state, Some(Ok(())), "{name}");
            assert!(kept <= 64 << 20, "{kept} bytes with {name}");
        });
    }
}
