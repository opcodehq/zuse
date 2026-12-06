//! Clipboard dispatch through the same action used by the native Edit menu.
use gpui::{AppContext, Context, Entity, Focusable, Render, Window, div, prelude::*};
use zuse_viewport::input::TextInput;

struct InputHost {
    input: Entity<TextInput>,
}
impl Render for InputHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.input.clone())
    }
}

#[gpui::test]
fn native_copy_action_and_cmd_c_reach_shared_text_fields(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        gpui_base::init(cx);
        cx.set_global(crate::theme::Theme::default());
        crate::composer::init_with_keymap(cx, Default::default(), &Default::default());
    });
    let (host, cx) = cx.add_window_view(|window, cx| InputHost {
        input: cx.new(|cx| TextInput::new("Search", window, cx)),
    });
    cx.update(|window, cx| {
        let focus = host.read(cx).input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.update(|window, cx| window.draw(cx).clear());
    cx.simulate_input("Selected field text");
    cx.update(|window, cx| window.draw(cx).clear());
    host.read_with(cx, |host, cx| {
        assert_eq!(host.input.read(cx).value(cx), "Selected field text")
    });
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(crate::composer::SelectAll), cx);
        window.dispatch_action(Box::new(crate::composer::Copy), cx);
    });
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("Selected field text")
        );
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("sentinel".into()));
    });
    cx.simulate_keystrokes("cmd-c");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("Selected field text")
        )
    });
}
