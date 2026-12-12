//! Distributions: what a run logged with `histogram`, a snapshot of bins at each step, read
//! three ways. Bands over steps read like any curve; heat shows the whole shape over steps;
//! bars show one step.

use crate::chart::{self, Cell, Line, Look, On, Shape, View};
use crate::lines::rebin;
use crate::read::Dist;
use crate::stats::{labels, lasting, log_ticks, num, ticks};
use maud::{html, Markup, PreEscaped};
use std::fmt::Write;

/// The most snapshots drawn across a plot; more are joined, neighbours first.
pub const COLUMNS: usize = 160;
/// The rows of the heat, and the bars of one step.
pub const ROWS: usize = 48;
pub const BARS: usize = 64;

/// One snapshot as it is drawn: equal bins between `lo` and `hi`.
#[derive(Debug, Clone)]
pub struct Snap {
    pub x: f64,
    pub lo: f64,
    pub hi: f64,
    pub count: f64,
    /// How many values lie below each bin's lower edge, and below the last one's upper edge.
    below: Vec<f64>,
}

impl Snap {
    pub fn new(x: f64, lo: f64, hi: f64, bins: &[f64]) -> Snap {
        // Every value the same: a sliver around it, so it has a place on any axis.
        let (lo, hi) = if hi > lo {
            (lo, hi)
        } else {
            let sliver = lo.abs().max(1e-9) * 1e-9;
            (lo - sliver, lo + sliver)
        };
        let mut below = Vec::with_capacity(bins.len() + 1);
        let mut sum = 0.0;
        below.push(0.0);
        for count in bins {
            sum += count.max(0.0);
            below.push(sum);
        }
        Snap {
            x,
            lo,
            hi,
            count: sum,
            below,
        }
    }

    /// How many values lie below `v`, taking each bin's values as spread evenly across it.
    fn under(&self, v: f64) -> f64 {
        let bins = self.below.len() - 1;
        let place = (v - self.lo) / (self.hi - self.lo) * bins as f64;
        if place.is_nan() || place <= 0.0 {
            0.0
        } else if place >= bins as f64 {
            self.count
        } else {
            let i = place.floor() as usize;
            self.below[i] + (self.below[i + 1] - self.below[i]) * (place - i as f64)
        }
    }

    /// How many values lie between `a` and `b`.
    pub fn mass(&self, a: f64, b: f64) -> f64 {
        (self.under(b) - self.under(a)).max(0.0)
    }

    /// The value that the share `q` of the values lie below.
    pub fn quantile(&self, q: f64) -> f64 {
        let bins = self.below.len() - 1;
        let target = q.clamp(0.0, 1.0) * self.count;
        let width = (self.hi - self.lo) / bins as f64;
        for i in 0..bins {
            let (from, to) = (self.below[i], self.below[i + 1]);
            if to >= target && to > from {
                return self.lo + width * (i as f64 + (target - from) / (to - from));
            }
        }
        self.hi
    }
}

/// The snapshots of a distribution along `xs`, inside `range`, joined into at most `most`.
/// Joined snapshots are spread over bins that span them all and summed.
pub fn snaps(dist: &Dist, xs: &[f64], range: Option<(f64, f64)>, most: usize) -> Vec<Snap> {
    let inside: Vec<usize> = (0..xs.len().min(dist.bins.len()))
        .filter(|i| {
            xs[*i].is_finite() && range.is_none_or(|(low, high)| xs[*i] >= low && xs[*i] <= high)
        })
        .collect();
    let together = inside.len().div_ceil(most.max(1)).max(1);
    inside
        .chunks(together)
        .map(|chunk| {
            let (lo, hi) = chunk
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |a, i| {
                    (a.0.min(dist.lo[*i]), a.1.max(dist.hi[*i]))
                });
            let mut bins = vec![0.0; BARS];
            for i in chunk {
                let sent: Vec<f64> = dist.bins[*i].iter().map(|c| f64::from(*c)).collect();
                for (sum, part) in
                    bins.iter_mut()
                        .zip(rebin(&sent, dist.lo[*i], dist.hi[*i], lo, hi, BARS))
                {
                    *sum += part;
                }
            }
            Snap::new(xs[chunk[chunk.len() - 1]], lo, hi, &bins)
        })
        .filter(|snap| snap.count > 0.0)
        .collect()
}

