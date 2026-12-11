//! Charts drawn by the server. The plot is an SVG that stretches with the screen; the words
//! around it are plain HTML at their own size, placed by percentages. No script.

use crate::stats::{labels, log_ticks, short, ticks, Stat};
use maud::{html, Markup, PreEscaped};
use std::fmt::Write;

pub struct Line {
    pub name: String,
    /// "c0" to "c3", or "cg" for grey.
    pub class: &'static str,
    pub dashed: bool,
    /// x, y, spread.
    pub points: Vec<(f64, f64, Option<f64>)>,
    /// Extra thin lines in the same colour: runs still running.
    pub thin: Vec<Vec<(f64, f64)>>,
    /// The lowest and the highest value sent at each point, when the point stands for several.
    /// Drawn as a band, so a spike stays on the plot. Empty: no band, or the spread makes one.
    pub range: Vec<(f64, f64)>,
    /// The line as sent, drawn faint under a smoothed one. Empty: `points` are as sent.
    pub raw: Vec<(f64, f64)>,
}

/// One place on a curve as it is drawn: x, the value, and the lowest and highest sent there.
pub type Spot = (f64, f64, f64, f64);

/// At most this many places are drawn of one curve: about two for each pixel across.
pub const DRAWN: usize = 600;

/// At most this many places of one line carry their true range when the band leaves the plot.
const CUT: usize = 40;

/// What is drawn of one curve: its kept points inside `range`, joined to at most `most` places.
/// Joining keeps the mean, the lowest and the highest, so nothing that was kept goes unseen.
pub fn shape(
    xs: &[f64],
    ys: &[f64],
    lo: &[f64],
    hi: &[f64],
    range: Option<(f64, f64)>,
    most: usize,
) -> Vec<Spot> {
    let all: Vec<Spot> = (0..xs.len().min(ys.len()))
        .map(|i| {
            (
                xs[i],
                ys[i],
                lo.get(i).copied().unwrap_or(ys[i]),
                hi.get(i).copied().unwrap_or(ys[i]),
            )
        })
        .filter(|s| s.0.is_finite() && s.1.is_finite())
        .filter(|s| range.is_none_or(|(from, to)| s.0 >= from && s.0 <= to))
        .collect();
    let group = all.len().div_ceil(most.max(1)).max(1);
    if group == 1 {
        return all;
    }
    all.chunks(group)
        .map(|part| {
            let n = part.len() as f64;
            (
                part.iter().map(|s| s.0).sum::<f64>() / n,
                part.iter().map(|s| s.1).sum::<f64>() / n,
                part.iter().map(|s| s.2).fold(f64::INFINITY, f64::min),
                part.iter().map(|s| s.3).fold(f64::NEG_INFINITY, f64::max),
            )
        })
        .collect()
}

/// A running average around each point: light at level 1, heavy at level 2. Points count
/// for less the farther they are, the same on both sides, so the smoothed line runs through
/// the middle of the noise without trailing behind it. How far it reaches grows with the
/// number of points, so a curve of a hundred points and one of a thousand look alike.
pub fn smoothed(ys: &[f64], level: u8) -> Vec<f64> {
    if level == 0 || ys.len() < 3 {
        return ys.to_vec();
    }
    let reach = (ys.len() as f64 / if level == 1 { 100.0 } else { 25.0 }).max(1.5);
    let keep = (-1.0 / reach).exp();
    // The weighted sums of what lies at or before each point, and at or after it.
    let run = |order: &mut dyn Iterator<Item = usize>| {
        let mut out = vec![(0.0, 0.0); ys.len()];
        let (mut sum, mut weight) = (0.0, 0.0);
        for i in order {
            sum = sum * keep + ys[i];
            weight = weight * keep + 1.0;
            out[i] = (sum, weight);
        }
        out
    };
    let before = run(&mut (0..ys.len()));
    let after = run(&mut (0..ys.len()).rev());
    (0..ys.len())
        .map(|i| (before[i].0 + after[i].0 - ys[i]) / (before[i].1 + after[i].1 - 1.0))
        .collect()
}

