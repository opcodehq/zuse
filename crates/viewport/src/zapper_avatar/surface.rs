use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZapperActivity {
    Thinking,
    Stream,
    Read,
    Search,
    WebSearch,
    Edit,
    Write,
    Command,
    Build,
    Delegate,
    Fetch,
    Wait,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    gaze: f32,
    y: f32,
    gap: f32,
    width: f32,
    height: f32,
    tilt: f32,
    cant: f32,
    roll: f32,
    x: f32,
    lift: f32,
    squash: f32,
    core: f32,
    blink: f32,
    smile: f32,
    asymmetry: f32,
    radar: f32,
    orbit: f32,
    morph: f32,
    time: f32,
}
const NEUTRAL: Frame = Frame {
    gaze: 0.,
    y: 0.,
    gap: 11.4,
    width: 4.4,
    height: 10.4,
    tilt: 0.,
    cant: 0.,
    roll: 0.,
    x: 0.,
    lift: 0.,
    squash: 0.,
    core: 1.,
    blink: 0.,
    smile: 0.,
    asymmetry: 0.,
    radar: 0.,
    orbit: 0.,
    morph: 0.,
    time: 0.,
};

fn smooth(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
fn pulse(t: f32, start: f32, peak: f32, end: f32) -> f32 {
    smooth((t - start) / (peak - start)) * (1. - smooth((t - peak) / (end - peak)))
}

impl Frame {
    pub(super) fn transition(self, target: Self, progress: f32) -> Self {
        let t = smooth(progress);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            gaze: mix(self.gaze, target.gaze),
            y: mix(self.y, target.y),
            gap: mix(self.gap, target.gap),
            width: mix(self.width, target.width),
            height: mix(self.height, target.height),
            tilt: mix(self.tilt, target.tilt),
            cant: mix(self.cant, target.cant),
            roll: mix(self.roll, target.roll),
            x: mix(self.x, target.x),
            lift: mix(self.lift, target.lift),
            squash: mix(self.squash, target.squash),
            core: mix(self.core, target.core),
            blink: mix(self.blink, target.blink),
            smile: mix(self.smile, target.smile),
            asymmetry: mix(self.asymmetry, target.asymmetry),
            radar: mix(self.radar, target.radar),
            orbit: mix(self.orbit, target.orbit),
            morph: mix(self.morph, target.morph),
            time: if target.morph + target.radar + target.orbit > 0. {
                target.time
            } else {
                self.time
            },
        }
    }

    pub(super) fn mood(mascot: &Mascot, mood: Mood, pose: Pose) -> Self {
        let eye = &mascot.body.eyes[0];
        let face = Self {
            width: 4.4 + (eye.w - 0.18) * 21.,
            height: 10.4 + (eye.h - 0.38) * 20.,
            gap: 11.4 + (eye.x.abs() - 0.21) * 13.,
            gaze: pose.yaw * 0.27 + pose.gaze.0 * 13.,
            y: pose.pitch * 0.26 + pose.gaze.1 * 10. + (eye.y + 0.06) * 13.,
            blink: pose.blink,
            ..NEUTRAL
        };
        match mood {
            Mood::Working => Self {
                width: 6.7,
                height: 14.5,
                ..face
            },
            Mood::Delegating => Self {
                y: -3.,
                tilt: 9.,
                ..face
            },
            Mood::NeedsYou => Self {
                height: 8.,
                width: 9.,
                gap: 12.5,
                roll: -12.,
                ..face
            },
            Mood::Blocked => Self {
                y: 6.,
                gap: 10.,
                height: 8.,
                cant: 22.,
                ..face
            },
            Mood::Resting | Mood::Offline => Self {
                y: 1.,
                height: 3.8,
                width: 7.5,
                cant: -12.,
                ..face
            },
            Mood::Done => Self {
                smile: pose.smile,
                ..face
            },
            Mood::Awake => face,
        }
    }

    pub(super) fn activity(activity: ZapperActivity, seconds: Option<f32>) -> Self {
        use ZapperActivity::*;
        let s = seconds.unwrap_or_default();
        let wave = |period: f32| (s * std::f32::consts::TAU / period).sin();
        let breath = wave(2.8);
        let t = s % 3.8;
        let mut frame = match activity {
            Thinking if seconds.is_none() => NEUTRAL,
            Thinking => {
                let glance = smooth((t - 0.2) / 0.55) - smooth((t - 1.03) / 0.33);
                let gather = pulse(t, 1.06, 1.26, 1.48);
                let morph = smooth((t - 1.24) / 0.32) - smooth((t - 2.58) / 0.4);
                let rebound = pulse(t, 2.72, 2.99, 3.28);
                Self {
                    lift: 3. * glance - 2. * gather + 4. * rebound,
                    squash: 0.17 * gather - 0.06 * rebound,
                    core: 1. - 0.88 * morph + 0.08 * rebound,
                    roll: -12. * glance + 6. * rebound,
                    gaze: glance * 2.4,
                    x: -2. * glance,
                    y: -3.2 * glance,
                    morph,
                    time: t,
                    ..NEUTRAL
                }
            }
            Search | WebSearch => Self {
                core: 0.56 + breath * 0.018,
                radar: 1.,
                time: s,
                ..NEUTRAL
            },
            Wait => Self {
                core: 0.54 + breath * 0.022,
                orbit: 1.,
                time: s,
                ..NEUTRAL
            },
            Read => {
                let t = s % 1.45;
                let scan = smooth(t / 1.18) - smooth((t - 1.18) / 0.27);
                let line = smooth((s % 2.9 - 1.18) / 0.27) - smooth((s % 2.9 - 2.63) / 0.27);
                Self {
                    gaze: 12. * scan - 6.,
                    y: -5.6 + line * 4.3,
                    gap: 10.5,
                    height: 6.5,
                    width: 5.,
                    roll: 12. - 18. * scan,
                    tilt: 5.,
                    cant: -6.,
                    asymmetry: 0.12 - 0.2 * scan,
                    squash: breath * 0.016,
                    ..NEUTRAL
                }
            }
            Stream => Self {
                gaze: 1.6 + wave(1.9) * 1.7,
                y: -1.5 + wave(0.8) * 0.45,
                tilt: -4.,
                roll: -5. + 3. * wave(2.4),
                width: 4.3,
                height: 10. + 0.55 * wave(0.75),
                squash: wave(1.5) * 0.014,
                ..NEUTRAL
            },
            Edit | Write => {
                let scan = smooth((s % 1.7) / 1.32) - smooth((s % 1.7 - 1.32) / 0.38);
                Self {
                    gaze: -5.5 + scan * 7.5,
                    y: 2.6 + wave(0.85) * 0.45,
                    width: 9.4,
                    height: 8.5,
                    gap: 12.7,
                    roll: 9. - scan * 13.,
                    tilt: -11.,
                    cant: -19.,
                    asymmetry: 0.15 - 0.06 * scan,
                    squash: 0.025 * breath,
                    ..NEUTRAL
                }
            }
            Command => Self {
                height: 15. + breath * 0.5,
                width: 7.1,
                gap: 12.2,
                y: -0.8,
                squash: wave(1.25) * 0.026,
                ..NEUTRAL
            },
            Build => Self {
                gaze: -4.5 + wave(2.4) * 2.5,
                y: -5.8 + breath,
                roll: 15. + breath * 4.,
                tilt: 4.,
                ..NEUTRAL
            },
            Delegate => Self {
                gaze: 6.5 * wave(2.6),
                y: -1.,
                tilt: -6.,
                gap: 10.4,
                roll: 6. * wave(2.6),
                ..NEUTRAL
            },
            Fetch => Self {
                gaze: -6.1 + breath * 1.2,
                y: 1.,
                gap: 10.,
                tilt: 3.,
                width: 4.1,
                ..NEUTRAL
            },
            Other => Self {
                height: 14.6,
                width: 6.7,
                gap: 12.,
                lift: breath * 0.7,
                squash: 0.022 * breath,
                ..NEUTRAL
            },
        };
        frame.blink = match activity {
            Thinking => pulse(t, 1.14, 1.27, 1.49),
            Read => pulse(s % 2.9, 2.62, 2.74, 2.89),
            Stream => pulse(s % 4.3, 2.21, 2.32, 2.47),
            _ => pulse(s % 3.75, 2.21, 2.32, 2.47),
        };
        frame
    }
}

