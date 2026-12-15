//! Spring-following effort bar with elastic ends and reduced-motion support.
use super::*;
use gpui::{IntoElement, RenderOnce, Styled};
use std::time::Instant;

#[derive(IntoElement)]
pub(super) struct PreviewTrack {
    pub fraction: f32,
    pub overshoot: f32,
    pub preview: bool,
    /// How many levels the track steps through; each gets a tick.
    pub steps: usize,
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
        let position = position.clamp(0., 1.);
        let steps = self.steps.max(2);
        let accent = popover::action_fill(&self.theme);
        // A tall rounded track; the filled span is a dither ramp that turns
        // solid at the thumb. A faint tick marks every level past it.
        let track = div()
            .absolute()
            .left(px(stretch.min(0.)))
            .right(px(-stretch.max(0.)))
            .top(px(shake))
            .h_full()
            .rounded(px(RADIUS))
            .bg(self.theme.muted_fill().opacity(0.7))
            .child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .right(px(INSET))
                    .top_0()
                    .bottom_0()
                    .children((1..steps).map(|n| {
                        let at = n as f32 / (steps - 1) as f32;
                        div()
                            .absolute()
                            .left(gpui::relative(at))
                            .top(px(SLIDER_HEIGHT / 2. - 6.))
                            .w(px(1.))
                            .h(px(12.))
                            .bg(self.theme.text_muted.opacity(0.35))
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .right(px(INSET))
                    .top_0()
                    .bottom_0()
                    .child(
                        div()
                            .absolute()
                            .left(px(-INSET))
                            .top_0()
                            .bottom_0()
                            .right(gpui::relative(1. - position))
                            .mr(px(-THUMB_WIDTH / 2.))
                            .rounded(px(RADIUS))
                            .overflow_hidden()
                            .bg(accent.opacity(0.18))
                            .child(zuse_viewport::dither::ramp(accent, RADIUS)),
                    ),
            );
        // The gauge's handle: a white pill ringed in the fill's accent,
        // centered on the level the fill ends at.
        let thumb = div()
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .top_0()
            .h_full()
            .child(
                div()
                    .absolute()
                    .left(gpui::relative(position))
                    .ml(px(stretch - THUMB_WIDTH / 2.))
                    .top(px(THUMB_INSET_Y + shake))
                    .w(px(THUMB_WIDTH))
                    .h(px(SLIDER_HEIGHT - 2. * THUMB_INSET_Y))
                    .rounded(px(6.))
                    .border_2()
                    .border_color(accent)
                    .bg(gpui::white())
                    .shadow_sm(),
            );
        // Inside a frosted card every primitive shares one draw order, and
        // the fill's dither sprites paint after quads, burying the handle;
        // its own layer keeps it on top.
        div()
            .relative()
            .size_full()
            .child(track)
            .child(crate::frost::layered(thumb))
    }
}

/// The track's corner radius and the thumb's width.
const RADIUS: f32 = 8.;
const THUMB_WIDTH: f32 = 16.;
/// The handle's gap from the track's top and bottom edges.
const THUMB_INSET_Y: f32 = 5.;
/// Where the first and last levels sit, matching the pointer math.
const INSET: f32 = super::compact::THUMB_INSET;
/// The slider's height: a big, easy target.
pub(super) const SLIDER_HEIGHT: f32 = 36.;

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
