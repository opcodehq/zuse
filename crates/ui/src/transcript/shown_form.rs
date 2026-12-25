//! A chat whose agent just showed a form, for tests that press its Submit.
use super::Transcript;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

const FORM: &str = r#"root = Form([month], "Submit", "Favourite month")
month = RadioGroup("month", "Which month do you like?", ["May", "June", "July"], "June")"#;

/// What Submit sends.
pub(crate) const ANSWER: &str = "Favourite month\n- Which month do you like? June";

/// A question and the finished reply that shows the form.
pub(crate) fn rows() -> Value {
    json!([
        {"id":"ask","role":"user","createdAt":1,"deviceId":"cloud:task",
            "parts":[{"id":"t","kind":"text","text":"Ask me which month I like"}]},
        {"id":"form","role":"assistant","createdAt":2,"deviceId":"cloud:task",
            "status":"complete","parts":[{"id":"ui","kind":"uiBlock","spec":FORM}]},
    ])
}

/// A window with `transcript` in it.
pub(crate) fn window<'a>(
    transcript: &Entity<Transcript>,
    cx: &'a mut TestAppContext,
) -> &'a mut VisualTestContext {
    struct Shown(Entity<Transcript>);
    impl gpui::Render for Shown {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _};
            gpui::div().size_full().child(self.0.clone())
        }
    }
    let transcript = transcript.clone();
    let (_, cx) = cx.add_window_view(|_, _| Shown(transcript));
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(800.)));
    cx.run_until_parked();
    cx
}

/// Click the form's Submit; false when it shows none (it was sent).
pub(crate) fn submit(cx: &mut VisualTestContext) -> bool {
    let Some(button) = cx.debug_bounds("ui-block-submit") else {
        return false;
    };
    cx.simulate_click(button.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    true
}