/// The edges of `count` equal steps between `low` and `high`, along a log axis when asked.
fn edges(low: f64, high: f64, count: usize, log: bool) -> Vec<f64> {
    (0..=count)
        .map(|i| {
            let along = i as f64 / count as f64;
            if log {
                (low.ln() + (high.ln() - low.ln()) * along).exp()
            } else {
                low + (high - low) * along
            }
        })
        .collect()
}

/// How deep a colour or how tall a bar: the share of the largest, on a log scale when asked.
fn depth(share: f64, log: bool) -> f64 {
    if log {
        (1.0 + 99.0 * share).ln() / 100f64.ln()
    } else {
        share
    }
}

/// The bars of one snapshot as a path in a plot of 1000 by 1000: one bar per height, each a
/// thousandth of the plot's height. The hover script draws the same from the same numbers.
pub fn bars(heights: &[u16]) -> String {
    let width = 1000.0 / heights.len().max(1) as f64;
    let mut d = String::new();
    for (i, height) in heights.iter().enumerate().filter(|(_, h)| **h > 0) {
        let (from, to) = (i as f64 * width + 0.6, (i + 1) as f64 * width - 0.6);
        let _ = write!(
            d,
            "M{from:.1} 1000V{}H{to:.1}V1000Z",
            1000 - height.min(&1000)
        );
    }
    d
}

/// What x is called under a plot, and one x as words.
fn at_words(x: f64, on: On, offset: f64) -> String {
    match on {
        On::Own => num(x),
        On::Elapsed => lasting(x),
        On::Clock => crate::stats::clock(x, offset, true, true),
    }
}

/// How one distribution is drawn, and what the screen needs to know about it.
pub struct Drawn {
    pub plot: Markup,
    /// What the foot under the plot says of its marks.
    pub legend: Markup,
    /// Some values lie past the axis as drawn: the switch that shows them all is worth offering.
    pub tails: bool,
    /// Drawn as bars: counts can go on a log scale.
    pub counted: bool,
    /// One snapshot alone: values run across the plot, not steps.
    pub alone: bool,
}

