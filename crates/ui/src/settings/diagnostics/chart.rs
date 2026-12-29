//! The use of the last minutes, kept while the page is open, and its charts:
//! what an agent uses, with everything it runs, in that agent's colour.
use gpui::{App, Hsla, Rgba, canvas, prelude::*};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};
use zuse_protocol::HarnessId;
use zuse_protocol::running::{Item, Kind, Running};
use zuse_viewport::dither::{
    DitherRaster, PaintOpts, RasterImageCache, Rgb, backing_size, paint_column, paint_raster,
    threshold,
};

use crate::theme::Theme;

/// What a chart holds at most, and what it is wide at first.
const WINDOW: Duration = Duration::from_secs(5 * 60);
const FIRST_WINDOW: Duration = Duration::from_secs(30);

/// Whose use it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Owner {
    Zuse,
    Agent(HarnessId),
    /// Terminals and what runs in them.
    Other,
}

impl Owner {
    /// Of `item`, or of the item that started it.
    pub fn of(item: &Item, items: &[Item]) -> Self {
        let top = item.parent.as_ref();
        let top = top
            .and_then(|parent| items.iter().find(|item| item.id == *parent))
            .unwrap_or(item);
        if top.kind == Kind::Zuse {
            return Self::Zuse;
        }
        // An agent that only a newer engine knows has no colour here.
        let agent = top.agent.clone().map(HarnessId::try_from);
        agent.and_then(Result::ok).map_or(Self::Other, Self::Agent)
    }

