//! The use of the last minutes, kept while the page is open, and its charts.
//! Everything an agent runs has that agent's colour, in the rows and in the
//! stacked totals above them.
use gpui::{Hsla, PathBuilder, canvas, point, prelude::*, px};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use zuse_protocol::HarnessId;
use zuse_protocol::running::{Item, Kind, Running};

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
struct Use {
    owner: Owner,
    /// Percent of one processor.
    cpu: f32,
    memory: f32,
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

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Chart {
    /// Each on top of the one before it.
    pub bands: Vec<(Owner, Vec<Point>)>,
    /// The highest sum of the bands.
    pub peak: f32,
}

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
            let used = Use {
                owner: Owner::of(item, &running.items),
                cpu: item.cpu,
                memory: item.memory_bytes as f32,
            };
            add(
                self.items.entry(item.id.clone()).or_default(),
                at,
                vec![used],
            );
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
            return Chart::default();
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
        Chart {
            bands: bands.collect(),
            peak,
        }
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

/// Each band as a line over a fill of its colour.
pub(super) fn draw(theme: &Theme, chart: Chart) -> gpui::Div {
    let bands: Vec<_> = chart
        .bands
        .into_iter()
        .map(|(owner, points)| (owner.color(theme), points))
        .collect();
    gpui::div().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                // Room for half of the line at the top and the bottom.
                let height = bounds.size.height - px(2.0);
                let place = |at: f32, value: f32| {
                    point(
                        bounds.left() + bounds.size.width * at.clamp(0.0, 1.0),
                        bounds.bottom() - px(1.0) - height * value.clamp(0.0, 1.0),
                    )
                };
                // The top one first, so that an idle one doesn't cover the
                // line it lies on.
                for (color, points) in bands.iter().rev() {
                    let [first, rest @ ..] = points.as_slice() else {
                        continue;
                    };
                    if rest.is_empty() {
                        continue;
                    }
                    let mut area = PathBuilder::fill();
                    let mut line = PathBuilder::stroke(px(1.5));
                    area.move_to(place(first.at, first.high));
                    line.move_to(place(first.at, first.high));
                    for p in rest {
                        area.line_to(place(p.at, p.high));
                        line.line_to(place(p.at, p.high));
                    }
                    for p in points.iter().rev() {
                        area.line_to(place(p.at, p.low));
                    }
                    area.close();
                    for (path, color) in
                        [(area.build(), color.opacity(0.22)), (line.build(), *color)]
                    {
                        if let Ok(path) = path {
                            window.paint_path(path, color);
                        }
                    }
                }
            },
        )
        .size_full(),
    )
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
        assert_eq!(charts.cpu("a").bands[0].1, [point(1.0, 0.0, 1.0)]);
        charts.add(&running(vec![agent("a", 250.0)]), start + FIRST_WINDOW / 2);
        assert_eq!(charts.cpu("b"), Chart::default());
        let chart = charts.cpu("a");
        assert_eq!(chart.peak, 250.0);
        assert_eq!(
            chart.bands[0].1,
            [point(0.5, 0.0, 0.5), point(1.0, 0.0, 1.0)]
        );
        let last = start + WINDOW + Duration::from_secs(1);
        charts.add(&running(vec![agent("a", 20.0)]), last);
        assert_eq!(charts.cpu("a").bands[0].1.len(), 2);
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
        let total = charts.total_cpu();
        assert_eq!(total.peak, 150.0);
        let high = |share: f32| share / 150.0;
        let expected = [
            (Owner::Zuse, 0.0, high(25.0)),
            (Owner::Agent(HarnessId::Codex), high(25.0), high(100.0)),
            (Owner::Other, high(100.0), 1.0),
        ];
        assert_eq!(total.bands.len(), expected.len());
        for ((owner, points), (whose, low, top)) in total.bands.iter().zip(expected) {
            assert_eq!(*owner, whose);
            assert!((points[0].low - low).abs() < 1e-5);
            assert!((points[0].high - top).abs() < 1e-5);
        }
    }
}
