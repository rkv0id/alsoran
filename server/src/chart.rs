//! Charts drawn by the server. The plot is an SVG that stretches with the screen; the words
//! around it are plain HTML at their own size, placed by percentages. Every chart reads the
//! same without the script.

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
    /// A curve read against another axis than the one the chart shows: its own lowest and
    /// highest. It is drawn faint and fitted to the plot's height, for its shape alone.
    pub own: Option<(f64, f64)>,
    /// Only its band is drawn: the line through it belongs to another.
    pub bare: bool,
}

/// A patch of a plot between two x and two y, filled by how much lies there: 0 to 6.
pub type Cell = (f64, f64, f64, f64, u8);

/// At most this many places are drawn of one curve: about two for each pixel across.
pub const DRAWN: usize = 600;

/// At most this many places of one line carry their true range when the band leaves the plot.
const CUT: usize = 40;

/// How much of a log plot's height holds the values above zero, when some are not: the rest
/// is a strip at the bottom where everything at or below zero sits.
const ABOVE: f64 = 92.0;

/// The same across: how much of a log plot's width is left of the values above zero, for
/// everything at or below zero.
const LEFT: f64 = 8.0;

/// What x a chart runs along.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum On {
    /// What the metric itself counts: steps, examples.
    #[default]
    Own,
    /// Seconds since the run started.
    Elapsed,
    /// The time of day.
    Clock,
}

impl On {
    pub const ALL: [On; 3] = [On::Own, On::Elapsed, On::Clock];

    fn word(self) -> Option<&'static str> {
        match self {
            On::Own => None,
            On::Elapsed => Some("time"),
            On::Clock => Some("clock"),
        }
    }

    /// The name of the x-axis a curve is drawn along: its own, or the one every curve shares.
    /// Charts along the same axis share the hover line and the zoom.
    pub fn by(self, own: Option<&str>) -> &str {
        match self {
            On::Own => own.unwrap_or(""),
            On::Elapsed => "~time",
            On::Clock => "~clock",
        }
    }
}

/// How a curve is smoothed. Gaussian and the running average look both ways from each place,
/// so they suit a run that has ended; the two moving averages only look back, so what they
/// drew of a run that is still going never moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Smoother {
    #[default]
    None,
    Gaussian,
    Average,
    /// TensorBoard's exponential moving average, point by point.
    Ema,
    /// The same, weighed by how far apart points lie along the axis: W&B's default.
    Twema,
}

impl Smoother {
    pub const ALL: [(Smoother, &'static str, &'static str); 5] = [
        (Smoother::None, "", "off"),
        (Smoother::Gaussian, "gaussian", "Gaussian"),
        (Smoother::Average, "average", "running average"),
        (Smoother::Ema, "ema", "EMA"),
        (Smoother::Twema, "twema", "time-weighted EMA"),
    ];

    fn word(self) -> &'static str {
        Self::ALL.iter().find(|s| s.0 == self).map_or("", |s| s.1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Smooth {
    pub how: Smoother,
    /// From 0 to 1: how much.
    pub strength: f64,
}

impl Default for Smooth {
    fn default() -> Self {
        Smooth {
            how: Smoother::None,
            strength: 0.5,
        }
    }
}

impl Smooth {
    pub fn on(&self) -> bool {
        self.how != Smoother::None
    }
}

/// The points of one curve as they are kept, along the x the chart runs on. A list that is
/// empty stands for "each point is its own": its own lowest and highest, one point.
#[derive(Clone, Copy)]
pub struct Kept<'a> {
    pub xs: &'a [f64],
    pub ys: &'a [f64],
    pub lo: &'a [f64],
    pub hi: &'a [f64],
    pub counts: &'a [i32],
}

/// One place of a curve as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f64,
    /// The mean of what was sent here, and the lowest and the highest.
    pub y: f64,
    pub lo: f64,
    pub hi: f64,
    /// The value drawn: the mean, or what smoothing makes of it.
    pub s: f64,
    /// How far along the axis as shown, from 0 to 1, and how many points stand here.
    pub u: f64,
    pub w: f64,
}

/// How far along an axis a value lies, from 0 to 1. On a log axis everything at or below
/// zero lies at the very start, and the rest shares what is left of the axis when `strip`.
pub fn along(x: f64, low: f64, high: f64, log: bool, strip: bool) -> f64 {
    if !log {
        return if high > low {
            (x - low) / (high - low)
        } else {
            0.5
        };
    }
    if x <= 0.0 {
        return 0.0;
    }
    let left = if strip { LEFT / 100.0 } else { 0.0 };
    let part = if high > low {
        (x.log10() - low.log10()) / (high.log10() - low.log10())
    } else {
        0.5
    };
    left + (1.0 - left) * part
}

/// What is drawn of one curve: its kept points inside `range`, joined to at most `most`
/// places that lie evenly along the axis as it is shown, linear or log. Joining keeps the
/// mean, the lowest and the highest, so nothing that was kept goes unseen. A curve of fewer
/// points is drawn point by point.
pub fn place(
    kept: Kept,
    smooth: Smooth,
    range: Option<(f64, f64)>,
    log: bool,
    most: usize,
) -> Vec<Place> {
    let n = kept.xs.len().min(kept.ys.len());
    let count = |i: usize| kept.counts.get(i).map_or(1.0, |c| f64::from((*c).max(1)));
    let sound: Vec<usize> = (0..n)
        .filter(|i| kept.xs[*i].is_finite() && kept.ys[*i].is_finite())
        .collect();
    let extent = |of: &[usize]| {
        of.iter()
            .map(|i| kept.xs[*i])
            .filter(|x| !log || *x > 0.0)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, x| {
                (a.0.min(x), a.1.max(x))
            })
    };
    // The smoothers that only look back run over the whole curve, zoomed or not: what they
    // say of a point never depends on what is shown.
    let whole = extent(&sound);
    let strip = |of: &[usize]| log && of.iter().any(|i| kept.xs[*i] <= 0.0);
    let back: Option<Vec<f64>> = match smooth.how {
        Smoother::Ema => Some(ema(
            &sound.iter().map(|i| kept.ys[*i]).collect::<Vec<_>>(),
            &sound.iter().map(|i| count(*i)).collect::<Vec<_>>(),
            smooth.strength,
        )),
        Smoother::Twema => {
            let cut = strip(&sound);
            Some(twema(
                &sound
                    .iter()
                    .map(|i| along(kept.xs[*i], whole.0, whole.1, log, cut))
                    .collect::<Vec<_>>(),
                &sound.iter().map(|i| kept.ys[*i]).collect::<Vec<_>>(),
                smooth.strength,
            ))
        }
        _ => None,
    };
    let inside: Vec<(usize, usize)> = sound
        .iter()
        .enumerate()
        .filter(|(_, i)| range.is_none_or(|(from, to)| kept.xs[**i] >= from && kept.xs[**i] <= to))
        .map(|(at, i)| (at, *i))
        .collect();
    if inside.is_empty() {
        return Vec::new();
    }
    let shown: Vec<usize> = inside.iter().map(|(_, i)| *i).collect();
    let (low, high) = extent(&shown);
    let cut = strip(&shown);
    let one = |at: usize, i: usize| {
        let y = kept.ys[i];
        Place {
            x: kept.xs[i],
            y,
            lo: kept.lo.get(i).copied().unwrap_or(y),
            hi: kept.hi.get(i).copied().unwrap_or(y),
            s: back.as_ref().map_or(y, |back| back[at]),
            u: along(kept.xs[i], low, high, log, cut),
            w: count(i),
        }
    };
    let mut places: Vec<Place> = if inside.len() <= most {
        inside.iter().map(|(at, i)| one(*at, *i)).collect()
    } else {
        // One place for each stretch of the axis that holds anything: weighed means, and the
        // lowest and highest of all that lies there.
        let mut slots: Vec<Option<Place>> = vec![None; most];
        for (at, i) in &inside {
            let p = one(*at, *i);
            let slot = &mut slots[((p.u * most as f64) as usize).min(most - 1)];
            *slot = Some(match *slot {
                None => Place {
                    x: p.x * p.w,
                    y: p.y * p.w,
                    s: p.s * p.w,
                    ..p
                },
                Some(have) => Place {
                    x: have.x + p.x * p.w,
                    y: have.y + p.y * p.w,
                    s: have.s + p.s * p.w,
                    lo: have.lo.min(p.lo),
                    hi: have.hi.max(p.hi),
                    u: 0.0,
                    w: have.w + p.w,
                },
            });
        }
        slots
            .into_iter()
            .flatten()
            .map(|sum| {
                let x = sum.x / sum.w;
                Place {
                    x,
                    y: sum.y / sum.w,
                    s: sum.s / sum.w,
                    u: along(x, low, high, log, cut),
                    ..sum
                }
            })
            .collect()
    };
    places.sort_by(|a, b| a.u.total_cmp(&b.u).then(a.x.total_cmp(&b.x)));
    match smooth.how {
        // At full strength a place is read with all that lies within about a sixth of the
        // plot on either side.
        Smoother::Gaussian => around(&mut places, 0.08 * smooth.strength.powi(2), true),
        Smoother::Average => around(&mut places, 0.1 * smooth.strength.powi(2), false),
        _ => {}
    }
    places
}