/// Draws a distribution along `xs` (its steps, or its times). `here` gives the same screen
/// with the view changed.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    key: &str,
    dist: &Dist,
    xs: &[f64],
    look: &View,
    on: On,
    offset: f64,
    by: &str,
    here: &dyn Fn(&View) -> String,
) -> Option<Drawn> {
    let extent = xs
        .iter()
        .filter(|x| x.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |a, x| {
            (a.0.min(*x), a.1.max(*x))
        });
    let range = look.range(by, extent.0.is_finite().then_some(extent));
    let snaps = snaps(dist, xs, range, COLUMNS);
    if snaps.is_empty() {
        return None;
    }
    // One snapshot is one step: there is nothing to draw over steps.
    let shape = if snaps.len() == 1 {
        Shape::Bars
    } else {
        look.shape
    };
    // Each snapshot's lowest, 0.5%, 5%, 25%, median, 75%, 95%, 99.5% and highest.
    let marks: Vec<[f64; 9]> = snaps
        .iter()
        .map(|s| {
            let q = |share: f64| s.quantile(share);
            [
                s.lo,
                q(0.005),
                q(0.05),
                q(0.25),
                q(0.5),
                q(0.75),
                q(0.95),
                q(0.995),
                s.hi,
            ]
        })
        .collect();
    let wide = |low: usize, high: usize| {
        marks
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, m| {
                (a.0.min(m[low]), a.1.max(m[high]))
            })
    };
    // The axis holds the bands' middle 90%; heat and bars, which show how little lies far
    // out, hold all but the last hundredth. Asked for, it holds everything.
    let everything = wide(0, 8);
    let most = if shape == Shape::Bands {
        wide(2, 6)
    } else {
        wide(1, 7)
    };
    let whole = look.whole_y(key);
    let shown = if whole { everything } else { most };
    let shown = if shown.1 > shown.0 {
        shown
    } else {
        (shown.0 - 0.5, shown.1 + 0.5)
    };
    let tails = everything.0 < most.0 || everything.1 > most.1;
    let log = look.log(key) && shown.0 > 0.0;
    let x_range = range.unwrap_or(extent);

    let band = |name: &str, low: usize, high: usize, bare: bool| Line {
        name: name.to_string(),
        class: "c0",
        dashed: false,
        points: snaps
            .iter()
            .zip(&marks)
            .map(|(s, m)| (s.x, m[4], None))
            .collect(),
        thin: Vec::new(),
        range: marks.iter().map(|m| (m[low], m[high])).collect(),
        raw: Vec::new(),
        own: None,
        bare,
    };
    let look_at = |cells| Look {
        named: false,
        log: look.log(key),
        logx: look.log_x(),
        on,
        offset,
        by,
        cells,
    };
    let bands = || {
        let lines = [
            band("all", 0, 8, true),
            band("middle 90%", 2, 6, true),
            band("median, middle half", 3, 5, false),
        ];
        chart::lines(key, &lines, x_range, shown, look_at(&[]))
    };

    Some(match shape {
        Shape::Bands => Drawn {
            plot: bands(),
            legend: html! { span { i.sw.c0.thin {} "median" } span { i.sw.c0.b3 {} "half" } span { i.sw.c0.b2 {} "90%" } span { i.sw.c0.b1 {} "all" } },
            tails,
            counted: false,
            alone: false,
        },
        Shape::Heat => {
            let rows = edges(shown.0, shown.1, ROWS, log);
            let shares: Vec<Vec<f64>> = snaps
                .iter()
                .map(|s| {
                    rows.windows(2)
                        .map(|e| s.mass(e[0], e[1]) / s.count)
                        .collect()
                })
                .collect();
            let top = shares.iter().flatten().fold(0.0f64, |a, s| a.max(*s));
            let mut cells: Vec<Cell> = Vec::new();
            for (i, (snap, shares)) in snaps.iter().zip(&shares).enumerate() {
                // A column reaches halfway to each neighbour, and as far past the first and
                // the last as towards their one neighbour.
                let before = i.checked_sub(1).map(|at| snaps[at].x);
                let after = snaps.get(i + 1).map(|next| next.x);
                let reach = |to: Option<f64>, other: Option<f64>| match (to, other) {
                    (Some(to), _) => (to + snap.x) / 2.0,
                    (None, Some(other)) => snap.x - (other - snap.x) / 2.0,
                    (None, None) => snap.x,
                };
                let (from, to) = (reach(before, after), reach(after, before));
                let mut open: Option<(usize, u8)> = None;
                for (row, share) in shares.iter().chain(std::iter::once(&0.0)).enumerate() {
                    let depth = depth(share / top.max(f64::MIN_POSITIVE), look.logc);
                    let step =
                        (depth > 0.004).then(|| ((depth * 7.0).ceil() as u8).clamp(1, 7) - 1);
                    // Rows of one depth in a column are one patch.
                    if open.map(|o| o.1) != step {
                        if let Some((start, depth)) = open {
                            cells.push((from, to, rows[start], rows[row], depth));
                        }
                        open = step.map(|step| (row, step));
                    }
                }
            }
            let median = Line {
                class: "cg",
                range: Vec::new(),
                ..band("median", 3, 5, false)
            };
            Drawn {
                plot: chart::lines(key, &[median], x_range, shown, look_at(&cells)),
                legend: html! { span.ramp { "less" @for step in 0..7 { i.sw.(format!("q{step}")) {} } "more" } span { i.sw.cg {} "median" } },
                tails,
                counted: true,
                alone: snaps.len() == 1,
            }
        }
        Shape::Bars => {
            let grid = edges(shown.0, shown.1, BARS, log);
            let shares: Vec<Vec<f64>> = snaps
                .iter()
                .map(|s| {
                    grid.windows(2)
                        .map(|e| s.mass(e[0], e[1]) / s.count)
                        .collect()
                })
                .collect();
            let top = shares
                .iter()
                .flatten()
                .fold(0.0f64, |a, s| a.max(*s))
                .max(f64::MIN_POSITIVE);
            let heights: Vec<Vec<u16>> = shares
                .iter()
                .map(|shares| {
                    shares
                        .iter()
                        .map(|share| (depth(share / top, look.logc) * 1000.0).round() as u16)
                        .collect()
                })
                .collect();
            // The step shown: the one asked for, or the nearest to it; else the last.
            let pin = look
                .at
                .and_then(|at| {
                    (0..snaps.len()).min_by(|a, b| {
                        (snaps[*a].x - at)
                            .abs()
                            .total_cmp(&(snaps[*b].x - at).abs())
                    })
                })
                .unwrap_or(snaps.len() - 1);
            let place = |v: f64| {
                if log {
                    (v.ln() - shown.0.ln()) / (shown.1.ln() - shown.0.ln()) * 100.0
                } else {
                    (v - shown.0) / (shown.1 - shown.0) * 100.0
                }
            };
            let values: Vec<f64> = if log {
                log_ticks(shown.0, shown.1).2
            } else {
                ticks(shown.0, shown.1, 6).2
            };
            let values: Vec<f64> = values
                .into_iter()
                .filter(|v| *v >= shown.0 && *v <= shown.1)
                .collect();
            let step = |i: usize| {
                here(&View {
                    at: Some(snaps[i].x),
                    shape: Shape::Bars,
                    ..look.clone()
                })
            };
            let noun = match on {
                On::Own => "step ",
                _ => "",
            };
            let said: Vec<String> = snaps
                .iter()
                .zip(&heights)
                .map(|(snap, heights)| {
                    format!(
                        "{}:{}",
                        snap.x,
                        heights
                            .iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                })
                .collect();
            Drawn {
                plot: html! {
                    div.hist data-pin=(pin) data-bars=[(snaps.len() > 1).then(|| said.join(";"))] {
                        div.sp.bars {
                            (PreEscaped(format!(r#"<svg viewBox="0 0 1000 1000" preserveAspectRatio="none" role="img" aria-label="{} at one step, as bars"><path class="bars c0" d="{}"/></svg>"#,
                                key.replace(['"', '<', '&'], " "), bars(&heights[pin]))))
                            @for (value, words) in values.iter().zip(labels(&values)) { span.xt style=(format!("left:{:.2}%", place(*value))) { (words) } }
                        }
                        @if snaps.len() > 1 {
                            div.foot.steps {
                                span.at { (noun) b { (at_words(snaps[pin].x, on, offset)) } }
                                @if pin > 0 { a href=(step(pin - 1)) title="The step before" { "‹" } } @else { span.soft { "‹" } }
                                @if pin + 1 < snaps.len() { a href=(step(pin + 1)) title="The step after" { "›" } } @else { span.soft { "›" } }
                                span.by { "hover the steps below · a click keeps one" }
                            }
                            div.scrub { (bands()) }
                        }
                    }
                },
                legend: html! { span { "bars: the share of the values in each bin" @if snaps.len() == 1 { " · " (num(snaps[0].count)) " values" } } },
                tails,
                counted: true,
                alone: snaps.len() == 1,
            }
        }
    })
}

