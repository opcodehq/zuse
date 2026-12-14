use super::*;

pub fn pending<T: 'static>(
    name: &str,
    url: Option<&str>,
    busy: bool,
    colors: SetupColors,
    cx: &mut Context<T>,
    cancel: impl Fn(&mut T, &mut Window, &mut Context<T>) + Copy + 'static,
) -> AnyElement {
    let url = url
        .filter(|url| url.starts_with("https://"))
        .map(str::to_owned);
    let button = |id, title| {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(title)
            .tab_index(0)
            .h(px(28.))
            .px(px(10.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .cursor_pointer()
            .child(title)
            .hover(|d| d.bg(colors.border.opacity(0.4)))
    };
    div()
        .id("plugin-pending")
        .role(Role::Status)
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .rounded(px(8.))
        .bg(crate::settings_style::frame_bg().opacity(0.5))
        .py(px(6.))
        .pl(px(12.))
        .pr(px(6.))
        .text_size(px(13.))
        .text_color(colors.muted)
        .child(icon("refresh").size(px(14.)))
        .child(div().flex_1().min_w_0().child(format!(
            "Finish signing in to {name} in your browser. Zuse picks it up automatically."
        )))
        .when_some(url, |d, url| {
            d.child(
                button("authorize-hosted-plugin", "Reopen browser")
                    .on_click({
                        let url = url.clone();
                        move |_, _, cx| cx.open_url(&url)
                    })
                    .on_key_down(move |event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.open_url(&url);
                            cx.stop_propagation();
                        }
                    }),
            )
        })
        .child(
            button("cancel-plugin-attempt", "Cancel")
                .when(busy, |d| d.opacity(0.5))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !busy {
                        cancel(this, window, cx)
                    }
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        if !busy {
                            cancel(this, window, cx)
                        }
                        cx.stop_propagation();
                    }
                })),
        )
        .into_any_element()
}

/// A plugin row's pending sign-in, in place of its Connect: Reopen (the
/// provider's page) and Cancel. The row says [`WAITING_DETAIL`] under the
/// plugin's name.
pub fn waiting_row<T: 'static>(
    key: SharedString,
    url: Option<&str>,
    busy: bool,
    muted: Hsla,
    cx: &mut Context<T>,
    cancel: impl Fn(&mut T, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Stateful<Div> {
    let url = url
        .filter(|url| url.starts_with("https://"))
        .map(str::to_owned);
    let link = |part: &'static str, title: &'static str| {
        div()
            .id(SharedString::from(format!("{key}-{part}")))
            .role(Role::Button)
            .aria_label(title)
            .tab_index(0)
            .h(px(24.))
            .px(px(8.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .child(title)
            .hover(move |d| d.bg(muted.opacity(0.16)))
    };
    div()
        .id(key.clone())
        .role(Role::Status)
        .aria_label(WAITING_DETAIL)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .when_some(url, |d, url| {
            d.child(link("reopen", "Reopen").on_click(move |_, _, cx| cx.open_url(&url)))
        })
        .child(
            link("cancel", "Cancel")
                .when(busy, |d| d.opacity(0.5))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !busy {
                        cancel(this, window, cx)
                    }
                })),
        )
}

/// What a waiting row says under the plugin's name.
pub const WAITING_DETAIL: &str = "Waiting for sign-in…";