impl Line {
    /// One curve of one run, from its places: smoothed when asked, with the band of what was
    /// sent when a place stands for several values.
    pub fn of(name: String, class: &'static str, dashed: bool, spots: &[Spot], smooth: u8) -> Line {
        let ys: Vec<f64> = spots.iter().map(|s| s.1).collect();
        let drawn = smoothed(&ys, smooth);
        Line {
            name,
            class,
            dashed,
            points: spots
                .iter()
                .zip(&drawn)
                .map(|(s, y)| (s.0, *y, None))
                .collect(),
            thin: Vec::new(),
            range: if spots.iter().any(|s| s.2 < s.3) {
                spots.iter().map(|s| (s.2, s.3)).collect()
            } else {
                Vec::new()
            },
            raw: if smooth > 0 && spots.len() >= 3 {
                spots.iter().map(|s| (s.0, s.1)).collect()
            } else {
                Vec::new()
            },
        }
    }
}

/// The stretch of x and of y to draw these lines over. The y-axis holds the lines whole, and
/// of the bands of what was sent all but the farthest hundredth at each end: a few spikes do
/// not flatten everything else. Past the axis a band runs off the edge, where the readout
/// still gives its values.
pub fn span(lines: &[Line]) -> ((f64, f64), (f64, f64)) {
    let wide = |values: &mut dyn Iterator<Item = f64>| {
        values
            .filter(|v| v.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| {
                (a.0.min(v), a.1.max(v))
            })
    };
    let xs = wide(&mut lines.iter().flat_map(|l| l.points.iter().map(|p| p.0)));
    let line = wide(&mut lines.iter().flat_map(|l| {
        l.points
            .iter()
            .flat_map(|p| [p.1 - p.2.unwrap_or(0.0), p.1 + p.2.unwrap_or(0.0)])
            .chain(l.raw.iter().map(|p| p.1))
            .chain(l.thin.iter().flatten().map(|p| p.1))
    }));
    // The value a hundredth of the way in from one end of a sorted list.
    let inside = |mut values: Vec<f64>, from_top: bool| -> Option<f64> {
        values.retain(|v| v.is_finite());
        values.sort_by(f64::total_cmp);
        // With ten places or more, the single farthest one never sets the axis alone.
        let skip = if values.len() < 10 {
            0
        } else {
            values.len().div_ceil(100)
        };
        let at = if from_top {
            values.len().checked_sub(skip + 1)?
        } else {
            skip
        };
        values.get(at).copied()
    };
    let low = inside(
        lines
            .iter()
            .flat_map(|l| l.range.iter().map(|r| r.0))
            .collect(),
        false,
    );
    let high = inside(
        lines
            .iter()
            .flat_map(|l| l.range.iter().map(|r| r.1))
            .collect(),
        true,
    );
    let ys = (
        low.map_or(line.0, |low| line.0.min(low)),
        high.map_or(line.1, |high| line.1.max(high)),
    );
    (xs, ys)
}

/// What an address asks of the charts on a screen. Nothing here is stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// The curves on a log axis.
    pub logs: Vec<String>,
    /// 0: as sent. 1 and 2: smoothed, and more so.
    pub smooth: u8,
    /// A stretch of x, and the x-axis it was picked on, such as "examples". Curves along
    /// another x-axis stay whole.
    pub zoom: Option<(f64, f64, String)>,
}

impl View {
    /// From the parts of an address: `log`, `smooth`, `x` ("from,to") and `by`.
    pub fn read(part: &dyn Fn(&str) -> Option<String>) -> View {
        let zoom = part("x").and_then(|x| {
            let (from, to) = x.split_once(',')?;
            let (from, to) = (
                from.trim().parse::<f64>().ok()?,
                to.trim().parse::<f64>().ok()?,
            );
            (from.is_finite() && to.is_finite() && to > from)
                .then(|| (from, to, part("by").unwrap_or_default()))
        });
        View {
            logs: logs(part("log").as_deref()),
            smooth: match part("smooth").as_deref() {
                Some("1") => 1,
                Some("2") => 2,
                _ => 0,
            },
            zoom,
        }
    }