/// Smooths by what lies around each place, the same on both sides, weighed by how many
/// points stand there. `reach` is a share of the axis as shown: the width of a bell
/// (Gaussian), or how far a flat window reaches each way (running average). Distance is
/// measured along the axis, so unevenly spaced points and log axes need nothing special.
fn around(places: &mut [Place], reach: f64, bell: bool) {
    if places.len() < 3 || reach <= 0.0 {
        return;
    }
    let far = if bell { 3.0 * reach } else { reach };
    let mut first = 0;
    let smoothed: Vec<f64> = (0..places.len())
        .map(|i| {
            let here = places[i].u;
            while places[first].u < here - far {
                first += 1;
            }
            let (mut sum, mut weight) = (0.0, 0.0);
            for p in places[first..].iter().take_while(|p| p.u <= here + far) {
                let k = if bell {
                    p.w * (-0.5 * ((p.u - here) / reach).powi(2)).exp()
                } else {
                    p.w
                };
                sum += k * p.y;
                weight += k;
            }
            if weight > 0.0 {
                sum / weight
            } else {
                places[i].y
            }
        })
        .collect();
    for (place, s) in places.iter_mut().zip(smoothed) {
        place.s = s;
    }
}

/// TensorBoard's smoothing: each value is `weight` parts what came before and the rest
/// itself, corrected so the start is not pulled towards zero. A stretch that stands for
/// several points counts as that many steps at its mean.
pub fn ema(ys: &[f64], counts: &[f64], weight: f64) -> Vec<f64> {
    let weight = weight.clamp(0.0, 0.999);
    let (mut last, mut seen) = (0.0, 0.0);
    ys.iter()
        .zip(counts)
        .map(|(y, n)| {
            let keep = weight.powf(*n);
            last = last * keep + (1.0 - keep) * y;
            seen += n;
            let debias = 1.0 - weight.powf(seen);
            if debias > 0.0 {
                last / debias
            } else {
                *y
            }
        })
        .collect()
}

/// W&B's time-weighted smoothing: as `ema`, but a value counts for less the farther back it
/// lies along the axis (`us`, from 0 to 1), not the more points came after it.
pub fn twema(us: &[f64], ys: &[f64], strength: f64) -> Vec<f64> {
    // As W&B computes it: the square root of the setting, over a thousandth of the axis.
    let weight = strength.max(0.0).sqrt().min(0.999);
    let (mut last, mut debias, mut before) = (0.0, 0.0, None::<f64>);
    us.iter()
        .zip(ys)
        .map(|(u, y)| {
            let change = before.map_or(0.0, |b| (u - b).max(0.0)) * 1000.0;
            before = Some(*u);
            let keep = weight.powf(change);
            last = last * keep + y;
            debias = debias * keep + 1.0;
            last / debias
        })
        .collect()
}

/// A line that already is one value a stretch of the axis, such as the mean of a variant,
/// smoothed along `xs`.
pub fn smoothed(xs: &[f64], ys: &[f64], smooth: Smooth, log: bool) -> Vec<f64> {
    let kept = Kept {
        xs,
        ys,
        lo: &[],
        hi: &[],
        counts: &[],
    };
    let places = place(kept, smooth, None, log, usize::MAX);
    if places.len() == ys.len() {
        places.iter().map(|p| p.s).collect()
    } else {
        ys.to_vec()
    }
}

impl Line {
    /// One curve of one run, from its places: the smoothed line over the line as sent when
    /// `smoothed`, with the band of what was sent when a place stands for several values.
    pub fn of(
        name: String,
        class: &'static str,
        dashed: bool,
        places: &[Place],
        smoothed: bool,
    ) -> Line {
        Line {
            name,
            class,
            dashed,
            points: places.iter().map(|p| (p.x, p.s, None)).collect(),
            thin: Vec::new(),
            range: if places.iter().any(|p| p.lo < p.hi) {
                places.iter().map(|p| (p.lo, p.hi)).collect()
            } else {
                Vec::new()
            },
            raw: if smoothed && places.len() >= 3 {
                places.iter().map(|p| (p.x, p.y)).collect()
            } else {
                Vec::new()
            },
            own: None,
            bare: false,
        }
    }

    /// The same line read against an axis of its own: faint, fitted to the plot, no band.
    pub fn fitted(mut self) -> Line {
        let (low, high) = self
            .points
            .iter()
            .map(|p| p.1)
            .chain(self.raw.iter().map(|p| p.1))
            .filter(|v| v.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| {
                (a.0.min(v), a.1.max(v))
            });
        self.own = Some(if high > low {
            (low, high)
        } else {
            (low - 1.0, low + 1.0)
        });
        self.range = Vec::new();
        self
    }
}

