//! Remote access's Map view: this app ("This device") on the left, every computer it can use on the right (this
//! one first, reached directly) and devices that use it, each joined by a line labelled with how it is reached (SSH, Wi-Fi,
//! Tailscale, account, paired). A solid accent line is in use, a plain one is standing by, and
//! a dashed one is offline. Pure drawing: the page hands it [`Machine`]s.
use crate::theme::Theme;
use gpui::{prelude::*, *};

const NODE_HEIGHT: f32 = 60.;
const NODE_GAP: f32 = 14.;
const PAD_X: f32 = 24.;
const PAD_Y: f32 = 24.;
/// The column headings' row, above the nodes.
const HEADER: f32 = 28.;
/// Fits "This device" and its icon snugly; the lines start at its right edge.
const LEFT_WIDTH: f32 = 148.;
const LEFT_HEIGHT: f32 = 48.;
const RIGHT_WIDTH: f32 = 288.;
const CHIP_WIDTH: f32 = 92.;
const CHIP_HEIGHT: f32 = 22.;
const DOT_SPACING: f32 = 24.;
const DOT_SIZE: f32 = 2.;
/// Where a chip sits on its curve (t = 0.75): `1.5t(1-t) + t³` across, `3t² - 2t³` down.
const CHIP_X: f32 = 0.703_125;
const CHIP_Y: f32 = 0.843_75;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Link {
    InUse,
    Standby,
    Offline,
}

#[derive(Clone, Debug)]
pub(super) struct Machine {
    pub label: String,
    /// A short status under the name ("Connected", "Offline").
    pub detail: String,
    /// The longer story (the SSH address, why it is offline), on hover.
    pub about: Option<String>,
    /// How it is reached, on the line's chip.
    pub route: String,
    pub link: Link,
    /// A remote-access glyph name (`monitor`, `terminal`, `smartphone`).
    pub glyph: &'static str,
}

fn link_color(theme: &Theme, link: Link) -> Hsla {
    match link {
        Link::InUse => theme.success,
        Link::Standby | Link::Offline => theme.text_faint,
    }
}

fn node_top(index: usize) -> f32 {
    PAD_Y + HEADER + index as f32 * (NODE_HEIGHT + NODE_GAP)
}

/// The height the machine column takes, at least this computer's node.
fn nodes_height(count: usize) -> f32 {
    let nodes = count as f32 * NODE_HEIGHT + count.saturating_sub(1) as f32 * NODE_GAP;
    nodes.max(LEFT_HEIGHT)
}

fn map_height(count: usize) -> f32 {
    nodes_height(count) + HEADER + PAD_Y * 2.
}

/// Where this computer's node is centred: on the middle of the machine column.
fn left_center(count: usize) -> f32 {
    PAD_Y + HEADER + nodes_height(count) / 2.
}

/// The route chip of this computer's own node.
pub(super) const THIS_DEVICE: &str = "This device";