fn outline(mascot: &Mascot) -> &'static [(f32, f32)] {
    use std::sync::LazyLock;
    static OUTLINES: LazyLock<HashMap<&'static str, Vec<(f32, f32)>>> = LazyLock::new(|| {
        zapper_mascots::MASCOTS
            .iter()
            .map(|mascot| {
                let shape = Mascot {
                    body: zapper_mascots::Body {
                        dy: 0.,
                        eyes: &[],
                        ..mascot.body
                    },
                    ..*mascot
                };
                let cells = zapper_mascots::raster(&shape, 28, Pose::default());
                let mut points = Vec::new();
                for (row, cells) in cells.as_chunks::<28>().0.iter().enumerate() {
                    if let Some(first) = cells.iter().position(Option::is_some) {
                        let x = (first as f32 - 14.) * 1.5;
                        let y = (row as f32 - 14.) * 1.5;
                        if points.last() == Some(&(x, y)) {
                            points.pop();
                        } else {
                            points.push((x, y));
                        }
                        points.push((x, y + 1.5));
                    }
                }
                for i in (0..points.len()).rev() {
                    let (x, y) = points[i];
                    points.push((-x, y));
                }
                (mascot.id, points)
            })
            .collect()
    });
    &OUTLINES[mascot.id]
}

