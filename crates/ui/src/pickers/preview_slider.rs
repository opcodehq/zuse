//! Spring-following effort bar with elastic ends and reduced-motion support.
use super::*;
use gpui::{IntoElement, RenderOnce, Styled};
use std::time::Instant;

#[derive(IntoElement)]
pub(super) struct PreviewTrack {
    pub fraction: f32,
    pub overshoot: f32,
    pub preview: bool,
    pub label: SharedString,
    pub theme: Theme,
}
struct Spring {
    position: f32,
    velocity: f32,
}
impl Spring {
    fn new(position: f32) -> Self {
        Self {
            position,
            velocity: 0.,
        }
    }
    fn step(&mut self, target: f32, dt: f32, reduced: bool) -> bool {
        if reduced {
            self.position = target;
            self.velocity = 0.;
            return false;
        }
        // Substeps keep the spring stable after a slow frame or a suspended window.
        let steps = (dt / 0.008).ceil().max(1.) as usize;
        for _ in 0..steps {
            let delta = dt / steps as f32;
            self.velocity += ((target - self.position) * 300. - self.velocity * 30.) / 0.35 * delta;
            self.position += self.velocity * delta;
        }
        let moving = (target - self.position).abs() > 0.001 || self.velocity.abs() > 0.01;
        if !moving {
            self.position = target;
            self.velocity = 0.;
        }
        moving
    }
}

struct Travel {
    follow: Spring,
    stretch: Spring,
    last: Instant,
    epoch: Instant,
}
impl RenderOnce for PreviewTrack {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = Instant::now();
        let reduced = motion::reduced_motion(cx);
        let (position, stretch, shake) =
            window.with_global_id("effort-preview-travel".into(), |id, window| {
                window.with_element_state(id, |previous: Option<Travel>, window| {
                    let mut state = previous.unwrap_or(Travel {
                        follow: Spring::new(self.fraction),
                        stretch: Spring::new(0.),
                        last: now,
                        epoch: now,
                    });
                    let dt = now.duration_since(state.last).as_secs_f32().min(0.04);
                    state.last = now;
                    let moving = state.follow.step(self.fraction, dt, reduced)
                        | state.stretch.step(
                            if reduced { 0. } else { self.overshoot },
                            dt,
                            reduced,
                        );
                    let trembling = self.preview && self.fraction >= 0.985 && !reduced;
                    let shake = if trembling {
                        (now.duration_since(state.epoch).as_secs_f32() * 120.).sin()
                            * (0.5 + self.overshoot.abs() / 28.)
                    } else {
                        0.
                    };
                    if moving || trembling {
                        window.request_animation_frame();
                    }
                    (
                        (state.follow.position, state.stretch.position, shake),
                        state,
                    )
                })
            });
        let neutral: gpui::Hsla = gpui::rgb(if self.theme.appearance.is_dark() {
            0x41483b
        } else {
            0xdde4d6
        })
        .into();
        let fill = if self.fraction >= 0.985 {
            self.theme.accent
        } else {
            neutral
        };
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left(px(stretch.min(0.)))
                    .right(px(-stretch.max(0.)))
                    .top(px(7. + shake))
                    .h(px(32. - stretch.abs() * 0.1))
                    .rounded(px(6.))
                    .bg(self.theme.surface_raised)
                    .child(
                        div()
                            .absolute()
                            .left(px(12.))
                            .right(px(12.))
                            .top_0()
                            .bottom_0()
                            .child(
                                div()
                                    .absolute()
                                    .left(px(-12.))
                                    .top_0()
                                    .bottom_0()
                                    .right(gpui::relative(1. - position.clamp(0., 1.)))
                                    .rounded(px(6.))
                                    .bg(fill),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .children((0..9).map(|_| {
                                div()
                                    .w(px(1.))
                                    .h(px(12.))
                                    .bg(self.theme.text_muted.opacity(0.4))
                            })),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .top_0()
                    .h_full()
                    .child(
                        div()
                            .absolute()
                            .left(gpui::relative(position.clamp(0., 1.)))
                            .ml(px(stretch - 6.))
                            .top(px(13.))
                            .w(px(12.))
                            .h(px(20.))
                            .rounded(px(3.))
                            .bg(self.theme.text_strong)
                            .shadow_sm(),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(px(46.))
                    .w_full()
                    .text_center()
                    .text_size(crate::typography::text_xs())
                    .text_color(self.theme.text_muted)
                    .child(crate::roll_text::roll_text(
                        "effort-preview-label",
                        self.label,
                        reduced,
                    )),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spring_settles_and_reduced_motion_snaps() {
        let mut spring = Spring::new(0.);
        for _ in 0..240 {
            spring.step(1., 1. / 60., false);
        }
        assert_eq!(spring.position, 1.);
        assert!(!spring.step(1., 1. / 60., false));
        assert!(!spring.step(0., 0., true));
        assert_eq!(spring.position, 0.);
        assert_eq!(spring.velocity, 0.);
    }
}