/// The stretch of x and of y to draw these lines over. The y-axis holds the lines whole, and
/// of the bands of what was sent all but the farthest hundredth at each end: a few spikes do
/// not flatten everything else. Past the axis a band runs off the edge, where the readout
/// still gives its values. With `all`, the axis holds every value sent, spikes included.
/// A line read against its own axis does not count.
pub fn span(lines: &[Line], all: bool) -> ((f64, f64), (f64, f64)) {
    let wide = |values: &mut dyn Iterator<Item = f64>| {
        values
            .filter(|v| v.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| {
                (a.0.min(v), a.1.max(v))
            })
    };
    let xs = wide(&mut lines.iter().flat_map(|l| l.points.iter().map(|p| p.0)));
    let read = || lines.iter().filter(|l| l.own.is_none());
    let line = wide(&mut read().flat_map(|l| {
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
        let skip = if all || values.len() < 10 {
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
        read().flat_map(|l| l.range.iter().map(|r| r.0)).collect(),
        false,
    );
    let high = inside(
        read().flat_map(|l| l.range.iter().map(|r| r.1)).collect(),
        true,
    );
    let ys = (
        low.map_or(line.0, |low| line.0.min(low)),
        high.map_or(line.1, |high| line.1.max(high)),
    );
    (xs, ys)
}

/// True when two curves of one chart can be read against one y-axis: they are in the same
/// unit, and when they name none, their values are of a like size. A loss and a held-out
/// loss share an axis; a loss and a step size of a thousandth do not.
pub fn alike(a: &Line, a_unit: Option<&str>, b: &Line, b_unit: Option<&str>) -> bool {
    let (a_unit, b_unit) = (
        a_unit.filter(|u| !u.is_empty()),
        b_unit.filter(|u| !u.is_empty()),
    );
    if a_unit != b_unit {
        return false;
    }
    if a_unit.is_some() {
        return true;
    }
    let size = |line: &Line| {
        line.points
            .iter()
            .map(|p| p.1.abs())
            .filter(|v| v.is_finite())
            .fold(0.0, f64::max)
    };
    let (a, b) = (size(a), size(b));
    a == b || (a > 0.0 && b > 0.0 && a / b <= 20.0 && b / a <= 20.0)
}

/// True when some of what was sent lies past the y-axis `span` picks without `all`.
pub fn spikes(lines: &[Line]) -> bool {
    let (_, tight) = span(lines, false);
    lines
        .iter()
        .filter(|l| l.own.is_none())
        .flat_map(|l| l.range.iter())
        .any(|r| r.0 < tight.0 || r.1 > tight.1)
}

/// What an address asks of the charts on a screen. Nothing here is stored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// `log`: the curves on a log y-axis.
    pub logs: Vec<String>,
    /// `logx`: every chart's x-axis on a log scale.
    pub logx: bool,
    /// `all`: the curves whose y-axis holds every value sent, spikes included.
    pub all: Vec<String>,
    /// `read`: of a chart that holds several curves, the one its y-axis is read for.
    pub read: Vec<String>,
    /// `smooth` and `strength`.
    pub smooth: Smooth,
    /// `on`: what x the charts run along.
    pub on: On,
    /// `x` and `by`: a stretch of x, and the x-axis it was picked on, such as "examples".
    /// Curves along another x-axis stay whole.
    pub zoom: Option<(f64, f64, String)>,
    /// `latest`: only the newest part of each curve, following it as it grows.
    pub latest: bool,
    /// `dist`: how distributions are drawn.
    pub shape: Shape,
    /// `at`: the step whose histogram is shown.
    pub at: Option<f64>,
    /// `logc`: how much lies in a bin on a log scale.
    pub logc: bool,
    /// `of`: where runs are compared, the distribution laid over itself run by run.
    pub of: Option<String>,
}

/// How a distribution over steps is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shape {
    /// The median inside bands for the middle half, the middle nine tenths and everything.
    #[default]
    Bands,
    /// Steps across, values up, colour for how much lies there.
    Heat,
    /// One step as bars.
    Bars,
}

impl Shape {
    pub const ALL: [(Shape, &'static str, &'static str); 3] = [
        (Shape::Bands, "", "bands"),
        (Shape::Heat, "heat", "heat"),
        (Shape::Bars, "hist", "one step"),
    ];
}

/// The share of a curve's x that `latest` shows.
pub const LATEST: f64 = 0.2;

/// A list in an address: names split by commas, with the commas inside names escaped.
fn list(asked: Option<&str>) -> Vec<String> {
    asked
        .into_iter()
        .flat_map(|list| list.split(','))
        .filter(|key| !key.is_empty())
        .map(|key| key.replace("%2C", ",").replace("%25", "%"))
        .collect()
}

/// The part of an address for a list; none, and the address has no such part.
fn listed(names: &[String]) -> Option<String> {
    let list: Vec<String> = names
        .iter()
        .map(|key| key.replace('%', "%25").replace(',', "%2C"))
        .collect();
    (!list.is_empty()).then(|| list.join(","))
}

/// A list with one name switched: in if it was out, out if it was in.
fn toggled(names: &[String], name: &str) -> Vec<String> {
    let mut out: Vec<String> = names.iter().filter(|k| *k != name).cloned().collect();
    if out.len() == names.len() {
        out.push(name.to_string());
    }
    out
}

impl View {
    /// From the parts of an address.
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
        let strength = part("strength")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|s| s.is_finite());
        let smooth = match part("smooth").as_deref() {
            // As 0.1 wrote it: light and heavy.
            Some("1") => Smooth {
                how: Smoother::Gaussian,
                strength: 0.35,
            },
            Some("2") => Smooth {
                how: Smoother::Gaussian,
                strength: 0.7,
            },
            Some(word) => Smooth {
                how: Smoother::ALL
                    .iter()
                    .find(|s| s.1 == word)
                    .map_or(Smoother::None, |s| s.0),
                strength: strength.unwrap_or(0.5).clamp(0.01, 0.99),
            },
            None => Smooth::default(),
        };
        View {
            logs: list(part("log").as_deref()),
            logx: part("logx").as_deref() == Some("1"),
            all: list(part("all").as_deref()),
            read: list(part("read").as_deref()),
            smooth,
            on: match part("on").as_deref() {
                Some("time") => On::Elapsed,
                Some("clock") => On::Clock,
                _ => On::Own,
            },
            zoom,
            latest: part("latest").as_deref() == Some("1"),
            shape: match part("dist").as_deref() {
                Some("heat") => Shape::Heat,
                Some("hist") => Shape::Bars,
                _ => Shape::Bands,
            },
            at: part("at")
                .and_then(|at| at.parse::<f64>().ok())
                .filter(|at| at.is_finite()),
            logc: part("logc").as_deref() == Some("1"),
            of: part("of").filter(|of| !of.is_empty()),
        }
    }

    /// The parts of an address that say this, in a fixed order. None: left out.
    pub fn parts(&self) -> [(&'static str, Option<String>); 14] {
        let zoom = self.zoom.as_ref();
        [
            ("log", listed(&self.logs)),
            ("logx", self.logx.then(|| "1".to_string())),
            ("all", listed(&self.all)),
            ("read", listed(&self.read)),
            (
                "smooth",
                self.smooth.on().then(|| self.smooth.how.word().to_string()),
            ),
            (
                "strength",
                self.smooth
                    .on()
                    .then(|| format!("{}", self.smooth.strength)),
            ),
            ("on", self.on.word().map(str::to_string)),
            ("x", zoom.map(|(from, to, _)| format!("{from},{to}"))),
            ("by", zoom.map(|z| z.2.clone()).filter(|by| !by.is_empty())),
            ("latest", self.latest.then(|| "1".to_string())),
            (
                "dist",
                Shape::ALL
                    .iter()
                    .find(|s| s.0 == self.shape && !s.1.is_empty())
                    .map(|s| s.1.to_string()),
            ),
            (
                "at",
                self.at
                    .filter(|_| self.shape == Shape::Bars || self.of.is_some())
                    .map(|at| format!("{at}")),
            ),
            ("logc", self.logc.then(|| "1".to_string())),
            ("of", self.of.clone()),
        ]
    }

    /// The same as the end of an address: "log=loss&smooth=ema", or nothing.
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

    /// A log axis across. The time of day has none: its zero is a date nobody means.
    pub fn log_x(&self) -> bool {
        self.logx && self.on != On::Clock
    }

    pub fn whole_y(&self, key: &str) -> bool {
        self.all.iter().any(|k| k == key)
    }

    /// With one curve's y-axis switched between linear and log.
    pub fn switched(&self, key: &str) -> View {
        View {
            logs: toggled(&self.logs, key),
            ..self.clone()
        }
    }

    /// With the x-axes switched between linear and log.
    pub fn switched_x(&self) -> View {
        View {
            logx: !self.logx,
            ..self.clone()
        }
    }

    /// With one curve's y-axis switched between following the line and holding everything.
    pub fn switched_all(&self, key: &str) -> View {
        View {
            all: toggled(&self.all, key),
            ..self.clone()
        }
    }

    /// With this curve's axis the one its chart shows, instead of any of `others`.
    pub fn reading(&self, key: &str, others: &[&str]) -> View {
        let mut read: Vec<String> = self
            .read
            .iter()
            .filter(|k| !others.contains(&k.as_str()))
            .cloned()
            .collect();
        read.push(key.to_string());
        View {
            read,
            ..self.clone()
        }
    }

    /// Along another x. A zoom or a latest view was picked on the old one, so it goes.
    pub fn along(&self, on: On) -> View {
        View {
            on,
            zoom: None,
            ..self.clone()
        }
    }

    /// Without the zoom, and not following the newest part.
    pub fn whole(&self) -> View {
        View {
            zoom: None,
            latest: false,
            ..self.clone()
        }
    }

    /// Following the newest part, or not.
    pub fn following(&self, latest: bool) -> View {
        View {
            zoom: None,
            latest,
            ..self.clone()
        }
    }

    /// The stretch of x to draw of a curve along the axis `by` that runs from `low` to `high`:
    /// the zoom when it was made on this axis, the newest part when `latest`, else all of it.
    pub fn range(&self, by: &str, extent: Option<(f64, f64)>) -> Option<(f64, f64)> {
        if let Some(zoom) = self.zoom.as_ref().filter(|z| z.2 == by) {
            return Some((zoom.0, zoom.1));
        }
        let (low, high) = extent.filter(|_| self.latest)?;
        (high > low).then_some((high - (high - low) * LATEST, high))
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
    /// A log axis across, with a strip on the left for the same reason.
    pub logx: bool,
    /// What x is, and for the time of day how many seconds the reader's zone is ahead of UTC.
    pub on: On,
    pub offset: f64,
    /// The name of the x-axis, such as "examples" or "~time". Charts along the same axis
    /// share the hover line and the zoom.
    pub by: &'a str,
    /// Patches drawn under the lines: a distribution as heat.
    pub cells: &'a [Cell],
}

/// Four hues, then the same four dashed, then grey.
pub fn class(colour: Option<usize>) -> (&'static str, bool) {
    match colour {
        Some(i) if i < 8 => (["c0", "c1", "c2", "c3"][i % 4], i >= 4),
        _ => ("cg", false),
    }
}

/// A switch: a small square and a word, hollow when off and filled when on, like the
/// swatches of a legend. `href` is the same screen with it flipped.
pub fn switch(words: &str, on: bool, href: &str, says: &str) -> Markup {
    html! { a.tog.on[on] href=(href) title=(says) aria-pressed=(if on { "true" } else { "false" }) { i {} (words) } }
}

/// The switches that belong to one chart: its values on a log axis and, when some of what
/// was sent lies past the axis, the axis stretched to hold it. `here` gives the same screen
/// drawn another way.
pub fn switches(look: &View, key: &str, spikes: bool, here: &dyn Fn(&View) -> String) -> Markup {
    let whole = look.whole_y(key);
    html! {
        span.togs {
            (switch("log y", look.log(key), &here(&look.switched(key)), "The values on a log axis"))
            @if spikes || whole {
                (switch("spikes", whole, &here(&look.switched_all(key)), "Stretch the axis to every value sent, instead of following the line"))
            }
        }
    }
}

/// A choice among many as one word that drops the rest down: the one in force, a caret, and
/// each other choice a plain link. `strong` says the one in force is worth the ink.
pub fn menu(label: &str, strong: bool, items: &[(String, String, bool)]) -> Markup {
    let shown = items.iter().find(|item| item.2).map(|item| item.0.as_str());
    html! {
        details.menu {
            summary.on[strong] aria-label=(label) {
                @match shown { Some(words) => (words), None => { (items.len()) " to choose from" } }
            }
            div {
                @for (words, href, on) in items {
                    a.tog.on[*on] href=(href) aria-current=[on.then_some("true")] { i {} span { (words) } }
                }
            }
        }
    }
}

/// What a screen's line of choices offers beside smoothing.
#[derive(Default)]
pub struct Strip<'a> {
    /// The x-axes to choose from, and what the metric's own is called: "steps". Empty: no choice.
    pub ons: &'a [On],
    pub own: &'a str,
    /// Something on the screen is still running: offer to follow it.
    pub live: bool,
    /// The switches of the screen's one chart, when it has only one: they join the line.
    pub chart: Option<Markup>,
    /// Say how to zoom. Left out where the line shares its row with a title.
    pub hint: bool,
}

/// The one line of a screen that changes every chart on it: the x-axis, its scale, the
/// smoothing. Words and small squares, nothing boxed. Smoothing is a small form that goes to
/// `action` with `hidden` and the rest of `look`; everything else is a link.
pub fn strip(
    look: &View,
    action: &str,
    hidden: &[(&str, String)],
    here: &dyn Fn(&View) -> String,
    with: Strip,
) -> Markup {
    let zoomed = look.zoom.is_some();
    let hint = with.hint;
    let view = html! {
        div.view {
            @if with.live || look.latest {
                (switch("latest", look.latest, &here(&look.following(!look.latest)), "Only the newest part, following the run as it grows"))
            }
            span.opts {
                span { "smoothing" }
                @let kinds: Vec<(String, String, bool)> = Smoother::ALL.iter().map(|(how, _, says)| {
                    let with = View { smooth: Smooth { how: *how, strength: look.smooth.strength }, ..look.clone() };
                    (says.to_string(), here(&with), *how == look.smooth.how)
                }).collect();
                (menu("Smoothing", look.smooth.on(), &kinds))
                // How much: a slider that asks as soon as it is let go.
                @if look.smooth.on() {
                    form.smooth method="get" action=(action) {
                        @for (name, value) in hidden { input type="hidden" name=(name) value=(value); }
                        @for (name, value) in look.parts() {
                            @if let (false, Some(value)) = (name == "strength", value) {
                                input type="hidden" name=(name) value=(value);
                            }
                        }
                        input type="range" name="strength" min="0.05" max="0.99" step="0.01" value=(look.smooth.strength)
                            aria-label="How much smoothing" title="How much";
                        noscript { button.link { "Set" } }
                    }
                }
            }
            @if with.ons.len() > 1 {
                span.opts {
                    span { "x-axis" }
                    @for on in with.ons {
                        @let words = match on { On::Own => if with.own.is_empty() { "steps" } else { with.own }, On::Elapsed => "time", On::Clock => "clock" };
                        a.on[*on == look.on] href=(here(&look.along(*on))) aria-current=[(*on == look.on).then_some("true")] { (words) }
                    }
                }
            }
            @if look.on != On::Clock {
                (switch("log x", look.logx, &here(&look.switched_x().whole()), "A log axis across, on every chart"))
            }
            @if let Some(chart) = with.chart { (chart) }
            @if zoomed { a.act href=(here(&look.whole())) title="Or double-click a chart" { "zoom out" } }
            @else if with.hint { span.hint { "drag to zoom" } }
        }
    };
    // On a screen of many charts the line stands alone, as a slim panel of its own.
    html! { @if hint { div.strip { (view) } } @else { (view) } }
}