pub(super) fn machine_map(theme: &Theme, machines: Vec<Machine>) -> AnyElement {
    let height = map_height(machines.len());
    let middle = left_center(machines.len());
    let left_top = middle - LEFT_HEIGHT / 2.;
    let edges: Vec<(f32, Link, Hsla)> = machines
        .iter()
        .enumerate()
        .map(|(index, machine)| {
            (
                node_top(index) + NODE_HEIGHT / 2.,
                machine.link,
                link_color(theme, machine.link),
            )
        })
        .collect();
    let dot = crate::theme::wash(0.12);
    let lines = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let origin = bounds.origin;
            // A quiet dot grid, like a canvas.
            let mut y = DOT_SPACING / 2.;
            while y < f32::from(bounds.size.height) {
                let mut x = DOT_SPACING / 2.;
                while x < f32::from(bounds.size.width) {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(origin.x + px(x), origin.y + px(y)),
                            size(px(DOT_SIZE), px(DOT_SIZE)),
                        ),
                        dot,
                    ));
                    x += DOT_SPACING;
                }
                y += DOT_SPACING;
            }
            let start = point(origin.x + px(PAD_X + LEFT_WIDTH), origin.y + px(middle));
            let end_x = origin.x + bounds.size.width - px(PAD_X + RIGHT_WIDTH);
            for (center, link, color) in &edges {
                let end = point(end_x, origin.y + px(*center));
                let bend = (end.x - start.x) * 0.5;
                let mut path = PathBuilder::stroke(px(if *link == Link::InUse { 2. } else { 1.5 }));
                if *link == Link::Offline {
                    path = path.dash_array(&[px(5.), px(4.)]);
                }
                path.move_to(start);
                path.cubic_bezier_to(
                    end,
                    point(start.x + bend, start.y),
                    point(end.x - bend, end.y),
                );
                if let Ok(path) = path.build() {
                    window.paint_path(path, *color);
                }
            }
        },
    )
    .absolute()
    .inset_0();

    let this_node = div()
        .absolute()
        .left(px(PAD_X))
        .top(px(left_top))
        .w(px(LEFT_WIDTH))
        .h(px(LEFT_HEIGHT))
        .px(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .rounded_full()
        .border_1()
        .border_color(widgets_border(theme))
        .bg(theme.settings_frame_bg())
        .child(
            crate::icons::icon(crate::icons::APP_WINDOW)
                .size(px(15.))
                .text_color(theme.text),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(THIS_DEVICE),
        );

    // Each chip sits three quarters along its curve, near its machine, where the lines have
    // spread apart. For this curve at t = 0.75, x has gone `CHIP_X` and y `CHIP_Y` of the way.
    let span_start = PAD_X + LEFT_WIDTH;
    let chip_shift = span_start * (1. - CHIP_X) - CHIP_X * (PAD_X + RIGHT_WIDTH) - CHIP_WIDTH / 2.;
    let mut map = div()
        .id("machine-map")
        .relative()
        .w_full()
        .h(px(height))
        .overflow_hidden()
        .child(lines)
        .child(heading(theme, "This app").left(px(PAD_X + 4.)))
        .child(
            heading(theme, "Computers")
                .right(px(PAD_X))
                .w(px(RIGHT_WIDTH))
                .pl(px(4.)),
        )
        .child(this_node);
    for (index, machine) in machines.into_iter().enumerate() {
        let color = link_color(theme, machine.link);
        let center = node_top(index) + NODE_HEIGHT / 2.;
        let chip_center = middle + (center - middle) * CHIP_Y;
        map = map
            .child(
                div()
                    .absolute()
                    .left(relative(CHIP_X))
                    .ml(px(chip_shift))
                    .top(px(chip_center - CHIP_HEIGHT / 2.))
                    .w(px(CHIP_WIDTH))
                    .h(px(CHIP_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(if machine.link == Link::InUse {
                        color
                    } else {
                        widgets_border(theme)
                    })
                    .when(machine.link == Link::Offline, |chip| chip.border_dashed())
                    .bg(theme.settings_frame_bg())
                    .text_size(px(11.))
                    .text_color(if machine.link == Link::InUse {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .child(SharedString::from(machine.route.clone())),
            )
            .child(machine_node(theme, index, machine));
    }
    // The canvas sits darker than its cards, so each machine reads as a card on the grid.
    div()
        .flex()
        .flex_col()
        .bg(theme.bg)
        .child(map)
        .child(legend(theme))
        .into_any_element()
}

/// Node and chip outlines: clear enough to lift the cards off the dot grid.
fn widgets_border(theme: &Theme) -> Hsla {
    if theme.appearance.is_dark() {
        gpui::white().opacity(0.12)
    } else {
        super::widgets::row_divider(theme)
    }
}

/// A column's quiet heading, in the row above the nodes.
fn heading(theme: &Theme, text: &'static str) -> Div {
    div()
        .absolute()
        .top(px(PAD_Y))
        .h(px(HEADER - 8.))
        .flex()
        .items_center()
        .text_size(px(12.))
        .text_color(theme.text_muted)
        .child(text)
}

fn machine_node(theme: &Theme, index: usize, machine: Machine) -> Stateful<Div> {
    let Machine {
        label,
        detail,
        about,
        glyph,
        link,
        ..
    } = machine;
    // The name and status are cut to fit; the hover shows them whole, with the longer story.
    let tooltip = std::iter::once(label.clone())
        .chain(about.or_else(|| (!detail.is_empty()).then(|| detail.clone())))
        .collect::<Vec<_>>()
        .join("\n");
    let status = match link {
        Link::InUse => theme.success,
        Link::Standby => theme.text_muted,
        Link::Offline => theme.warning,
    };
    div()
        .id(("machine-node", index))
        .tooltip(crate::settings::widgets::text_tooltip(SharedString::from(
            tooltip,
        )))
        .absolute()
        .right(px(PAD_X))
        .top(px(node_top(index)))
        .w(px(RIGHT_WIDTH))
        .h(px(NODE_HEIGHT))
        .px(px(14.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(12.))
        .border_1()
        .border_color(widgets_border(theme))
        .bg(theme.settings_frame_bg())
        .child(
            div()
                .relative()
                .flex_none()
                .child(super::pairing::row_glyph(theme, glyph))
                .child(
                    div()
                        .absolute()
                        .right(px(-2.))
                        .bottom(px(-2.))
                        .size(px(9.))
                        .rounded_full()
                        .border_2()
                        .border_color(theme.settings_frame_bg())
                        .bg(status),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(SharedString::from(label)),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(match link {
                            Link::Offline => theme.warning,
                            _ => theme.text_muted,
                        })
                        .child(SharedString::from(detail)),
                ),
        )
}

fn legend(theme: &Theme) -> Div {
    let item = |label: &'static str, color: Hsla, dashed: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .w(px(16.))
                    .h(px(0.))
                    .border_t_2()
                    .border_color(color)
                    .when(dashed, |line| line.border_dashed()),
            )
            .child(label)
    };
    div()
        .px(px(PAD_X))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(16.))
        .border_t_1()
        .border_color(widgets_border(theme))
        .text_size(px(11.))
        .text_color(theme.text_muted)
        .child(item("In use", theme.success, false))
        .child(item("Standby", theme.text_faint, false))
        .child(item("Offline", theme.text_faint, true))
}

/// The map with sample machines, for screenshots.
#[doc(hidden)]
pub fn fixture(cx: &mut App) -> AnyView {
    struct Fixture;
    impl Render for Fixture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = Theme::of(cx).for_settings_surface();
            let machine = |label: &str, detail: &str, route: &str, link, glyph| Machine {
                label: label.into(),
                detail: detail.into(),
                about: None,
                route: route.into(),
                link,
                glyph,
            };
            div()
                .w(px(860.))
                .rounded(px(12.))
                .border_1()
                .border_color(widgets_border(&theme))
                .bg(theme.settings_frame_bg())
                .overflow_hidden()
                .child(machine_map(
                    &theme,
                    vec![
                        machine(
                            "shashank's MacBook Air",
                            "Connected",
                            THIS_DEVICE,
                            Link::InUse,
                            "laptop",
                        ),
                        machine(
                            "sbx-001ma3zj9ts4dfz84asxdy7zksn",
                            "Connected",
                            "SSH",
                            Link::InUse,
                            "terminal",
                        ),
                        machine("Studio Mac", "Offline", "Account", Link::Offline, "monitor"),
                    ],
                ))
        }
    }
    cx.new(|_| Fixture).into()
}

#[cfg(test)]
mod tests {
    use super::{
        HEADER, LEFT_HEIGHT, NODE_GAP, NODE_HEIGHT, PAD_Y, left_center, map_height, node_top,
    };

    #[test]
    fn the_map_fits_its_machines() {
        assert_eq!(map_height(0), LEFT_HEIGHT + HEADER + PAD_Y * 2.);
        assert_eq!(map_height(1), NODE_HEIGHT + HEADER + PAD_Y * 2.);
        assert_eq!(
            map_height(3),
            3. * NODE_HEIGHT + 2. * NODE_GAP + HEADER + PAD_Y * 2.
        );
        assert_eq!(node_top(2), PAD_Y + HEADER + 2. * (NODE_HEIGHT + NODE_GAP));
    }

    #[test]
    fn this_computer_sits_level_with_the_middle_machine() {
        assert_eq!(left_center(3), node_top(1) + NODE_HEIGHT / 2.);
        assert_eq!(left_center(1), node_top(0) + NODE_HEIGHT / 2.);
    }
}
