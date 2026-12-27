use super::{
    Lines, SensitiveText, editor, hidden_in_rows, hidden_rows, range_in_shortened, set_hidden,
    with_dots,
};
use gpui::{
    AppContext as _, AvailableSpace, Context, Entity, IntoElement, ParentElement as _, Pixels,
    Point, Render, Size, Styled as _, TestAppContext, VisualTestContext, Window, div, size,
};
use gpui_base::input::TextareaState;
use std::ops::Range;

const LINE: &str = "mail jane@example.com now";

fn draw(cx: &mut VisualTestContext, text: SensitiveText) -> (Vec<Range<usize>>, Size<Pixels>) {
    let (layout, hidden) = (text.layout().clone(), text.hidden().clone());
    let space = size(AvailableSpace::MinContent, AvailableSpace::MinContent);
    cx.draw(Point::default(), space, |_, _| text);
    let hidden = hidden.0.borrow().clone();
    (hidden, layout.bounds().size)
}

#[gpui::test]
fn text_is_hidden_only_while_the_mode_is_on_and_keeps_its_size(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let (hidden, shown_size) = draw(cx, SensitiveText::new(LINE));
    assert!(hidden.is_empty());

    cx.update(|_, cx| set_hidden(true, cx));
    let (hidden, hidden_size) = draw(cx, SensitiveText::new(LINE));
    assert_eq!(hidden, [5..21]);
    assert_eq!(hidden_size, shown_size);

    cx.update(|_, cx| set_hidden(false, cx));
    assert!(draw(cx, SensitiveText::new(LINE)).0.is_empty());
}

#[gpui::test]
fn the_caller_can_name_the_parts(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    cx.update(|_, cx| set_hidden(true, cx));
    // Nothing in "4 seats" looks sensitive.
    assert_eq!(draw(cx, SensitiveText::value("4 seats")).0, [0..7]);
    let named = SensitiveText::new(LINE).hiding(vec![0..4]);
    assert_eq!(draw(cx, named).0, [0..4]);
}

#[gpui::test]
fn a_line_of_a_private_key_needs_the_lines_above(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    cx.update(|_, cx| set_hidden(true, cx));
    let line = "bm90IGEga2V5";
    assert!(draw(cx, SensitiveText::new(line)).0.is_empty());
    let above = Lines::below(["-----BEGIN PRIVATE KEY-----"]);
    let part = SensitiveText::new(line).below(above);
    let hidden = part.hidden().clone();
    assert_eq!(draw(cx, part).0, [0..line.len()]);
    assert!(hidden.overlap(&(3..5)) && !hidden.overlap(&(line.len()..99)));
}

#[gpui::test]
fn plain_text_gets_dots(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(with_dots(LINE, cx), LINE);
        set_hidden(true, cx);
        assert_eq!(with_dots(LINE, cx), "mail ••• now");
        assert_eq!(with_dots("nothing here", cx), "nothing here");
    });
}

#[gpui::test]
fn a_full_row_goes_on_in_the_next(cx: &mut TestAppContext) {
    // Cut every 20 characters; the program indents what goes on.
    let rows = ["KEY=sk-proj-a1B2c3D4", "  e5F6g7H8 is it", "a1B2c3D4e5F6"];
    cx.update(|cx| {
        assert!(hidden_in_rows(&rows, 20, cx).concat().is_empty());
        set_hidden(true, cx);
        let hidden = hidden_in_rows(&rows, 20, cx);
        assert_eq!(hidden, [vec![4..20], vec![2..10], vec![]]);
    });
}

#[test]
fn a_part_is_found_again_in_a_shortened_text() {
    let text = "key sk-abcdef for jane";
    let key = 4..13;
    let part = |shown: &str, range: &Range<usize>| {
        let range = range_in_shortened(text, shown, range);
        shown[range].to_owned()
    };
    assert_eq!(part(text, &key), "sk-abcdef");
    // The end is cut off: inside the key, behind it and before it.
    assert_eq!(part("key sk-ab…", &key), "sk-ab…");
    assert_eq!(part("key sk-abcdef f…", &key), "sk-abcdef");
    assert_eq!(part("ke…", &key), "");
    // The middle is cut out.
    assert_eq!(part("key s…ane", &key), "s…");
    assert_eq!(part("key…def for jane", &key), "def");
    assert_eq!(part("k…ne", &(18..22)), "ne");
}

struct Editing(Entity<TextareaState>);
impl Render for Editing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(editor(&self.0))
    }
}

#[gpui::test]
fn an_editors_sensitive_lines_get_a_cover_each(cx: &mut TestAppContext) {
    cx.update(gpui_base::init);
    let text = "one\nDB_PASSWORD=hunter2\nthree\njane@example.com";
    let (view, cx) = cx.add_window_view(|window, cx| {
        Editing(cx.new(|cx| TextareaState::new(window, cx).default_value(text)))
    });
    cx.run_until_parked();
    let (clip, rows) = view.read_with(cx, |view, cx| hidden_rows(view.0.read(cx)).unwrap());
    let line_height = rows[0].size.height;
    let lines: Vec<_> = rows
        .iter()
        .map(|row| ((row.top() - clip.top()) / line_height).round())
        .collect();
    assert_eq!(lines, [1., 3.]);
    // The value is covered, its name is not.
    assert!(rows[0].left() > clip.left() && rows[1].left() == clip.left());
}