fn capsule(
    path: &mut PathBuilder,
    at: impl Fn(f32, f32) -> Point<Pixels>,
    width: f32,
    height: f32,
    smile: bool,
) {
    let (x, y) = (width / 2., height / 2.);
    let r = x.min(y);
    let mut start = true;
    let mut vertex = |x, y| {
        if start {
            path.move_to(at(x, y));
            start = false;
        } else {
            path.line_to(at(x, y));
        }
    };
    if smile {
        for i in 0..=16 {
            let angle = i as f32 * std::f32::consts::PI / 16.;
            vertex(-4. * angle.cos(), 1. - 4. * angle.sin());
        }
        for side in [1., -1.] {
            for i in 0..=8 {
                let angle = i as f32 * std::f32::consts::PI / 8.;
                vertex(2.4 * side + 1.6 * angle.cos(), 1. + 1.6 * angle.sin());
            }
            if side > 0. {
                vertex(0., 0.);
            }
        }
    } else {
        for (index, (dx, dy)) in [(1., -1.), (1., 1.), (-1., 1.), (-1., -1.)]
            .into_iter()
            .enumerate()
        {
            for i in 0..=5 {
                let angle = (index as f32 - 1. + i as f32 / 5.) * std::f32::consts::FRAC_PI_2;
                vertex(
                    dx * (x - r) + r * angle.cos(),
                    dy * (y - r) + r * angle.sin(),
                );
            }
        }
    }
    path.close();
}