    pub fn color(self, theme: &Theme) -> Hsla {
        match self {
            Self::Zuse => theme.accent,
            Self::Agent(agent) => crate::pickers::harness_brand_icon(agent)
                .1
                .unwrap_or(theme.text),
            Self::Other => theme.text_muted,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Use {
    owner: Owner,
    /// Percent of one processor.
    pub cpu: f32,
    /// In bytes.
    pub memory: f32,
}

impl Use {
    /// Of `item` with everything it runs.
    pub fn of(item: &Item, items: &[Item]) -> Self {
        let runs = items
            .iter()
            .filter(|other| other.id == item.id || other.parent.as_ref() == Some(&item.id));
        runs.fold(
            Self {
                owner: Owner::of(item, items),
                cpu: 0.0,
                memory: 0.0,
            },
            |sum, item| Self {
                cpu: sum.cpu + item.cpu,
                memory: sum.memory + item.memory_bytes as f32,
                ..sum
            },
        )
    }
}

struct Sample {
    at: Instant,
    uses: Vec<Use>,
}

/// Where a band is at one moment: 0 is the left or the bottom, 1 the other end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Point {
    pub at: f32,
    pub low: f32,
    pub high: f32,
}

/// Each band is on top of the one before it.
pub(super) type Chart = Vec<(Owner, Vec<Point>)>;

#[derive(Default)]
pub(super) struct Charts {
    items: HashMap<String, VecDeque<Sample>>,
    total: VecDeque<Sample>,
    processors: usize,
    memory_total: f32,
}

fn add(samples: &mut VecDeque<Sample>, at: Instant, uses: Vec<Use>) {
    while samples
        .front()
        .is_some_and(|old| at.duration_since(old.at) > WINDOW)
    {
        samples.pop_front();
    }
    samples.push_back(Sample { at, uses });
}

impl Charts {
    pub fn add(&mut self, running: &Running, at: Instant) {
        self.processors = running.processors.max(1);
        self.memory_total = running.memory_total_bytes as f32;
        self.items
            .retain(|id, _| running.items.iter().any(|item| item.id == *id));
        let mut total: Vec<Use> = Vec::new();
        for item in &running.items {
            let used = Use::of(item, &running.items);
            add(
                self.items.entry(item.id.clone()).or_default(),
                at,
                vec![used],
            );
            if item.parent.is_some() {
                continue;
            }
            match total.iter_mut().find(|sum| sum.owner == used.owner) {
                Some(sum) => {
                    sum.cpu += used.cpu;
                    sum.memory += used.memory;
                }
                None => total.push(used),
            }
        }
        add(&mut self.total, at, total);
    }

    /// The chart is as high as its highest value, and at least `floor`, so
    /// that next to nothing doesn't look like a lot.
    fn chart(
        &self,
        samples: Option<&VecDeque<Sample>>,
        floor: f32,
        value: impl Fn(&Use) -> f32,
    ) -> Chart {
        let (Some(samples), Some(first), Some(last)) =
            (samples, self.total.front(), self.total.back())
        else {
            return Chart::new();
        };
        let window = last.at.duration_since(first.at).max(FIRST_WINDOW);
        let peak = samples
            .iter()
            .map(|sample| sample.uses.iter().map(&value).sum())
            .fold(0.0, f32::max);
        let full = peak.max(floor).max(f32::MIN_POSITIVE);
        let mut owners: Vec<Owner> = Vec::new();
        for used in samples.iter().flat_map(|sample| &sample.uses) {
            if !owners.contains(&used.owner) {
                owners.push(used.owner);
            }
        }
        owners.sort_by_key(|owner| match owner {
            Owner::Zuse => 0,
            Owner::Agent(_) => 1,
            Owner::Other => 2,
        });
        let mut below = vec![0.0; samples.len()];
        let bands = owners.into_iter().map(|owner| {
            let points = samples.iter().zip(&mut below).map(|(sample, below)| {
                let low = *below;
                let used = sample.uses.iter().find(|used| used.owner == owner);
                *below += used.map_or(0.0, &value) / full;
                let ago = last.at.duration_since(sample.at);
                Point {
                    at: 1.0 - ago.as_secs_f32() / window.as_secs_f32(),
                    low,
                    high: *below,
                }
            });
            (owner, points.collect())
        });
        bands.collect()
    }

    pub fn cpu(&self, id: &str) -> Chart {
        self.chart(self.items.get(id), 100.0, |used| used.cpu)
    }

    pub fn memory(&self, id: &str) -> Chart {
        self.chart(self.items.get(id), 256e6, |used| used.memory)
    }

    /// A quarter of the computer fills the chart until more is used.
    pub fn total_cpu(&self) -> Chart {
        let floor = self.processors as f32 * 25.0;
        self.chart(Some(&self.total), floor, |used| used.cpu)
    }

    pub fn total_memory(&self) -> Chart {
        self.chart(Some(&self.total), self.memory_total / 4.0, |used| {
            used.memory
        })
    }
}

/// Where a band is at `at`, between the two readings around it.
fn between(points: &[Point], at: f32) -> Option<Point> {
    let next = points.partition_point(|point| point.at < at);
    let (Some(after), before) = (points.get(next), points.get(next.checked_sub(1)?)?) else {
        return None;
    };
    let part = (at - before.at) / (after.at - before.at).max(f32::MIN_POSITIVE);
    let mix = |from: f32, to: f32| from + (to - from) * part;
    Some(Point {
        at,
        low: mix(before.low, after.low),
        high: mix(before.high, after.high),
    })
}

/// The chart in dither cells: each band solid at its floor and thinner towards
/// its value, over a dotted line where nothing was measured.
fn cells(bands: &[(Rgb, Vec<Point>)], dust: Rgb, cols: usize, rows: usize) -> DitherRaster {
    let mut raster = DitherRaster::new(cols, rows);
    let floor = rows.saturating_sub(1);
    for x in 0..cols {
        let at = x as f32 / cols.saturating_sub(1).max(1) as f32;
        let mut measured = false;
        for (color, points) in bands {
            let Some(point) = between(points, at) else {
                continue;
            };
            measured = true;
            let row = |value: f32| f64::from((1.0 - value) * floor as f32).round();
            let (top, low) = (row(point.high), row(point.low));
            // An idle one doesn't cover the line it lies on.
            if top < low || point.low == 0.0 {
                let floor = if point.low == 0.0 { low + 1.0 } else { low };
                paint_column(
                    &mut raster,
                    x as i32,
                    top,
                    floor,
                    *color,
                    &PaintOpts::default(),
                );
            }
        }
        if !measured && threshold(x, floor) < 0.55 {
            raster.blend(x as i32, floor as i32, dust, 0.45);
        }
    }
    raster
}

/// The painted chart, kept until its cells change.
#[derive(Clone, Default)]
pub(super) struct Plot(Rc<RefCell<RasterImageCache>>);

impl Plot {
    pub fn draw(&self, theme: &Theme, chart: Chart) -> gpui::Div {
        let rgb = |color: Hsla| {
            let color = Rgba::from(color);
            [color.r, color.g, color.b].map(|part| (part * 255.0).round() as u8)
        };
        let dust = rgb(theme.text_muted);
        let bands: Vec<_> = chart
            .into_iter()
            .map(|(owner, points)| (rgb(owner.color(theme)), points))
            .collect();
        let image = self.0.clone();
        gpui::div().child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let (cols, rows) = backing_size(
                        f32::from(bounds.size.width).into(),
                        f32::from(bounds.size.height).into(),
                    );
                    let raster = cells(&bands, dust, cols, rows);
                    paint_raster(bounds, &raster, &mut image.borrow_mut(), window, cx);
                },
            )
            .size_full(),
        )
    }

    pub fn release(&self, cx: &mut App) {
        self.0.borrow_mut().release(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, parent: Option<&str>, kind: Kind, agent: Option<&str>, cpu: f32) -> Item {
        Item {
            id: id.into(),
            parent: parent.map(Into::into),
            kind,
            agent: agent.map(Into::into),
            name: id.into(),
            chat: None,
            port: None,
            cpu,
            memory_bytes: 100,
        }
    }

    fn running(items: Vec<Item>) -> Running {
        Running {
            measured_at: chrono::Utc::now(),
            processors: 2,
            memory_total_bytes: 1_000,
            items,
        }
    }

    fn point(at: f32, low: f32, high: f32) -> Point {
        Point { at, low, high }
    }

    #[test]
    fn a_chart_grows_to_five_minutes_and_forgets_what_ended() {
        let agent = |id: &str, cpu| item(id, None, Kind::Agent, Some("codex"), cpu);
        let start = Instant::now();
        let mut charts = Charts::default();
        charts.add(&running(vec![agent("a", 125.0), agent("b", 1.0)]), start);
        assert_eq!(charts.cpu("a")[0].1, [point(1.0, 0.0, 1.0)]);
        charts.add(&running(vec![agent("a", 250.0)]), start + FIRST_WINDOW / 2);
        assert!(charts.cpu("b").is_empty());
        assert_eq!(
            charts.cpu("a")[0].1,
            [point(0.5, 0.0, 0.5), point(1.0, 0.0, 1.0)]
        );
        let last = start + WINDOW + Duration::from_secs(1);
        charts.add(&running(vec![agent("a", 20.0)]), last);
        assert_eq!(charts.cpu("a")[0].1.len(), 2);
    }

    #[test]
    fn the_total_has_one_band_for_each_agent_with_what_it_runs() {
        let mut charts = Charts::default();
        charts.add(
            &running(vec![
                item("shell", None, Kind::Terminal, None, 25.0),
                item("a", None, Kind::Agent, Some("codex"), 50.0),
                item("build", Some("a"), Kind::Tool, None, 25.0),
                item("later", None, Kind::Agent, Some("not known here"), 25.0),
                item("zuse", None, Kind::Zuse, None, 25.0),
            ]),
            Instant::now(),
        );
        assert_eq!(charts.items["a"][0].uses[0].cpu, 75.0);
        assert_eq!(charts.items["build"][0].uses[0].cpu, 25.0);
        let total = charts.total_cpu();
        let high = |share: f32| share / 150.0;
        let expected = [
            (Owner::Zuse, 0.0, high(25.0)),
            (Owner::Agent(HarnessId::Codex), high(25.0), high(100.0)),
            (Owner::Other, high(100.0), 1.0),
        ];
        assert_eq!(total.len(), expected.len());
        for ((owner, points), (whose, low, top)) in total.iter().zip(expected) {
            assert_eq!(*owner, whose);
            assert!((points[0].low - low).abs() < 1e-5);
            assert!((points[0].high - top).abs() < 1e-5);
        }
    }

    #[test]
    fn a_chart_is_dotted_until_something_is_measured() {
        let (red, dust) = ([255, 0, 0], [9, 9, 9]);
        let band = vec![point(0.5, 0.0, 0.5), point(1.0, 0.0, 0.5)];
        let raster = cells(&[(red, band)], dust, 40, 20);
        let lit = |x: usize| (0..20).filter(|y| raster.pixel(x, *y)[3] > 0).count();
        // The first half has no more than one dot in a column, on the floor.
        assert!((0..19).all(|x| lit(x) <= 1));
        assert!((0..19).any(|x| raster.pixel(x, 19)[..3] == dust));
        // The second is filled up to the value, and nothing is above it.
        assert!((21..40).all(|x| lit(x) == 10 || lit(x) == 11));
        assert_eq!(raster.pixel(30, 19)[..3], red);
    }
}