    /// The parts of an address that say this, in a fixed order. None: left out.
    pub fn parts(&self) -> [(&'static str, Option<String>); 4] {
        [
            ("log", listed(&self.logs)),
            ("smooth", (self.smooth > 0).then(|| self.smooth.to_string())),
            (
                "x",
                self.zoom
                    .as_ref()
                    .map(|(from, to, _)| format!("{from},{to}")),
            ),
            (
                "by",
                self.zoom
                    .as_ref()
                    .map(|z| z.2.clone())
                    .filter(|by| !by.is_empty()),
            ),
        ]
    }

    /// The same as the end of an address: "log=loss&smooth=1", or nothing.
    pub fn query(&self) -> String {
        self.parts()
            .into_iter()
            .filter_map(|(name, value)| Some(format!("{name}={}", crate::page::encode(&value?))))
            .collect::<Vec<_>>()
            .join("&")
    }

    pub fn log(&self, key: &str) -> bool {
        self.logs.iter().any(|k| k == key)
    }

    /// With one curve's axis switched.
    pub fn switched(&self, key: &str) -> View {
        View {
            logs: logs(switched(&self.logs, key).as_deref()),
            ..self.clone()
        }
    }

    /// One step on: as sent, smooth, smoother, and round again.
    pub fn smoother(&self) -> View {
        View {
            smooth: (self.smooth + 1) % 3,
            ..self.clone()
        }
    }

    /// Without the zoom.
    pub fn whole(&self) -> View {
        View {
            zoom: None,
            ..self.clone()
        }
    }

    /// The zoom, for a curve along this x-axis.
    pub fn range(&self, by: Option<&str>) -> Option<(f64, f64)> {
        self.zoom
            .as_ref()
            .filter(|z| z.2 == by.unwrap_or(""))
            .map(|z| (z.0, z.1))
    }
}

/// How a chart is drawn.
#[derive(Clone, Copy, Default)]
pub struct Look<'a> {
    /// Write a name and a value at the highest and the lowest end.
    pub named: bool,
    /// A log axis for the values. Everything at or below zero then sits on a strip at the
    /// bottom, so nothing that was sent leaves the plot.
    pub log: bool,
    /// What x counts, such as "examples". Charts along the same x share the hover line and
    /// the zoom.
    pub by: &'a str,
}

/// The links beside a chart that change how the charts of a screen are drawn. Each `href` is
/// the same screen with that one change made.
pub fn smooth_link(href: &str, smooth: u8) -> Markup {
    html! { a.scale href=(href) { (["smooth", "smoother", "as sent"][usize::from(smooth.min(2))]) } }
}

pub fn whole_link(href: &str) -> Markup {
    html! { a.scale href=(href) { "zoom out" } }
}

/// Four hues, then the same four dashed, then grey.
pub fn class(colour: Option<usize>) -> (&'static str, bool) {
    match colour {
        Some(i) if i < 8 => (["c0", "c1", "c2", "c3"][i % 4], i >= 4),
        _ => ("cg", false),
    }
}

/// How much of a log plot's height holds the values above zero, when some are not: the rest
/// is a strip at the bottom where everything at or below zero sits.
const ABOVE: f64 = 92.0;

/// The curves an address asks to see on a log axis: the value of its `log` part.
pub fn logs(asked: Option<&str>) -> Vec<String> {
    asked
        .into_iter()
        .flat_map(|list| list.split(','))
        .filter(|key| !key.is_empty())
        .map(|key| key.replace("%2C", ",").replace("%25", "%"))
        .collect()
}

/// The `log` part of an address for these curves; none, and the address has no such part.
pub fn listed(logs: &[String]) -> Option<String> {
    let list: Vec<String> = logs
        .iter()
        .map(|key| key.replace('%', "%25").replace(',', "%2C"))
        .collect();
    (!list.is_empty()).then(|| list.join(","))
}