impl Frame {
    pub(super) fn paint(
        self,
        mascot: &Mascot,
        body: u32,
        alpha: f32,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let unit = f32::from(bounds.size.width.min(bounds.size.height)) / 42.;
        let center = bounds.center();
        let at = |x: f32, y: f32| point(center.x + px(x * unit), center.y + px(y * unit));
        let color = |opacity: f32| rgba((body << 8) | ((alpha * opacity * 255.).round() as u32));
        let (sin, cos) = self.roll.to_radians().sin_cos();
        let project = |x: f32, y: f32| {
            let x = x * self.core * (1. + self.squash);
            let y = y * self.core * (1. - self.squash);
            at(self.x + x * cos - y * sin, -self.lift + x * sin + y * cos)
        };
        if self.morph < 1. {
            let mut path = PathBuilder::fill();
            for (index, &(x, y)) in outline(mascot).iter().enumerate() {
                if index == 0 {
                    path.move_to(project(x, y));
                } else {
                    path.line_to(project(x, y));
                }
            }
            path.close();
            if self.orbit + self.radar < 0.5 {
                let fit = (mascot.body.a * (1. - mascot.body.taper * 0.67) / 0.71).min(1.);
                for (profile, side) in mascot.body.eyes.iter().zip([-1., 1.]) {
                    let x = (self.gaze + side * self.gap / 2.) * fit;
                    let offset = side * self.asymmetry;
                    let y = self.y * (mascot.body.b / 0.67).min(1.) + offset * 2.;
                    let perspective = 1. - 0.16 * (x / 16.).powi(2);
                    let h =
                        ((self.height * (1. - offset * 0.52) * (1. - 0.05 * (x / 15.).powi(2))
                            + (profile.h - mascot.body.eyes[0].h) * 14.)
                            * (1. - self.blink)
                            * (0.65 + 0.35 * fit))
                            .max(1.8);
                    let w = (self.width * perspective * (1. + offset)
                        + self.blink * 1.1
                        + (profile.w - mascot.body.eyes[0].w) * 11.)
                        * (0.24 + 0.76 * fit);
                    let (sin, cos) = (self.tilt - side * self.cant).to_radians().sin_cos();
                    capsule(
                        &mut path,
                        |u, v| project(x + u * cos - v * sin, y + u * sin + v * cos),
                        w,
                        h,
                        self.smile > 0.5,
                    );
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color(1. - self.morph.powi(3)));
            }
        }
        if self.morph > 0. || self.orbit > 0. {
            for i in [0., 1., 2.] {
                let wave = pulse(self.time, 1.44 + i * 0.16, 1.65 + i * 0.16, 1.9 + i * 0.16)
                    + pulse(self.time, 2.05 + i * 0.14, 2.22 + i * 0.14, 2.48 + i * 0.14);
                let angle = self.time * 2.7 + i * 0.43;
                let x = (i - 1.) * 14. * self.morph + angle.cos() * 15. * self.orbit;
                let y = -5. * wave * self.morph + angle.sin() * 15. * self.orbit;
                let radius = self.morph * (0.78 + 0.38 * wave) * 4.4 + self.orbit * (i + 1.) * 0.42;
                let rect = Bounds::new(
                    at(x - radius, y - radius),
                    size(px(2. * radius * unit), px(2. * radius * unit)),
                );
                window.paint_quad(
                    fill(rect, color(1. - self.orbit * (0.75 - i * 0.35)))
                        .corner_radii(px(radius * unit)),
                );
            }
        }
        if self.radar > 0. {
            for offset in [0.16, 0.66] {
                let progress = (self.time / 1.65 + offset) % 1.;
                let r = 11. + 9. * progress;
                let mut ring = PathBuilder::stroke(px(0.8 * unit));
                for i in 0..48 {
                    let angle = i as f32 * std::f32::consts::TAU / 48.;
                    let pt = at(r * angle.cos(), r * angle.sin());
                    if i == 0 {
                        ring.move_to(pt);
                    } else {
                        ring.line_to(pt);
                    }
                }
                ring.close();
                if let Ok(ring) = ring.build() {
                    window.paint_path(ring, color(self.radar * 0.65 * (1. - progress).powi(2)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, NEUTRAL, ZapperActivity::*, outline, zapper_mascots};

    #[test]
    fn stepped_outlines_are_distinct_and_symmetric() {
        let mut seen = Vec::new();
        for mascot in zapper_mascots::MASCOTS {
            let points = outline(mascot);
            assert!(!points.is_empty() && !seen.contains(&points));
            seen.push(points);
            for (&(x, y), &(mirror, row)) in points.iter().zip(points.iter().rev()) {
                assert_eq!((x, y), (-mirror, row));
            }
            for segment in points.windows(2) {
                assert!(segment[0].0 == segment[1].0 || segment[0].1 == segment[1].1);
            }
        }
    }

    #[test]
    fn thinking_returns_from_dots_and_reduced_motion_keeps_the_face() {
        assert_eq!(Frame::activity(Thinking, None), NEUTRAL);
        assert_eq!(Frame::activity(Thinking, Some(2.)).morph, 1.);
        assert_eq!(Frame::activity(Thinking, Some(3.8)), NEUTRAL);
    }

    #[test]
    fn static_activities_retain_their_distinguishing_features() {
        assert_eq!(Frame::activity(Search, None).radar, 1.);
        assert_eq!(Frame::activity(Wait, None).orbit, 1.);
        assert!(Frame::activity(Read, None).y < Frame::activity(Write, None).y);
        assert!(Frame::activity(Command, None).height > Frame::activity(Stream, None).height);
    }
}