/// Minimum x separation (in 0..1000 viewBox units) to emit a curve segment.
const X_EPS: f64 = 1e-9;

/// Maximum control-point deviation from the straight chord (in 0..1000 viewBox units)
/// that is still emitted as a straight segment: half of the `0.1` formatting quantum.
const STRAIGHT_EPS: f64 = 0.05;

/// Plain polyline `d` attribute (`M x0 y0 x1 y1 ...`) in 0..1000 viewBox space.
fn straight_path(pts: &[(f64, f64)]) -> String {
    let mut out = String::with_capacity(pts.len() * 12 + 1);
    for (i, &(x, y)) in pts.iter().enumerate() {
        let x = x + 0.0;
        let y = y + 0.0;
        let _ = write!(out, "{}{x:.1} {y:.1}", if i == 0 { "M" } else { " " });
    }
    out
}

/// One-sided PCHIP endpoint tangent (Fritsch & Butland 1984), clamped so endpoints
/// never overshoot or hook sharply into an adjacent spike.
fn edge_slope(h0: f64, h1: f64, d0: f64, d1: f64) -> f64 {
    if d0 == 0.0 {
        return 0.0;
    }
    let m = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
    if m * d0 <= 0.0 {
        0.0
    } else if d0 * d1 <= 0.0 && m.abs() > 2.0 * d0.abs() {
        2.0 * d0
    } else if m.abs() > 3.0 * d0.abs() {
        3.0 * d0
    } else {
        m
    }
}