/// The `log` part of an address with one curve switched: on if it was off, off if it was on.
pub fn switched(logs: &[String], key: &str) -> Option<String> {
    let mut keys: Vec<String> = logs.iter().filter(|k| *k != key).cloned().collect();
    if keys.len() == logs.len() {
        keys.push(key.to_string());
    }
    listed(&keys)
}

/// The link beside a chart that switches its axis. `href` is the same screen with the switch made.
pub fn scale_link(href: &str, log: bool) -> Markup {
    html! { a.scale href=(href) { @if log { "linear scale" } @else { "log scale" } } }
}

/// Draws lines over a shared x and y. Without the hover script the plot reads the same.
pub fn lines(label: &str, lines: &[Line], x: (f64, f64), y: (f64, f64), look: Look) -> Markup {
    let (named, log) = (look.named, look.log);
    // The values a log axis has to hold: the lines themselves, not their bands.
    let values = || {
        lines.iter().flat_map(|l| {
            l.points
                .iter()
                .map(|p| p.1)
                .chain(l.thin.iter().flatten().map(|p| p.1))
                .chain(l.raw.iter().map(|p| p.1))
        })
    };
    let positive = values()
        .filter(|v| *v > 0.0 && v.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| {
            (a.0.min(v), a.1.max(v))
        });
    let log = log && positive.0.is_finite();
    let strip = log && values().any(|v| v <= 0.0);
    let (y0, y1, mut y_marks) = if log {
        log_ticks(positive.0, positive.1)
    } else {
        ticks(y.0, y.1, 3)
    };
    // Above the strip, a lowest mark that is no power of ten would crowd the strip's own.
    if strip && y_marks.len() > 2 && y_marks[0].log10().fract().abs() > 1e-9 {
        y_marks.remove(0);
    }
    let (x0, x1) = if x.1 > x.0 { x } else { (x.0, x.0 + 1.0) };
    // A thinned curve starts and ends at the middle of a stretch, a hair inside the round
    // values it really runs between: the axis takes the round value when it is that close.
    let (round0, round1, x_marks) = ticks(x0, x1, 4);
    let near = (x1 - x0) * 0.03;
    let x0 = if x0 - round0 <= near { round0 } else { x0 };
    let x1 = if round1 - x1 <= near { round1 } else { x1 };
    let x_marks: Vec<f64> = x_marks
        .into_iter()
        .filter(|m| *m >= x0 && *m <= x1)
        .collect();
    let above = if strip { ABOVE } else { 100.0 };
    let px = |x: f64| (x - x0) / (x1 - x0) * 100.0;
    // Where a value would sit, down the plot in percent, were the plot tall enough.
    let place = |y: f64| {
        if !log {
            (y1 - y) / (y1 - y0) * 100.0
        } else if y > 0.0 {
            (y1 - y.log10()) / (y1 - y0) * above
        } else {
            100.0
        }
    };
    let py = |y: f64| {
        if log && y > 0.0 {
            place(y).clamp(0.0, above)
        } else {
            place(y)
        }
    };
    let at = |x: f64, y: f64| format!("{:.1} {:.1}", px(x) * 10.0, py(y) * 10.0);

    let mut svg = String::new();
    for mark in &y_marks {
        let _ = write!(
            svg,
            r#"<path class="g" d="M0 {0:.1}H1000"/>"#,
            py(*mark) * 10.0
        );
    }
    if strip {
        svg.push_str(r#"<path class="g" d="M0 1000H1000"/>"#);
    }
    // Grey first and the first row last, so the rows a reader looks at first lie on top.
    let order = || {
        lines
            .iter()
            .rev()
            .filter(|l| l.class == "cg")
            .chain(lines.iter().rev().filter(|l| l.class != "cg"))
    };
    for line in order() {
        // The band: what was sent around each place, or the spread between runs.
        let ranged = line.range.len() == line.points.len() && !line.range.is_empty();
        if !ranged && !line.points.iter().any(|p| p.2.is_some()) {
            continue;
        }
        let value = |i: usize, up: bool| {
            let p = line.points[i];
            match (ranged, up) {
                (true, true) => line.range[i].1,
                (true, false) => line.range[i].0,
                (false, true) => p.1 + p.2.unwrap_or(0.0),
                (false, false) => p.1 - p.2.unwrap_or(0.0),
            }
        };
        // A band stops at the edge of the plot. Where values were sent past the edge, the
        // true lowest and highest go along for the readout: the farthest ones first.
        let floor = if log { above } else { 100.0 };
        let below_zero = |y: f64| log && y <= 0.0;
        let held = |y: f64| {
            if below_zero(y) {
                100.0
            } else {
                place(y).clamp(0.0, floor)
            }
        };
        let past = |y: f64| {
            if below_zero(y) {
                0.0
            } else {
                (0.0 - place(y)).max(place(y) - floor).max(0.0)
            }
        };
        let count = line.points.len();
        let d: Vec<String> = (0..count)
            .map(|i| (i, true))
            .chain((0..count).rev().map(|i| (i, false)))
            .map(|(i, up)| {
                format!(
                    "{:.1} {:.1}",
                    px(line.points[i].0) * 10.0,
                    held(value(i, up)) * 10.0
                )
            })
            .collect();
        let mut cut: Vec<(usize, f64)> = (0..count)
            .filter(|_| ranged)
            .map(|i| (i, past(value(i, true)).max(past(value(i, false)))))
            .filter(|(_, far)| *far > 0.05)
            .collect();
        cut.sort_by(|a, b| b.1.total_cmp(&a.1));
        let cut: Vec<String> = cut
            .iter()
            .take(CUT)
            .map(|(i, _)| format!("{i}:{}:{}", short(value(*i, false)), short(value(*i, true))))
            .collect();
        let told = if ranged {
            let name = line
                .name
                .replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;");
            format!(r#" data-band="{name}" data-cut="{}""#, cut.join(";"))
        } else {
            String::new()
        };
        let _ = write!(
            svg,
            r#"<path class="bd {}"{told} d="M{}Z"/>"#,
            line.class,
            d.join(" ")
        );
    }
    for line in order() {
        let dash = if line.dashed { " dash" } else { "" };
        for thin in line.thin.iter().filter(|t| !t.is_empty()) {
            let d: Vec<String> = thin.iter().map(|p| at(p.0, p.1)).collect();
            let _ = write!(
                svg,
                r#"<path class="ln thin {}{dash}" d="M{}"/>"#,
                line.class,
                d.join(" ")
            );
        }
        let name = line
            .name
            .replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;");
        if !line.raw.is_empty() {
            let d: Vec<String> = line.raw.iter().map(|p| at(p.0, p.1)).collect();
            let _ = write!(
                svg,
                r#"<path class="ln raw {}" data-of="{name}" d="M{}"/>"#,
                line.class,
                d.join(" ")
            );
        }
        if !line.points.is_empty() {
            let d: Vec<String> = line.points.iter().map(|p| at(p.0, p.1)).collect();
            let _ = write!(
                svg,
                r#"<path class="ln {}{dash}" data-n="{name}" d="M{}"/>"#,
                line.class,
                d.join(" ")
            );
        }
    }

    // Where each coloured line ends: a dot, and a name on the highest and the lowest.
    let ends: Vec<(&Line, f64, f64)> = lines
        .iter()
        .filter(|l| l.class != "cg")
        .filter_map(|l| l.points.last().map(|p| (l, p.0, p.1)))
        .collect();
    let top = ends
        .iter()
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|e| e.0.name.as_str());
    let bottom = ends
        .iter()
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|e| e.0.name.as_str())
        .filter(|_| ends.len() > 1);
    html! {
        // The ranges let the hover script turn a place on the plot back into values.
        // On a log axis the two ends are powers of ten, and the last number is how far down
        // the plot the values above zero reach.
        @let range = if log { format!("{x0} {x1} {y0} {y1} log {}", above * 10.0) } else { format!("{x0} {x1} {y0} {y1}") };
        div.chart data-r=(range) data-x=(look.by) {
            (PreEscaped(format!(r#"<svg viewBox="0 0 1000 1000" preserveAspectRatio="none" role="img" aria-label="{}">{svg}</svg>"#, label.replace(['"', '<', '&'], " "))))
            @for (mark, words) in y_marks.iter().zip(labels(&y_marks)) {
                span.yt style=(format!("top:{:.2}%", py(*mark))) { (words) }
            }
            @if strip { span.yt style="top:100%" { "≤ 0" } }
            @for (mark, words) in x_marks.iter().zip(labels(&x_marks)) {
                @let place = px(*mark);
                span.xt.first[place < 0.5].last[place > 99.5] style=(format!("left:{place:.2}%")) { (words) }
            }
            @for (line, x, y) in &ends {
                @let (left, down) = (px(*x), py(*y));
                i.end.(line.class) style=(format!("left:{left:.2}%;top:{down:.2}%")) title=(format!("{}: {}", line.name, short(*y))) {}
                @let name = Some(line.name.as_str());
                @if named && (name == top || name == bottom) {
                    // Above the highest end and below the lowest, unless that would leave the plot.
                    @let above = if name == top { down > 9.0 } else { down > 91.0 };
                    span.lab.up[above].dn[!above] style=(format!("right:{:.2}%;top:{down:.2}%", 100.0 - left)) {
                        (line.name) " " (short(*y))
                    }
                }
            }
        }
    }
}

/// One row's mean and spread on a shared scale, with the baseline's mean as a dashed line.
/// Plain boxes placed by percentages, so the plot takes whatever width the table has to spare.
pub fn whisker(stat: Option<&Stat>, scale: (f64, f64), baseline: Option<f64>) -> Markup {
    let at = |v: f64| ((v - scale.0) / (scale.1 - scale.0) * 100.0).clamp(0.0, 100.0);
    html! {
        div.rp {
            @if let Some(base) = baseline { i.b style=(format!("left:{:.2}%", at(base))) {} }
            @if let Some(stat) = stat {
                @if let Some(sd) = stat.sd {
                    @let (from, to) = (at(stat.mean - sd), at(stat.mean + sd));
                    i.w style=(format!("left:{from:.2}%;width:{:.2}%", to - from)) {}
                }
                i.d style=(format!("left:{:.2}%", at(stat.mean))) title=(crate::stats::plus_minus(stat)) {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[(f64, f64)]) -> Line {
        Line {
            name: "a".into(),
            class: "c0",
            dashed: false,
            points: points.iter().map(|p| (p.0, p.1, None)).collect(),
            thin: Vec::new(),
            range: Vec::new(),
            raw: Vec::new(),
        }
    }

    const LOG: Look = Look {
        named: false,
        log: true,
        by: "",
    };
    const LINEAR: Look = Look {
        named: false,
        log: false,
        by: "",
    };

    #[test]
    fn joining_for_the_screen_loses_no_spike_and_respects_the_zoom() {
        let xs: Vec<f64> = (0..1000).map(f64::from).collect();
        let mut ys = vec![1.0; 1000];
        ys[777] = 50.0;
        let spots = shape(&xs, &ys, &[], &[], None, 100);
        assert_eq!(spots.len(), 100);
        // Ten points to a place: the spike raises its mean a little and its highest fully.
        assert_eq!(spots[77], (774.5, 5.9, 1.0, 50.0));
        assert!(spots.iter().filter(|s| s.3 > 1.0).count() == 1);
        // Few enough points: each as it is. A range kept by the store is used.
        let whole = shape(
            &[0.0, 1.0],
            &[2.0, 3.0],
            &[1.0, 3.0],
            &[4.0, 3.0],
            None,
            100,
        );
        assert_eq!(whole, [(0.0, 2.0, 1.0, 4.0), (1.0, 3.0, 3.0, 3.0)]);
        // Zoomed: only what lies inside, and then joined less.
        let near = shape(&xs, &ys, &[], &[], Some((700.0, 799.0)), 100);
        assert_eq!(near.len(), 100);
        assert_eq!(near[77], (777.0, 50.0, 50.0, 50.0));
    }

    #[test]
    fn smoothing_follows_the_trend_and_leaves_flat_lines_alone() {
        assert_eq!(smoothed(&[2.0; 40], 2), [2.0; 40]);
        // A sawtooth around a rising line.
        let ys: Vec<f64> = (0..400)
            .map(|i| f64::from(i) / 100.0 + if i % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        let rough = |v: &[f64]| v.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>();
        let (some, more) = (smoothed(&ys, 1), smoothed(&ys, 2));
        assert!(rough(&some) < rough(&ys) / 5.0 && rough(&more) < rough(&some));
        // It runs through the middle of the noise, without trailing: half-way along the
        // trend is at 2, and the ends stay near the trend's own ends.
        assert!((more[200] - 2.0).abs() < 0.05, "{}", more[200]);
        assert!(
            more[0].abs() < 0.3 && (more[399] - 4.0).abs() < 0.3,
            "{} {}",
            more[0],
            more[399]
        );
        assert_eq!(smoothed(&ys, 0), ys);
    }

    #[test]
    fn a_line_of_joined_points_draws_its_band_and_a_smoothed_one_its_raw_twin() {
        let spots = [
            (0.0, 5.0, 0.0, 10.0),
            (1.0, 5.0, 5.0, 5.0),
            (2.0, 5.0, 4.0, 6.0),
        ];
        let plain = Line::of("a".into(), "c0", false, &spots, 0);
        assert!(plain.raw.is_empty() && plain.range.len() == 3);
        // A flat line: the axis takes the whole band.
        let ((x0, x1), (y0, y1)) = span(std::slice::from_ref(&plain));
        assert_eq!((x0, x1, y0, y1), (0.0, 2.0, 0.0, 10.0));
        let drawn = lines(
            "k",
            std::slice::from_ref(&plain),
            (x0, x1),
            (y0, y1),
            LINEAR,
        )
        .into_string();
        // The band runs along the highest values and back along the lowest.
        assert!(drawn.contains(r#"class="bd c0" data-band="a" data-cut="" d="M0.0 0.0 500.0 500.0 1000.0 400.0 1000.0 600.0 500.0 500.0 0.0 1000.0Z""#), "{drawn}");
        assert!(!drawn.contains("data-of"));

        // A line that moves under a band, and one spike far above it among many places: the
        // axis holds the usual band and lets the spike run off the top, where its true range
        // goes along for the readout.
        let spots: Vec<Spot> = (0..200)
            .map(|i| {
                let y = 2.0 + f64::from(i) / 100.0;
                (
                    f64::from(i),
                    y,
                    y - 0.5,
                    if i == 120 { 90.0 } else { y + 0.5 },
                )
            })
            .collect();
        let spiky = Line::of("a".into(), "c0", false, &spots, 0);
        let (xs, (y0, y1)) = span(std::slice::from_ref(&spiky));
        assert!(
            (y0 - 1.52).abs() < 1e-9 && (y1 - 4.48).abs() < 1e-9,
            "{y0} {y1}"
        );
        let drawn = lines("k", std::slice::from_ref(&spiky), xs, (y0, y1), LINEAR).into_string();
        assert!(drawn.contains(r#"data-cut="120:2.7:90""#), "{drawn}");
        let smooth = Line::of("a".into(), "c0", false, &spots, 1);
        let drawn = lines(
            "k",
            &[smooth],
            (x0, x1),
            (y0, y1),
            Look {
                by: "examples",
                ..LINEAR
            },
        )
        .into_string();
        assert!(
            drawn.contains(r#"class="ln raw c0" data-of="a""#)
                && drawn.contains(r#"data-x="examples""#)
        );
        // No range to show: no band.
        let exact = Line::of(
            "a".into(),
            "c0",
            false,
            &[(0.0, 1.0, 1.0, 1.0), (1.0, 2.0, 2.0, 2.0)],
            0,
        );
        assert!(exact.range.is_empty());
    }

    #[test]
    fn what_an_address_asks_of_the_charts_survives_the_round_trip() {
        let part = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|p| p.0 == name).map(|p| p.1.to_string())
        };
        let look = View::read(&part(&[
            ("log", "loss,a%2Cb"),
            ("smooth", "2"),
            ("x", "120,480.5"),
            ("by", "examples"),
        ]));
        assert_eq!(look.logs, ["loss", "a,b"]);
        assert_eq!(
            (look.smooth, look.zoom.clone()),
            (2, Some((120.0, 480.5, "examples".to_string())))
        );
        assert_eq!(
            look.query(),
            "log=loss%2Ca%252Cb&smooth=2&x=120%2C480.5&by=examples"
        );
        // The zoom holds for curves along the x-axis it was made on.
        assert_eq!(look.range(Some("examples")), Some((120.0, 480.5)));
        assert_eq!(look.range(Some("seconds")), None);
        assert_eq!(look.range(None), None);
        // Round the smoothing goes, and out the zoom.
        assert_eq!(look.smoother().smooth, 0);
        assert_eq!(View::default().smoother().smoother().smooth, 2);
        assert_eq!(look.whole().query(), "log=loss%2Ca%252Cb&smooth=2");
        // Nonsense asks for nothing.
        let none = View::read(&part(&[("smooth", "9"), ("x", "5,1"), ("log", "")]));
        assert_eq!(none, View::default());
        assert_eq!(none.query(), "");
        assert_eq!(
            View::read(&part(&[("x", "0,9")])).range(None),
            Some((0.0, 9.0))
        );
    }

    #[test]
    fn the_log_part_of_an_address_names_curves_whatever_their_names() {
        let none: Vec<String> = Vec::new();
        assert_eq!(switched(&none, "loss").as_deref(), Some("loss"));
        let both = logs(switched(&logs(Some("loss")), "a,b 100%").as_deref());
        assert_eq!(both, ["loss", "a,b 100%"]);
        assert_eq!(switched(&both, "loss").as_deref(), Some("a%2Cb 100%25"));
        assert_eq!(switched(&logs(Some("loss")), "loss"), None);
        assert!(logs(Some("")).is_empty() && logs(None).is_empty());
    }

    #[test]
    fn a_log_axis_places_decades_evenly() {
        let drawn = lines(
            "loss",
            &[line(&[(0.0, 100.0), (1.0, 10.0), (2.0, 1.0)])],
            (0.0, 2.0),
            (1.0, 100.0),
            LOG,
        )
        .into_string();
        // 100, 10 and 1 sit at the top, the middle and the bottom.
        assert!(
            drawn.contains(r#"d="M0.0 0.0 500.0 500.0 1000.0 1000.0""#),
            "{drawn}"
        );
        assert!(drawn.contains(r#"data-r="0 2 0 2 log 1000""#));
        // The same points on a linear axis: 10 sits near the bottom.
        let linear = lines(
            "loss",
            &[line(&[(0.0, 100.0), (1.0, 10.0), (2.0, 1.0)])],
            (0.0, 2.0),
            (1.0, 100.0),
            LINEAR,
        )
        .into_string();
        assert!(linear.contains("500.0 900.0") && !linear.contains("log"));
    }

    #[test]
    fn values_at_or_below_zero_stay_on_a_log_plot_in_a_strip() {
        let drawn = lines(
            "left",
            &[line(&[(0.0, 10.0), (1.0, 1.0), (2.0, 0.0), (3.0, -4.0)])],
            (0.0, 3.0),
            (-4.0, 10.0),
            LOG,
        )
        .into_string();
        // 10 at the top, 1 where the values above zero end, zero and less on the bottom line.
        assert!(
            drawn.contains("0.0 0.0 333.3 920.0 666.7 1000.0 1000.0 1000.0"),
            "{drawn}"
        );
        assert!(drawn.contains("≤ 0") && drawn.contains("log 920"));
        // Nothing above zero: a log axis has nothing to hold, so the plot stays linear.
        let flat = lines(
            "left",
            &[line(&[(0.0, 0.0), (1.0, -1.0)])],
            (0.0, 1.0),
            (-1.0, 0.0),
            LOG,
        )
        .into_string();
        assert!(!flat.contains("log"));
    }
}