/// One distribution of several runs at one step, each run an outline over the others. A run
/// shows its snapshot nearest the step asked for, or its last. `here` gives the same screen
/// with the view changed.
pub fn overlay(
    key: &str,
    runs: &[(&'static str, &Dist)],
    look: &View,
    here: &dyn Fn(&View) -> String,
) -> Option<Markup> {
    let nearest = |dist: &Dist| -> Option<usize> {
        let last = dist.xs.len().min(dist.bins.len()).checked_sub(1)?;
        Some(match look.at {
            Some(at) => (0..=last).min_by(|a, b| {
                (dist.xs[*a] - at)
                    .abs()
                    .total_cmp(&(dist.xs[*b] - at).abs())
            })?,
            None => last,
        })
    };
    let chosen: Vec<(&'static str, Snap)> = runs
        .iter()
        .filter_map(|(class, dist)| {
            let i = nearest(dist)?;
            let bins: Vec<f64> = dist.bins[i].iter().map(|c| f64::from(*c)).collect();
            let snap = Snap::new(dist.xs[i], dist.lo[i], dist.hi[i], &bins);
            (snap.count > 0.0).then_some((*class, snap))
        })
        .collect();
    if chosen.is_empty() {
        return None;
    }
    let wide = |low: f64, high: f64| {
        chosen
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, (_, s)| {
                (a.0.min(s.quantile(low)), a.1.max(s.quantile(high)))
            })
    };
    let shown = if look.whole_y(key) {
        wide(0.0, 1.0)
    } else {
        wide(0.005, 0.995)
    };
    let shown = if shown.1 > shown.0 {
        shown
    } else {
        (shown.0 - 0.5, shown.1 + 0.5)
    };
    let log = look.log(key) && shown.0 > 0.0;
    let grid = edges(shown.0, shown.1, BARS, log);
    let shares: Vec<Vec<f64>> = chosen
        .iter()
        .map(|(_, s)| {
            grid.windows(2)
                .map(|e| s.mass(e[0], e[1]) / s.count)
                .collect()
        })
        .collect();
    let top = shares
        .iter()
        .flatten()
        .fold(0.0f64, |a, s| a.max(*s))
        .max(f64::MIN_POSITIVE);
    let width = 1000.0 / BARS as f64;
    let mut outlines = String::new();
    for ((class, _), shares) in chosen.iter().zip(&shares) {
        let mut d = String::from("M0 1000");
        for (i, share) in shares.iter().enumerate() {
            let up = 1000.0 - depth(share / top, look.logc) * 1000.0;
            let _ = write!(d, "V{up:.1}H{:.1}", (i + 1) as f64 * width);
        }
        let _ = write!(outlines, r#"<path class="ln {class}" d="{d}V1000"/>"#);
    }
    let place = |v: f64| {
        if log {
            (v.ln() - shown.0.ln()) / (shown.1.ln() - shown.0.ln()) * 100.0
        } else {
            (v - shown.0) / (shown.1 - shown.0) * 100.0
        }
    };
    let values: Vec<f64> = if log {
        log_ticks(shown.0, shown.1).2
    } else {
        ticks(shown.0, shown.1, 6).2
    };
    let values: Vec<f64> = values
        .into_iter()
        .filter(|v| *v >= shown.0 && *v <= shown.1)
        .collect();
    // The steps to walk through: those of the run that kept the most.
    let steps = runs
        .iter()
        .map(|(_, dist)| &dist.xs)
        .max_by_key(|xs| xs.len())?;
    let at = look.at.unwrap_or(chosen[0].1.x);
    let pin = (0..steps.len())
        .min_by(|a, b| (steps[*a] - at).abs().total_cmp(&(steps[*b] - at).abs()))?;
    let step = |i: usize| {
        here(&View {
            at: Some(steps[i]),
            ..look.clone()
        })
    };
    Some(html! {
        div.hist {
            div.sp.bars.over {
                (PreEscaped(format!(r#"<svg viewBox="0 0 1000 1000" preserveAspectRatio="none" role="img" aria-label="{} of {} runs at one step, as outlines">{outlines}</svg>"#,
                    key.replace(['"', '<', '&'], " "), chosen.len())))
                @for (value, words) in values.iter().zip(labels(&values)) { span.xt style=(format!("left:{:.2}%", place(*value))) { (words) } }
            }
            @if steps.len() > 1 {
                div.foot.steps {
                    span.at { "step " b { (num(steps[pin])) } }
                    @if pin > 0 { a href=(step(pin - 1)) title="The step before" { "‹" } } @else { span.soft { "‹" } }
                    @if pin + 1 < steps.len() { a href=(step(pin + 1)) title="The step after" { "›" } } @else { span.soft { "›" } }
                    span.by { "each run at its snapshot nearest this step" }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_gives_its_quantiles_and_the_mass_between_two_values() {
        // Four equal bins from 0 to 4 holding 1, 2, 4 and 1 values.
        let snap = Snap::new(7.0, 0.0, 4.0, &[1.0, 2.0, 4.0, 1.0]);
        assert_eq!(snap.count, 8.0);
        // Half the values lie below 2.25: one and two, then one of the third bin's four.
        assert_eq!(snap.quantile(0.5), 2.25);
        assert_eq!((snap.quantile(0.0), snap.quantile(1.0)), (0.0, 4.0));
        assert_eq!(snap.quantile(0.125), 1.0);
        // Mass: whole bins, parts of bins, and nothing outside.
        assert_eq!(snap.mass(1.0, 3.0), 6.0);
        assert_eq!(snap.mass(0.5, 1.5), 1.5);
        assert_eq!(snap.mass(-5.0, 0.0), 0.0);
        assert_eq!(snap.mass(-5.0, 50.0), 8.0);
        // Every value the same: all of it has a place.
        let one = Snap::new(0.0, 3.0, 3.0, &[5.0]);
        assert_eq!(one.mass(2.0, 4.0), 5.0);
        assert!((one.quantile(0.5) - 3.0).abs() < 1e-6);
    }

    #[test]
    fn snapshots_past_what_a_plot_holds_are_joined_and_none_is_lost() {
        let dist = Dist {
            xs: (0..10).map(f64::from).collect(),
            ts: Vec::new(),
            every: vec![1; 10],
            count: vec![4.0; 10],
            lo: (0..10).map(f64::from).collect(),
            hi: (0..10).map(|i| f64::from(i) + 2.0).collect(),
            mean: vec![0.0; 10],
            bins: vec![vec![1.0, 3.0]; 10],
        };
        let whole = snaps(&dist, &dist.xs, None, 160);
        assert_eq!(whole.len(), 10);
        assert_eq!(
            (whole[3].x, whole[3].lo, whole[3].hi, whole[3].count),
            (3.0, 3.0, 5.0, 4.0)
        );
        // Ten into at most four: threes, each at its last x, spanning all it joined.
        let joined = snaps(&dist, &dist.xs, None, 4);
        assert_eq!(
            joined.iter().map(|s| s.x).collect::<Vec<_>>(),
            [2.0, 5.0, 8.0, 9.0]
        );
        assert_eq!((joined[0].lo, joined[0].hi), (0.0, 4.0));
        assert!((joined.iter().map(|s| s.count).sum::<f64>() - 40.0).abs() < 1e-9);
        // A stretch of x keeps only what lies in it.
        assert_eq!(snaps(&dist, &dist.xs, Some((2.0, 4.0)), 160).len(), 3);
    }

    #[test]
    fn bars_are_drawn_from_heights_in_thousandths() {
        assert_eq!(
            bars(&[0, 500, 1000, 0]),
            "M250.6 1000V500H499.4V1000ZM500.6 1000V0H749.4V1000Z"
        );
        assert_eq!(depth(1.0, true), 1.0);
        assert!(depth(0.01, true) > 0.14 && depth(0.01, false) == 0.01);
        let log = edges(1.0, 100.0, 2, true);
        assert!((log[1] - 10.0).abs() < 1e-9);
    }
}