/// Monotone cubic Hermite (Fritsch-Carlson / PCHIP) SVG path in 0..1000 viewBox space.
/// Returns `(d, curved)` where `curved` is true iff at least one cubic Bezier `C` segment
/// was emitted. Straight or sub-quantum segments stay straight (`L` / implicit `L`), so
/// genuinely straight lines emit zero `C` commands and dense linear stretches stay compact.
fn smooth_path(pts: &[(f64, f64)]) -> (String, bool) {
    let n = pts.len();
    if n <= 2 {
        return (straight_path(pts), false);
    }

    let mut h = vec![0.0; n - 1];
    let mut d = vec![0.0; n - 1];
    for i in 0..n - 1 {
        let dx = pts[i + 1].0 - pts[i].0;
        let dy = pts[i + 1].1 - pts[i].1;
        if dx.is_finite() && dy.is_finite() && dx > X_EPS {
            h[i] = dx;
            d[i] = dy / dx;
        }
    }

    // Interior tangents use Brodlie's non-uniform weighted harmonic mean so unevenly spaced
    // points (including log-x and time axes) stay monotone and preserve straight lines.
    let mut m = vec![0.0; n];
    for i in 0..n {
        let left = i > 0 && h[i - 1] > X_EPS;
        let right = i + 1 < n && h[i] > X_EPS;
        m[i] = match (left, right) {
            (true, true) => {
                if d[i - 1] * d[i] <= 0.0 {
                    0.0
                } else {
                    let w1 = 2.0 * h[i] + h[i - 1];
                    let w2 = h[i] + 2.0 * h[i - 1];
                    (w1 + w2) / (w1 / d[i - 1] + w2 / d[i])
                }
            }
            (false, true) => {
                if i + 2 < n && h[i + 1] > X_EPS {
                    edge_slope(h[i], h[i + 1], d[i], d[i + 1])
                } else {
                    d[i]
                }
            }
            (true, false) => {
                if i >= 2 && h[i - 2] > X_EPS {
                    edge_slope(h[i - 1], h[i - 2], d[i - 1], d[i - 2])
                } else {
                    d[i - 1]
                }
            }
            (false, false) => 0.0,
        };
    }

    // Fritsch-Carlson monotonicity clamp: alpha^2 + beta^2 <= 9 guarantees every segment's
    // control points and curve stay strictly inside [min(y_i, y_{i+1}), max(y_i, y_{i+1})].
    for i in 0..n - 1 {
        if h[i] <= X_EPS {
            continue;
        }
        if d[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
            continue;
        }
        let alpha = (m[i] / d[i]).max(0.0);
        let beta = (m[i + 1] / d[i]).max(0.0);
        let r2 = alpha * alpha + beta * beta;
        if r2 > 9.0 {
            let tau = 3.0 / r2.sqrt();
            m[i] = tau * alpha * d[i];
            m[i + 1] = tau * beta * d[i];
        } else {
            m[i] = alpha * d[i];
            m[i + 1] = beta * d[i];
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Cmd {
        Move,
        Line,
        Curve,
    }

    let mut out = String::with_capacity(n * 24);
    let _ = write!(out, "M{:.1} {:.1}", pts[0].0 + 0.0, pts[0].1 + 0.0);
    let mut cmd = Cmd::Move;
    let mut curved = false;

    for i in 0..n - 1 {
        let (x0, y0) = pts[i];
        let (x1, y1) = pts[i + 1];
        let dx = h[i];
        if dx > X_EPS {
            let (lo, hi) = (y0.min(y1), y0.max(y1));
            let c1x = x0 + dx / 3.0;
            let c1y = (y0 + m[i] * dx / 3.0).clamp(lo, hi);
            let c2x = x1 - dx / 3.0;
            let c2y = (y1 - m[i + 1] * dx / 3.0).clamp(lo, hi);
            let chord1 = y0 + (y1 - y0) / 3.0;
            let chord2 = y1 - (y1 - y0) / 3.0;
            let bend = (c1y - chord1).abs().max((c2y - chord2).abs());
            if bend > STRAIGHT_EPS {
                let prefix = if cmd == Cmd::Curve { " " } else { "C" };
                let _ = write!(
                    out,
                    "{prefix}{:.1} {:.1} {:.1} {:.1} {:.1} {:.1}",
                    c1x + 0.0,
                    c1y + 0.0,
                    c2x + 0.0,
                    c2y + 0.0,
                    x1 + 0.0,
                    y1 + 0.0
                );
                cmd = Cmd::Curve;
                curved = true;
                continue;
            }
        }
        if cmd == Cmd::Curve {
            let _ = write!(out, "L{:.1} {:.1}", x1 + 0.0, y1 + 0.0);
            cmd = Cmd::Line;
        } else {
            let _ = write!(out, " {:.1} {:.1}", x1 + 0.0, y1 + 0.0);
        }
    }

    (out, curved)
}

/// Draws lines over a shared x and y. Without the hover script the plot reads the same.
pub fn lines(label: &str, lines: &[Line], x: (f64, f64), y: (f64, f64), look: Look) -> Markup {
    let (named, log) = (look.named, look.log);
    // The values a log axis has to hold: the lines themselves, not their bands.
    let values = || {
        lines.iter().filter(|l| l.own.is_none()).flat_map(|l| {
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
    let every_x = || {
        lines.iter().flat_map(|l| {
            l.points
                .iter()
                .map(|p| p.0)
                .chain(l.raw.iter().map(|p| p.0))
                .chain(l.thin.iter().flatten().map(|p| p.0))
        })
    };
    let positive_x = every_x()
        .filter(|v| *v > 0.0 && v.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| {
            (a.0.min(v), a.1.max(v))
        });
    // The time of day has no log axis: its zero is a date nobody means.
    let logx = look.logx && look.on != On::Clock && positive_x.0.is_finite();
    let left = if logx && every_x().any(|v| v <= 0.0) {
        LEFT
    } else {
        0.0
    };
    let (x0, x1, x_marks, x_words) = if logx {
        // The two ends are powers of ten, as on a log axis for the values.
        // The axis ends where the values do: across, round ends would only add empty room.
        let low = if x0 > 0.0 { x0 } else { positive_x.0 };
        let high = if x1 > low { x1 } else { low * 10.0 };
        // Time is marked on round lengths of time, not on powers of ten seconds.
        let marks = match look.on {
            On::Own => log_ticks(low, high).2,
            _ => crate::stats::LADDER.to_vec(),
        };
        let marks: Vec<f64> = marks
            .into_iter()
            .filter(|m| *m >= low * (1.0 - 1e-9) && *m <= high * (1.0 + 1e-9))
            .collect();
        let words = match look.on {
            On::Own => labels(&marks),
            _ => marks.iter().map(|m| crate::stats::lasting(*m)).collect(),
        };
        (low.log10(), high.log10(), marks, words)
    } else if look.on != On::Own {
        let (marks, words) = crate::stats::times(x0, x1, 4, look.on == On::Clock, look.offset);
        (x0, x1, marks, words)
    } else {
        // A thinned curve starts and ends at the middle of a stretch, a hair inside the round
        // values it really runs between: the axis takes the round value when it is that close.
        let (round0, round1, marks) = ticks(x0, x1, 4);
        let near = (x1 - x0) * 0.03;
        let x0 = if x0 - round0 <= near { round0 } else { x0 };
        let x1 = if round1 - x1 <= near { round1 } else { x1 };
        let marks: Vec<f64> = marks.into_iter().filter(|m| *m >= x0 && *m <= x1).collect();
        let words = labels(&marks);
        (x0, x1, marks, words)
    };
    let above = if strip { ABOVE } else { 100.0 };
    let px = |x: f64| {
        if !logx {
            (x - x0) / (x1 - x0) * 100.0
        } else if x > 0.0 {
            left + (x.log10() - x0) / (x1 - x0) * (100.0 - left)
        } else {
            0.0
        }
    };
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
    // A line read against its own axis fills the plot's height, a little inside the edges.
    let xy = |line: &Line, x: f64, y: f64| {
        let down = match line.own {
            Some((low, high)) => 4.0 + (high - y) / (high - low) * 92.0,
            None => py(y),
        };
        (px(x) * 10.0, down * 10.0)
    };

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
    if left > 0.0 {
        let _ = write!(svg, r#"<path class="g" d="M{:.1} 0V1000"/>"#, left * 10.0);
    }
    // Heat: one path per depth of colour, every patch of that depth in it.
    let mut depths: [String; 7] = Default::default();
    for (from, to, low, high, depth) in look.cells {
        let (a, b) = (
            px(*from).clamp(0.0, 100.0) * 10.0,
            px(*to).clamp(0.0, 100.0) * 10.0,
        );
        let (top, bottom) = (
            py(*high).clamp(0.0, 100.0) * 10.0,
            py(*low).clamp(0.0, 100.0) * 10.0,
        );
        if b > a && bottom > top {
            let _ = write!(
                depths[usize::from(*depth).min(6)],
                "M{a:.1} {top:.1}H{b:.1}V{bottom:.1}H{a:.1}Z"
            );
        }
    }
    for (depth, d) in depths.iter().enumerate().filter(|(_, d)| !d.is_empty()) {
        let _ = write!(svg, r#"<path class="hq q{depth}" d="{d}"/>"#);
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
        // A band of lowest and highest values gets an edge, so a spike one stretch wide shows.
        let _ = write!(
            svg,
            r#"<path class="bd {}{}"{told} d="M{}Z"/>"#,
            line.class,
            if ranged { " rg" } else { "" },
            d.join(" ")
        );
    }
    for line in order() {
        let dash = if line.dashed { " dash" } else { "" };
        // What the hover readout needs to turn a place on a fitted line back into a value.
        let (guest, own) = match line.own {
            Some((low, high)) => (" guest", format!(r#" data-y="{low} {high}""#)),
            None => ("", String::new()),
        };
        for thin in line.thin.iter().filter(|t| !t.is_empty()) {
            let pts: Vec<(f64, f64)> = thin.iter().map(|p| xy(line, p.0, p.1)).collect();
            let (d, _) = smooth_path(&pts);
            let _ = write!(
                svg,
                r#"<path class="ln thin {}{dash}" d="{d}"/>"#,
                line.class
            );
        }
        let name = line
            .name
            .replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;");
        if !line.raw.is_empty() {
            let pts: Vec<(f64, f64)> = line.raw.iter().map(|p| xy(line, p.0, p.1)).collect();
            let (d, curved) = smooth_path(&pts);
            if curved {
                // Keep a hidden polyline on data-of for hover.js while rendering the smooth curve.
                let plain = straight_path(&pts);
                let _ = write!(
                    svg,
                    r#"<path class="ln raw {}{guest}" data-of="{name}" d="{plain}" display="none"/><path class="ln raw {}{guest}" d="{d}"/>"#,
                    line.class, line.class
                );
            } else {
                let _ = write!(
                    svg,
                    r#"<path class="ln raw {}{guest}" data-of="{name}" d="{d}"/>"#,
                    line.class
                );
            }
        }
        if !line.points.is_empty() && !line.bare {
            let pts: Vec<(f64, f64)> = line.points.iter().map(|p| xy(line, p.0, p.1)).collect();
            let (d, curved) = smooth_path(&pts);
            if curved {
                // Keep a hidden polyline on data-n for hover.js while rendering the smooth curve.
                let plain = straight_path(&pts);
                let _ = write!(
                    svg,
                    r#"<path class="ln {}{dash}{guest}" data-n="{name}"{own} d="{plain}" display="none"/><path class="ln {}{dash}{guest}" d="{d}"/>"#,
                    line.class, line.class
                );
            } else {
                let _ = write!(
                    svg,
                    r#"<path class="ln {}{dash}{guest}" data-n="{name}"{own} d="{d}"/>"#,
                    line.class
                );
            }
        }
    }

    // Where each coloured line ends: a dot, and a name on the highest and the lowest.
    let ends: Vec<(&Line, f64, f64)> = lines
        .iter()
        .filter(|l| l.class != "cg" && l.own.is_none() && !l.bare)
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
    // Above the highest end and below the lowest, unless that would leave the plot. Two names
    // that would land on the same side of ends close together keep only the highest's.
    let place = |name: Option<&str>| {
        let (_, _, y) = ends.iter().find(|e| Some(e.0.name.as_str()) == name)?;
        let down = py(*y);
        Some((down, if name == top { down > 9.0 } else { down > 91.0 }))
    };
    let bottom = match (place(top), place(bottom)) {
        (Some((high, up)), Some((low, also))) if up == also && (low - high).abs() < 7.0 => None,
        _ => bottom,
    };
    html! {
        // The ranges let the hover script turn a place on the plot back into values.
        // On a log axis the two ends are powers of ten, and the last number is how far down
        // the plot the values above zero reach.
        @let range = if log { format!("{x0} {x1} {y0} {y1} log {}", above * 10.0) } else { format!("{x0} {x1} {y0} {y1}") };
        // Across: linear or log, how wide the strip for what is at or below zero is, and
        // what x is: a number, seconds since the start, or the time of day in a zone.
        @let across = format!("{} {} {} {}", if logx { "log" } else { "lin" }, left * 10.0,
            match look.on { On::Own => "n", On::Elapsed => "e", On::Clock => "c" }, look.offset);
        div.chart data-r=(range) data-ax=(across) data-x=(look.by) {
            (PreEscaped(format!(r#"<svg viewBox="0 0 1000 1000" preserveAspectRatio="none" role="img" aria-label="{}">{svg}</svg>"#, label.replace(['"', '<', '&'], " "))))
            @for (mark, words) in y_marks.iter().zip(labels(&y_marks)) {
                span.yt style=(format!("top:{:.2}%", py(*mark))) { (words) }
            }
            @if strip { span.yt style="top:100%" { "≤ 0" } }
            @if left > 0.0 { span.xt.first style="left:0" { "≤ 0" } }
            @for (mark, words) in x_marks.iter().zip(&x_words) {
                @let place = px(*mark);
                // Beside the strip's own mark there is no room for another.
                @if left == 0.0 || place > left + 6.0 {
                    span.xt.first[place < 0.5].last[place > 99.5] style=(format!("left:{place:.2}%")) { (words) }
                }
            }
            @for (line, x, y) in &ends {
                @let (left, down) = (px(*x), py(*y));
                i.end.(line.class) style=(format!("left:{left:.2}%;top:{down:.2}%")) title=(format!("{}: {}", line.name, short(*y))) {}
                @let name = Some(line.name.as_str());
                @if named && (name == top || name == bottom) {
                    @let above = if name == top { down > 9.0 } else { down > 91.0 };
                    // An end near the left edge has its name after it, inside the plot.
                    @let side = if left < 30.0 { format!("left:{left:.2}%") } else { format!("right:{:.2}%", 100.0 - left) };
                    span.lab.up[above].dn[!above].after[left < 30.0] style=(format!("{side};top:{down:.2}%")) {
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
            own: None,
            bare: false,
        }
    }

    fn kept<'a>(xs: &'a [f64], ys: &'a [f64]) -> Kept<'a> {
        Kept {
            xs,
            ys,
            lo: &[],
            hi: &[],
            counts: &[],
        }
    }

    fn how(how: Smoother, strength: f64) -> Smooth {
        Smooth { how, strength }
    }

    const NONE: Smooth = Smooth {
        how: Smoother::None,
        strength: 0.5,
    };
    const LINEAR: Look = Look {
        named: false,
        log: false,
        logx: false,
        on: On::Own,
        offset: 0.0,
        by: "",
        cells: &[],
    };
    const LOG: Look = Look {
        log: true,
        ..LINEAR
    };

    #[test]
    fn joining_for_the_screen_loses_no_spike_and_respects_the_zoom() {
        let xs: Vec<f64> = (0..1000).map(f64::from).collect();
        let mut ys = vec![1.0; 1000];
        ys[777] = 50.0;
        let places = place(kept(&xs, &ys), NONE, None, false, 100);
        assert_eq!(places.len(), 100);
        // Ten points to a place: the spike raises its mean a little and its highest fully.
        let p = places[77];
        assert_eq!((p.x, p.y, p.lo, p.hi, p.w), (774.5, 5.9, 1.0, 50.0, 10.0));
        assert!(places.iter().filter(|p| p.hi > 1.0).count() == 1);
        // Few enough points: each as it is. A range and a count kept by the store are used.
        let stored = Kept {
            xs: &[0.0, 1.0],
            ys: &[2.0, 3.0],
            lo: &[1.0, 3.0],
            hi: &[4.0, 3.0],
            counts: &[8, 2],
        };
        let whole = place(stored, NONE, None, false, 100);
        assert_eq!(
            whole
                .iter()
                .map(|p| (p.x, p.y, p.lo, p.hi, p.w))
                .collect::<Vec<_>>(),
            [(0.0, 2.0, 1.0, 4.0, 8.0), (1.0, 3.0, 3.0, 3.0, 2.0)]
        );
        // Zoomed: only what lies inside, and then joined less.
        let near = place(kept(&xs, &ys), NONE, Some((700.0, 799.0)), false, 100);
        assert_eq!(near.len(), 100);
        assert_eq!((near[77].x, near[77].y, near[77].hi), (777.0, 50.0, 50.0));
        // Stretches that stand for more points weigh more where they are joined.
        let heavy = Kept {
            xs: &[0.0, 1.0, 10.0],
            ys: &[0.0, 8.0, 5.0],
            lo: &[],
            hi: &[],
            counts: &[1, 3, 1],
        };
        let joined = place(heavy, NONE, None, false, 2);
        assert_eq!((joined[0].x, joined[0].y, joined[0].w), (0.75, 6.0, 4.0));
    }

    #[test]
    fn on_a_log_axis_every_decade_gets_as_many_places() {
        // 100,000 points: on a linear axis the first thousand share one place of a hundred.
        let xs: Vec<f64> = (1..=100_000).map(f64::from).collect();
        let ys = vec![1.0; xs.len()];
        let linear = place(kept(&xs, &ys), NONE, None, false, 100);
        assert_eq!(linear.iter().filter(|p| p.x <= 1000.0).count(), 1);
        // On a log axis they take three of the five decades: about half the places, fewer
        // than three fifths only because the first ten points cannot fill twenty.
        let log = place(kept(&xs, &ys), NONE, None, true, 100);
        let early = log.iter().filter(|p| p.x <= 1000.0).count();
        assert!((45..=60).contains(&early), "{early}");
        assert_eq!(log.iter().filter(|p| p.x > 10_000.0).count(), 20);
        assert!(log.windows(2).all(|w| w[0].u < w[1].u && w[0].x < w[1].x));
        // What is at or below zero lies at the start, and the rest shares what is left.
        let with_zero = place(
            kept(&[0.0, 1.0, 10.0, 100.0], &[5.0; 4]),
            NONE,
            None,
            true,
            100,
        );
        let us: Vec<f64> = with_zero.iter().map(|p| p.u).collect();
        assert_eq!(us, [0.0, 0.08, 0.54, 1.0]);
    }

    #[test]
    fn smoothing_follows_the_trend_and_leaves_flat_lines_alone() {
        let xs: Vec<f64> = (0..400).map(f64::from).collect();
        for kind in [
            Smoother::Gaussian,
            Smoother::Average,
            Smoother::Ema,
            Smoother::Twema,
        ] {
            let flat = place(kept(&xs, &[2.0; 400]), how(kind, 0.9), None, false, 600);
            assert!(flat.iter().all(|p| (p.s - 2.0).abs() < 1e-9), "{kind:?}");
        }
        // A sawtooth around a rising line.
        let ys: Vec<f64> = (0..400)
            .map(|i| f64::from(i) / 100.0 + if i % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        for kind in [Smoother::Gaussian, Smoother::Average] {
            let smooth = place(kept(&xs, &ys), how(kind, 0.6), None, false, 600);
            // Both ways: the middle sits on the trend, the teeth are gone, the line still rises.
            assert!(
                (smooth[200].s - 2.0).abs() < 0.05,
                "{kind:?} {}",
                smooth[200].s
            );
            assert!((smooth[201].s - smooth[200].s).abs() < 0.1);
            assert!(smooth[390].s > smooth[10].s + 3.0);
            // What was sent stays beside what is drawn.
            assert_eq!(smooth[200].y, ys[200]);
        }
        // Stronger smooths more.
        let rough = |strength: f64| {
            let places = place(
                kept(&xs, &ys),
                how(Smoother::Gaussian, strength),
                None,
                false,
                600,
            );
            places
                .windows(2)
                .map(|w| (w[1].s - w[0].s).abs())
                .sum::<f64>()
        };
        assert!(rough(0.1) > rough(0.3) && rough(0.3) > rough(0.9));
    }

    #[test]
    fn the_moving_averages_are_tensorboard_s_and_w_and_b_s() {
        // TensorBoard: last = last * w + (1 - w) * y, over 1 - w^n.
        let ys = [1.0, 3.0, 2.0];
        let got = ema(&ys, &[1.0; 3], 0.5);
        let by_hand = [
            0.5 / 0.5,
            (0.5 * 0.5 + 0.5 * 3.0) / 0.75,
            ((0.5 * 0.5 + 0.5 * 3.0) * 0.5 + 0.5 * 2.0) / 0.875,
        ];
        assert!(
            got.iter().zip(by_hand).all(|(a, b)| (a - b).abs() < 1e-12),
            "{got:?}"
        );
        // A stretch that stands for three points counts as three steps at its mean.
        let stretch = ema(&[1.0, 3.0], &[1.0, 3.0], 0.5);
        let steps = ema(&[1.0, 3.0, 3.0, 3.0], &[1.0; 4], 0.5);
        assert!((stretch[1] - steps[3]).abs() < 1e-12);
        // No strength: the line as sent.
        assert_eq!(ema(&ys, &[1.0; 3], 0.0), ys);

        // W&B: the weight is the root of the setting, raised to how far along the axis the
        // point lies from the one before, in thousandths.
        let us = [0.0, 0.001, 0.003];
        let got = twema(&us, &ys, 0.25);
        let (w1, w2) = (0.5f64.powf(1.0), 0.5f64.powf(2.0));
        let by_hand = [
            1.0,
            (1.0 * w1 + 3.0) / (w1 + 1.0),
            ((1.0 * w1 + 3.0) * w2 + 2.0) / ((w1 + 1.0) * w2 + 1.0),
        ];
        assert!(
            got.iter().zip(by_hand).all(|(a, b)| (a - b).abs() < 1e-12),
            "{got:?}"
        );
        // They only look back: what is drawn of the start does not change as a run goes on.
        let xs: Vec<f64> = (0..200).map(f64::from).collect();
        let ys: Vec<f64> = xs.iter().map(|x| (x / 7.0).sin()).collect();
        let short = place(
            kept(&xs[..100], &ys[..100]),
            how(Smoother::Ema, 0.8),
            None,
            false,
            600,
        );
        let long = place(kept(&xs, &ys), how(Smoother::Ema, 0.8), None, false, 600);
        assert!(short.iter().zip(&long).all(|(a, b)| a.s == b.s));
        // And what they say of a point does not depend on the zoom.
        let zoomed = place(
            kept(&xs, &ys),
            how(Smoother::Ema, 0.8),
            Some((150.0, 199.0)),
            false,
            600,
        );
        assert_eq!(zoomed[0].s, long[150].s);
    }

    fn places(spots: &[(f64, f64, f64, f64)]) -> Vec<Place> {
        let n = spots.len().max(2) as f64 - 1.0;
        spots
            .iter()
            .enumerate()
            .map(|(i, s)| Place {
                x: s.0,
                y: s.1,
                lo: s.2,
                hi: s.3,
                s: s.1,
                u: i as f64 / n,
                w: 1.0,
            })
            .collect()
    }

    #[test]
    fn a_line_of_joined_points_draws_its_band_and_a_smoothed_one_its_raw_twin() {
        let spots = places(&[
            (0.0, 5.0, 0.0, 10.0),
            (1.0, 5.0, 5.0, 5.0),
            (2.0, 5.0, 4.0, 6.0),
        ]);
        let plain = Line::of("a".into(), "c0", false, &spots, false);
        assert!(plain.raw.is_empty() && plain.range.len() == 3);
        // A flat line: the axis takes the whole band.
        let ((x0, x1), (y0, y1)) = span(std::slice::from_ref(&plain), false);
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
        assert!(drawn.contains(r#"class="bd c0 rg" data-band="a" data-cut="" d="M0.0 0.0 500.0 500.0 1000.0 400.0 1000.0 600.0 500.0 500.0 0.0 1000.0Z""#), "{drawn}");
        assert!(!drawn.contains("data-of"));
        assert!(drawn.contains(r#"data-ax="lin 0 n 0""#));

        // A line that moves under a band, and one spike far above it among many places: the
        // axis holds the usual band and lets the spike run off the top, where its true range
        // goes along for the readout.
        let spots: Vec<(f64, f64, f64, f64)> = (0..200)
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
        let spots = places(&spots);
        let spiky = Line::of("a".into(), "c0", false, &spots, false);
        let (xs, (y0, y1)) = span(std::slice::from_ref(&spiky), false);
        assert!(
            (y0 - 1.52).abs() < 1e-9 && (y1 - 4.48).abs() < 1e-9,
            "{y0} {y1}"
        );
        assert!(spikes(std::slice::from_ref(&spiky)) && !spikes(std::slice::from_ref(&plain)));
        let drawn = lines("k", std::slice::from_ref(&spiky), xs, (y0, y1), LINEAR).into_string();
        assert!(drawn.contains(r#"data-cut="120:2.7:90""#), "{drawn}");
        // Asked for everything: the axis reaches the spike, and nothing is cut.
        let (_, (y0, y1)) = span(std::slice::from_ref(&spiky), true);
        assert_eq!((y0, y1), (1.5, 90.0));
        let drawn = lines("k", std::slice::from_ref(&spiky), xs, (y0, y1), LINEAR).into_string();
        assert!(drawn.contains(r#"data-cut="""#));
        let smooth = Line::of("a".into(), "c0", false, &spots, true);
        let drawn = lines(
            "k",
            &[smooth],
            xs,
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
            &places(&[(0.0, 1.0, 1.0, 1.0), (1.0, 2.0, 2.0, 2.0)]),
            false,
        );
        assert!(exact.range.is_empty());
    }

    #[test]
    fn a_curve_in_another_unit_keeps_its_shape_against_an_axis_of_its_own() {
        let loss = line(&[(0.0, 2.0), (1.0, 1.0), (2.0, 0.5)]);
        let rate = line(&[(0.0, 0.001), (1.0, 0.003), (2.0, 0.002)]);
        // Named units decide. Without them, values of a like size share an axis.
        assert!(alike(&loss, Some("nats"), &rate, Some("nats")));
        assert!(!alike(&loss, Some("nats"), &rate, None));
        assert!(!alike(&loss, None, &rate, None));
        assert!(alike(
            &loss,
            None,
            &line(&[(0.0, 2.6), (2.0, 0.9)]),
            Some("")
        ));
        let guest = Line {
            name: "lr".into(),
            class: "c1",
            ..rate
        }
        .fitted();
        assert_eq!(guest.own, Some((0.001, 0.003)));
        let both = [loss, guest];
        // The axis is the host's alone.
        let (xs, ys) = span(&both, false);
        assert_eq!(ys, (0.5, 2.0));
        let drawn = lines("k", &both, xs, ys, LINEAR).into_string();
        // The guest fills the plot's height a little inside its edges, says its own range
        // for the readout, and has no dot at its end.
        assert!(
            drawn.contains(r#"class="ln c1 guest" data-n="lr" data-y="0.001 0.003" d="M0.0 960.0 500.0 40.0 1000.0 500.0""#),
            "{drawn}"
        );
        assert_eq!(drawn.matches("class=\"end ").count(), 1);
    }

    fn part(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name: &str| pairs.iter().find(|p| p.0 == name).map(|p| p.1.to_string())
    }

    #[test]
    fn what_an_address_asks_of_the_charts_survives_the_round_trip() {
        let look = View::read(&part(&[
            ("log", "loss,a%2Cb"),
            ("logx", "1"),
            ("all", "loss"),
            ("read", "lr"),
            ("smooth", "twema"),
            ("strength", "0.25"),
            ("on", "time"),
            ("x", "120,480.5"),
            ("by", "~time"),
        ]));
        assert_eq!(look.logs, ["loss", "a,b"]);
        assert!(look.log_x() && look.whole_y("loss") && !look.whole_y("lr"));
        assert_eq!(look.smooth, how(Smoother::Twema, 0.25));
        assert_eq!(
            (look.on, look.zoom.clone()),
            (On::Elapsed, Some((120.0, 480.5, "~time".into())))
        );
        assert_eq!(
            look.query(),
            "log=loss%2Ca%252Cb&logx=1&all=loss&read=lr&smooth=twema&strength=0.25&on=time&x=120%2C480.5&by=~time"
        );
        assert_eq!(
            View::read(&|name| look
                .parts()
                .into_iter()
                .find(|p| p.0 == name)
                .and_then(|p| p.1)),
            look
        );
        // The zoom holds for curves along the x-axis it was made on.
        assert_eq!(look.range("~time", None), Some((120.0, 480.5)));
        assert_eq!(look.range("examples", Some((0.0, 9.0))), None);
        // Another x-axis: the zoom was picked on the old one, so it goes.
        assert_eq!(look.along(On::Clock).zoom, None);
        assert_eq!(
            look.whole().query(),
            "log=loss%2Ca%252Cb&logx=1&all=loss&read=lr&smooth=twema&strength=0.25&on=time"
        );
        // One curve of a chart is read at a time.
        assert_eq!(look.reading("loss", &["loss", "lr", "val"]).read, ["loss"]);
        assert_eq!(look.switched("loss").logs, ["a,b"]);
        // The time of day has no log axis, whatever the address says.
        assert!(!look.along(On::Clock).log_x() && !look.switched_x().logx);
        // As 0.1 wrote smoothing.
        assert_eq!(
            View::read(&part(&[("smooth", "1")])).smooth,
            how(Smoother::Gaussian, 0.35)
        );
        assert_eq!(
            View::read(&part(&[("smooth", "2")])).smooth.how,
            Smoother::Gaussian
        );
        // Nonsense asks for nothing.
        let none = View::read(&part(&[
            ("smooth", "9"),
            ("x", "5,1"),
            ("log", ""),
            ("on", "moon"),
            ("strength", "x"),
        ]));
        assert_eq!(none, View::default());
        assert_eq!(none.query(), "");
        // The newest part: the last fifth of whatever the axis holds, unless a zoom says more.
        let latest = View::read(&part(&[("latest", "1")]));
        assert_eq!(
            latest.range("steps", Some((0.0, 1000.0))),
            Some((800.0, 1000.0))
        );
        assert_eq!(latest.range("steps", None), None);
        assert_eq!(latest.query(), "latest=1");
        assert!(!latest.whole().latest);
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

    #[test]
    fn a_log_axis_across_ends_where_the_values_do_with_a_strip_for_zero() {
        let across = Look {
            logx: true,
            ..LINEAR
        };
        let drawn = lines(
            "loss",
            &[line(&[(1.0, 3.0), (10.0, 2.0), (100.0, 1.0)])],
            (1.0, 100.0),
            (1.0, 3.0),
            across,
        )
        .into_string();
        // 1, 10 and 100 sit at the left, the middle and the right; the ends are powers of ten.
        assert!(
            drawn.contains(r#"d="M0.0 0.0 500.0 500.0 1000.0 1000.0""#),
            "{drawn}"
        );
        assert!(drawn.contains(r#"data-r="0 2 1 3""#) && drawn.contains(r#"data-ax="log 0 n 0""#));
        // A point at zero: a strip on the left holds it, and the rest keeps its spacing.
        let drawn = lines(
            "loss",
            &[line(&[(0.0, 3.0), (1.0, 3.0), (10.0, 2.0), (100.0, 1.0)])],
            (0.0, 100.0),
            (1.0, 3.0),
            across,
        )
        .into_string();
        assert!(
            drawn.contains(r#"d="M0.0 0.0 80.0 0.0 540.0 500.0 1000.0 1000.0""#),
            "{drawn}"
        );
        assert!(drawn.contains(r#"data-ax="log 80 n 0""#) && drawn.contains("≤ 0"));
        // Zoomed inside a decade: the axis is the stretch asked for, no wider.
        let drawn = lines(
            "loss",
            &[line(&[(200.0, 3.0), (400.0, 1.0)])],
            (200.0, 400.0),
            (1.0, 3.0),
            across,
        )
        .into_string();
        assert!(drawn.contains(r#"d="M0.0 0.0 1000.0 1000.0""#), "{drawn}");
        // The time of day has no log axis.
        let clock = Look {
            on: On::Clock,
            ..across
        };
        let drawn = lines(
            "loss",
            &[line(&[(1.0, 3.0), (100.0, 1.0)])],
            (1.0, 100.0),
            (1.0, 3.0),
            clock,
        )
        .into_string();
        assert!(drawn.contains(r#"data-ax="lin 0 c 0""#));
    }

    #[test]
    fn a_time_axis_is_marked_in_lengths_of_time_or_times_of_day() {
        let since = Look {
            on: On::Elapsed,
            by: "~time",
            ..LINEAR
        };
        let drawn = lines(
            "loss",
            &[line(&[(0.0, 3.0), (2700.0, 1.0)])],
            (0.0, 2700.0),
            (1.0, 3.0),
            since,
        )
        .into_string();
        for words in ["10 min", "20 min", "30 min", "40 min"] {
            assert!(drawn.contains(&format!(">{words}<")), "{words} {drawn}");
        }
        assert!(drawn.contains(r#"data-ax="lin 0 e 0""#) && drawn.contains(r#"data-x="~time""#));
        // From 22:46 to 23:29 in a zone an hour ahead of UTC.
        let start = 1_796_852_760.0;
        let clock = Look {
            on: On::Clock,
            offset: 3600.0,
            by: "~clock",
            ..LINEAR
        };
        let drawn = lines(
            "loss",
            &[line(&[(start, 3.0), (start + 2580.0, 1.0)])],
            (start, start + 2580.0),
            (1.0, 3.0),
            clock,
        )
        .into_string();
        for words in ["22:50", "23:00", "23:10", "23:20"] {
            assert!(drawn.contains(&format!(">{words}<")), "{words} {drawn}");
        }
        assert!(drawn.contains(r#"data-ax="lin 0 c 3600""#));
    }

    #[test]
    fn two_names_at_ends_close_together_do_not_overlap() {
        let named = Look {
            named: true,
            ..LINEAR
        };
        let two = |a: f64, b: f64| {
            let mut low = line(&[(0.0, 10.0), (40.0, a)]);
            low.name = "member 1".into();
            let mut high = line(&[(0.0, 10.0), (40.0, b)]);
            high.name = "member 7".into();
            lines("accuracy", &[low, high], (0.0, 40.0), (0.0, 100.0), named).into_string()
        };
        // Near the top both names would go below their ends, onto each other: one is kept.
        let close = two(93.4, 95.0);
        assert!(
            close.contains("member 7 95") && !close.contains("member 1 93.4"),
            "{close}"
        );
        // Apart, both are written.
        let apart = two(40.0, 95.0);
        assert!(
            apart.contains("member 7 95") && apart.contains("member 1 40"),
            "{apart}"
        );
        // A line that ends near the left edge has its name after its end, not off the plot.
        let mut short_one = line(&[(0.0, 2.3), (1.0, 2.08)]);
        short_one.name = "1 epoch".into();
        let long_one = line(&[(0.0, 2.3), (27.0, 0.69)]);
        let drawn = lines(
            "loss",
            &[short_one, long_one],
            (0.0, 27.0),
            (0.0, 3.0),
            named,
        )
        .into_string();
        assert!(
            drawn.contains(r#"class="lab up after" style="left:3.70%;"#),
            "{drawn}"
        );
        assert!(
            drawn.contains(r#"class="lab dn" style="right:0.00%;"#),
            "{drawn}"
        );
    }

    #[test]
    fn sparse_curves_emit_monotone_beziers_while_straight_lines_stay_straight() {
        // Sparse curved loss curve: emits cubic Bezier curvature on the visible path and keeps
        // a hidden straight polyline on data-n for hover.js.
        let curved = lines(
            "loss",
            &[line(&[(0.0, 2.0), (1.0, 0.8), (2.0, 0.3), (3.0, 0.1)])],
            (0.0, 3.0),
            (0.0, 2.0),
            LINEAR,
        )
        .into_string();
        assert!(
            curved.contains(r#"class="ln c0" d="M0.0 0.0C"#),
            "expected curved visible path: {curved}"
        );
        assert!(
            curved.contains(r#"class="ln c0" data-n="a" d="M0.0 0.0 333.3 600.0 666.7 850.0 1000.0 950.0" display="none""#),
            "expected hidden straight polyline for hover.js: {curved}"
        );
        assert_eq!(curved.matches(r#"data-n="a""#).count(), 1);

        // Genuinely straight lines stay straight: no C command, single path, no hidden copy.
        let straight_cases: &[&[(f64, f64)]] = &[
            &[(0.0, 5.0), (1.0, 5.0), (2.0, 5.0), (3.0, 5.0)],
            &[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0), (3.0, 3.0)],
            &[(0.0, 10.0), (1.0, 9.0), (4.0, 6.0), (10.0, 0.0)],
            &[(0.0, 1.0), (1.0, 3.0)],
        ];
        for pts in straight_cases {
            let (xs, ys) = span(&[line(pts)], false);
            let drawn = lines("straight", &[line(pts)], xs, ys, LINEAR).into_string();
            assert!(!drawn.contains('C'), "unexpected curve in {pts:?}: {drawn}");
            assert!(
                !drawn.contains(r#"display="none""#),
                "unexpected hidden path for straight line {pts:?}: {drawn}"
            );
        }
    }

    #[test]
    fn curvature_is_computed_in_pixel_space_and_never_overshoots_spikes() {
        // Exponential decay: curved in linear space, strictly straight in log-y pixel space.
        let exp_line = [line(&[(0.0, 100.0), (1.0, 10.0), (2.0, 1.0)])];
        let linear = lines("loss", &exp_line, (0.0, 2.0), (1.0, 100.0), LINEAR).into_string();
        assert!(linear.contains(r#"class="ln c0" d="M0.0 0.0C"#), "{linear}");
        let log_y = lines("loss", &exp_line, (0.0, 2.0), (1.0, 100.0), LOG).into_string();
        assert!(!log_y.contains('C'), "log-y straight line curved: {log_y}");

        // Spiky loss curve with flat runs and extreme jumps: every Bezier control point must
        // lie strictly inside its segment's bounding box (zero overshoot / wobble).
        let spiky = [
            (0.0, 800.0),
            (100.0, 800.0),
            (200.0, 100.0),
            (300.0, 800.0),
            (400.0, 800.0),
            (500.0, 0.0),
            (600.0, 1000.0),
            (1000.0, 1000.0),
        ];
        let (d, curved) = smooth_path(&spiky);
        assert!(curved, "{d}");
        assert!(!d.contains("NaN") && !d.contains("inf"), "{d}");

        // Parse M/L/C commands and assert every segment's control points stay inside
        // [x0, x1] x [min(y0, y1), max(y0, y1)] and never leave [0, 1000].
        let mut cursor = d.as_str();
        let mut mode = b' ';
        let mut nums: Vec<f64> = Vec::new();
        let mut cur = spiky[0];
        let mut idx = 0usize;
        let flush = |mode: u8, nums: &mut Vec<f64>, cur: &mut (f64, f64), idx: &mut usize| {
            match mode {
                b'M' => {
                    assert!(nums.len() >= 2 && nums.len().is_multiple_of(2));
                    *cur = (nums[0], nums[1]);
                    for pair in nums[2..].as_chunks::<2>().0 {
                        *idx += 1;
                        assert_eq!((pair[0], pair[1]), spiky[*idx]);
                        *cur = (pair[0], pair[1]);
                    }
                }
                b'L' => {
                    assert!(nums.len() >= 2 && nums.len().is_multiple_of(2));
                    for pair in nums.as_chunks::<2>().0 {
                        *idx += 1;
                        assert_eq!((pair[0], pair[1]), spiky[*idx]);
                        *cur = (pair[0], pair[1]);
                    }
                }
                b'C' => {
                    assert!(nums.len() >= 6 && nums.len().is_multiple_of(6));
                    for seg in nums.as_chunks::<6>().0 {
                        *idx += 1;
                        let next = spiky[*idx];
                        assert_eq!((seg[4], seg[5]), next);
                        let (x_lo, x_hi) = (cur.0.min(next.0), cur.0.max(next.0));
                        let (y_lo, y_hi) = (cur.1.min(next.1), cur.1.max(next.1));
                        for (cx, cy) in [(seg[0], seg[1]), (seg[2], seg[3])] {
                            assert!(
                                cx >= x_lo - 0.1 && cx <= x_hi + 0.1,
                                "x overshoot {cx} outside [{x_lo}, {x_hi}] in {d}"
                            );
                            assert!(
                                cy >= y_lo - 0.1 && cy <= y_hi + 0.1,
                                "y overshoot {cy} outside [{y_lo}, {y_hi}] in {d}"
                            );
                            assert!((0.0..=1000.0).contains(&cy), "out of plot: {cy}");
                        }
                        *cur = next;
                    }
                }
                _ => {}
            }
            nums.clear();
        };
        while !cursor.is_empty() {
            let b = cursor.as_bytes()[0];
            if matches!(b, b'M' | b'L' | b'C') {
                flush(mode, &mut nums, &mut cur, &mut idx);
                mode = b;
                cursor = &cursor[1..];
            } else if b == b' ' {
                cursor = &cursor[1..];
            } else {
                let end = cursor.find([' ', 'M', 'L', 'C']).unwrap_or(cursor.len());
                nums.push(cursor[..end].parse::<f64>().unwrap());
                cursor = &cursor[end..];
            }
        }
        flush(mode, &mut nums, &mut cur, &mut idx);
        assert_eq!(idx, spiky.len() - 1);
        // Flat stretches stay straight (no curve between (0,800) and (100,800)).
        assert!(d.starts_with("M0.0 800.0 100.0 800.0C"), "{d}");

        // On a log y-axis with a <= 0 strip (positive ceiling at 920), a strictly positive
        // curved series never bows into the strip below 920.
        let positive = line(&[(0.0, 10.0), (1.0, 1.0), (2.0, 10.0)]);
        let mut with_zero = line(&[(0.0, 10.0), (1.0, 0.0), (2.0, 10.0)]);
        with_zero.name = "b".into();
        with_zero.class = "c1";
        let drawn = lines("k", &[positive, with_zero], (0.0, 2.0), (0.0, 10.0), LOG).into_string();
        let needle = r#"<path class="ln c0" d=""#;
        let start = drawn.find(needle).expect("visible positive curve") + needle.len();
        let path_d = &drawn[start..start + drawn[start..].find('"').unwrap()];
        assert!(path_d.contains('C'), "{path_d}");
        let ys: Vec<f64> = path_d
            .replace(['M', 'L', 'C'], " ")
            .split_whitespace()
            .map(|s| s.parse::<f64>().unwrap())
            .skip(1)
            .step_by(2)
            .collect();
        assert!(ys.iter().all(|&y| (0.0..=920.0).contains(&y)), "{path_d}");
    }

    #[test]
    fn smooth_paths_handle_thin_raw_duplicate_x_and_stay_compact() {
        // Thin and raw lines curve when non-collinear and stay clean on duplicate x.
        let mut l = line(&[(0.0, 2.0), (1.0, 0.5), (2.0, 1.5)]);
        l.thin.push(vec![(0.0, 1.8), (1.0, 0.6), (2.0, 1.4)]);
        l.raw = vec![(0.0, 2.0), (1.0, 0.2), (2.0, 1.6)];
        let drawn = lines("k", &[l], (0.0, 2.0), (0.0, 2.0), LINEAR).into_string();
        assert!(drawn.contains(r#"class="ln thin c0" d="M"#) && drawn.contains('C'));
        assert!(drawn.contains(r#"class="ln raw c0" data-of="a""#));
        assert!(drawn.contains(r#"class="ln raw c0" d="M"#));

        // Multiple x <= 0 points collapse onto x = 0 on a log-x strip without NaN.
        let dup_x = lines(
            "k",
            &[line(&[
                (-1.0, 3.0),
                (0.0, 2.0),
                (1.0, 1.0),
                (10.0, 2.0),
                (100.0, 1.0),
            ])],
            (-1.0, 100.0),
            (1.0, 3.0),
            Look {
                logx: true,
                ..LINEAR
            },
        )
        .into_string();
        assert!(!dup_x.contains("NaN") && dup_x.contains('C'), "{dup_x}");

        // Cheap: dense smooth curves stay compact because sub-quantum segments stay straight,
        // and even a worst-case 600-point zigzag stays well under 3.5x the polyline size.
        let dense_smooth: Vec<(f64, f64)> = (0..DRAWN)
            .map(|i| {
                let t = i as f64 / (DRAWN - 1) as f64;
                (t * 1000.0, t * t * 1000.0)
            })
            .collect();
        let (d_smooth, _) = smooth_path(&dense_smooth);
        let straight_len = straight_path(&dense_smooth).len();
        assert!(
            d_smooth.len() <= straight_len + 64,
            "dense smooth path grew unexpectedly: {} vs {}",
            d_smooth.len(),
            straight_len
        );

        let dense_spiky: Vec<(f64, f64)> = (0..DRAWN)
            .map(|i| {
                let x = i as f64 / (DRAWN - 1) as f64 * 1000.0;
                let y = if i % 2 == 0 { 100.0 } else { 900.0 };
                (x, y)
            })
            .collect();
        let (d_spiky, curved) = smooth_path(&dense_spiky);
        assert!(curved);
        let spiky_straight_len = straight_path(&dense_spiky).len();
        assert!(
            d_spiky.len() < spiky_straight_len * 7 / 2,
            "dense spiky path grew too much: {} vs {}",
            d_spiky.len(),
            spiky_straight_len
        );
    }
}
