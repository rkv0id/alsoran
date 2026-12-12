//! An experiment read as a search: a grid, a random search or an optimiser's trials. Each
//! finished run is a trial, the settings that differ between runs are the axes, and one
//! number is the result. Nothing is stored for this: it is drawn from what the experiment's
//! table already reads. It describes and never judges: a rank correlation, not an importance.

use crate::model::{plain, Ask, Experiment, RunRow};
use crate::stats::{log_ticks, num, short, ticks};
use maud::{html, Markup, PreEscaped};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// The most settings drawn as slices, and as axes of the parallel lines.
pub const SLICES: usize = 12;
pub const AXES: usize = 8;
/// Trials listed before the rest fold away.
pub const LISTED: usize = 40;
/// The steps of the colour that says how good a result is.
const STEPS: usize = 7;
const STEP_CLASSES: [&str; STEPS] = ["q0", "q1", "q2", "q3", "q4", "q5", "q6"];
/// A setting of numbers that takes this many values or fewer is marked at each of them.
const FEW: usize = 6;
/// The name the result goes by where a kept range is written down.
const RESULT: &str = "=";

/// A run's settings as flat pairs, each value as it was sent: {"a": {"b": 1}} is "a.b" = 1.
pub fn leaves(prefix: &str, value: &Value, out: &mut BTreeMap<String, Value>, depth: usize) {
    match value {
        Value::Object(map) if depth < 6 && !map.is_empty() => {
            for (key, value) in map {
                let name = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                leaves(&name, value, out, depth + 1);
            }
        }
        _ if prefix.is_empty() => {
            out.insert("config".into(), value.clone());
        }
        _ => {
            out.insert(prefix.to_string(), value.clone());
        }
    }
}

/// How a setting lies along an axis.
#[derive(Debug, Clone, PartialEq)]
pub enum Scale {
    Linear(f64, f64),
    /// Every value above zero and the largest ten times the smallest or more.
    Log(f64, f64),
    /// Names, each with a column of its own, in the order of the sort.
    Names(Vec<String>),
}

impl Scale {
    /// Where a value lies, from 0 to 1. A name's value is its place in the list.
    pub fn place(&self, value: f64) -> f64 {
        let along = |low: f64, high: f64, v: f64| {
            if high > low {
                (v - low) / (high - low)
            } else {
                0.5
            }
        };
        match self {
            Scale::Linear(low, high) => along(*low, *high, value),
            Scale::Log(low, high) => along(low.ln(), high.ln(), value.max(*low).ln()),
            Scale::Names(names) => (value + 0.5) / names.len().max(1) as f64,
        }
    }

    /// The value at a place: what a range dragged on an axis keeps.
    fn word(&self) -> &'static str {
        match self {
            Scale::Linear(..) => "lin",
            Scale::Log(..) => "log",
            Scale::Names(..) => "names",
        }
    }

    fn ends(&self) -> (f64, f64) {
        match self {
            Scale::Linear(low, high) | Scale::Log(low, high) => (*low, *high),
            Scale::Names(names) => (-0.5, names.len() as f64 - 0.5),
        }
    }

    /// The marks along the axis: where, and the words.
    fn marks(&self, about: usize) -> Vec<(f64, String)> {
        match self {
            Scale::Linear(low, high) => {
                let inside: Vec<f64> = ticks(*low, *high, about)
                    .2
                    .into_iter()
                    .filter(|m| *m >= *low && *m <= *high)
                    .collect();
                let words = crate::stats::labels(&inside);
                inside
                    .iter()
                    .zip(words)
                    .map(|(m, w)| (self.place(*m), w))
                    .collect()
            }
            Scale::Log(low, high) => {
                let inside: Vec<f64> = log_ticks(*low, *high)
                    .2
                    .into_iter()
                    .filter(|m| *m >= *low * (1.0 - 1e-9) && *m <= *high * (1.0 + 1e-9))
                    .collect();
                // An axis that holds no power of ten is marked at its ends.
                let inside = if inside.is_empty() {
                    vec![*low, *high]
                } else {
                    inside
                };
                inside.iter().map(|m| (self.place(*m), num(*m))).collect()
            }
            Scale::Names(names) => names
                .iter()
                .enumerate()
                .map(|(i, name)| (self.place(i as f64), name.clone()))
                .collect(),
        }
    }
}

#[derive(Debug)]
pub struct Setting {
    pub key: String,
    pub scale: Scale,
    /// One per trial: its number, or its name's place in the list. None: the run has none.
    pub values: Vec<Option<f64>>,
    /// Spearman's rank correlation with the result, for a setting of numbers.
    pub rho: Option<f64>,
    /// The numbers it takes, when they are few: the axis is marked at each.
    pub few: Vec<f64>,
}

impl Setting {
    /// The marks along its axis, none closer to the one before than `gap` of the axis.
    fn marks(&self, about: usize, gap: f64) -> Vec<(f64, String)> {
        let all = if self.few.is_empty() {
            self.scale.marks(about)
        } else {
            self.few
                .iter()
                .map(|v| (self.scale.place(*v), num(*v)))
                .collect()
        };
        let mut kept: Vec<(f64, String)> = Vec::new();
        for mark in all {
            if kept.last().is_none_or(|last| mark.0 - last.0 >= gap) {
                kept.push(mark);
            }
        }
        kept
    }

    /// A trial's value as words.
    fn words(&self, trial: usize) -> String {
        match (self.values[trial], &self.scale) {
            (None, _) => "–".into(),
            (Some(v), Scale::Names(names)) => names.get(v as usize).cloned().unwrap_or_default(),
            (Some(v), _) => num(v),
        }
    }
}

#[derive(Debug)]
pub struct Trial<'a> {
    pub run: &'a RunRow,
    /// Its place among all the experiment's runs: what ties its marks together on the screen.
    pub at: usize,
    pub value: f64,
    /// How good, from 0 (worst) up, by rank.
    pub step: usize,
    /// Inside every range that is kept.
    pub kept: bool,
}

#[derive(Debug)]
pub struct Search<'a> {
    /// The column that is the result.
    pub column: usize,
    /// The highest result is the best one.
    pub high: bool,
    /// In the order they ran.
    pub trials: Vec<Trial<'a>>,
    /// The most correlated first, then the settings of names.
    pub settings: Vec<Setting>,
    /// What the axis of results shows: the values, without the few that lie far off.
    pub range: (f64, f64),
    /// The ranges kept: a setting's key (or the result), from, to.
    pub keep: Vec<(String, f64, f64)>,
}

/// Spearman's rank correlation: Pearson's on ranks, ties sharing their mean rank.
pub fn rank_correlation(xs: &[f64], ys: &[f64]) -> Option<f64> {
    let n = xs.len();
    if n < 3 || n != ys.len() {
        return None;
    }
    let ranks = |values: &[f64]| {
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|a, b| values[*a].total_cmp(&values[*b]));
        let mut ranks = vec![0.0; n];
        let mut i = 0;
        while i < n {
            let mut j = i;
            while j + 1 < n && values[order[j + 1]] == values[order[i]] {
                j += 1;
            }
            let shared = (i + j) as f64 / 2.0 + 1.0;
            for k in i..=j {
                ranks[order[k]] = shared;
            }
            i = j + 1;
        }
        ranks
    };
    let (rx, ry) = (ranks(xs), ranks(ys));
    let mean = (n as f64 + 1.0) / 2.0;
    let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (dx, dy) = (rx[i] - mean, ry[i] - mean);
        xy += dx * dy;
        xx += dx * dx;
        yy += dy * dy;
    }
    (xx > 0.0 && yy > 0.0).then(|| xy / (xx * yy).sqrt())
}

/// The kept ranges as the address writes them: "lr~0.001~0.01|width~64~256".
fn kept(text: Option<&str>) -> Vec<(String, f64, f64)> {
    text.unwrap_or_default()
        .split('|')
        .filter_map(|part| {
            let mut fields = part.rsplitn(3, '~');
            let to: f64 = fields.next()?.parse().ok()?;
            let from: f64 = fields.next()?.parse().ok()?;
            let key = fields.next()?.to_string();
            (from.is_finite() && to.is_finite() && !key.is_empty())
                .then(|| (key, from.min(to), from.max(to)))
        })
        .collect()
}

fn written(keep: &[(String, f64, f64)]) -> Option<String> {
    (!keep.is_empty()).then(|| {
        keep.iter()
            .map(|(key, from, to)| format!("{key}~{from}~{to}"))
            .collect::<Vec<_>>()
            .join("|")
    })
}

/// Reads an experiment as a search. None when it has no result to read or no finished run.
pub fn read<'a>(e: &'a Experiment, ask: &Ask) -> Option<Search<'a>> {
    let column = e.focus?;
    let high = ask.best.as_deref() == Some("high");
    let mut trials: Vec<Trial> = e
        .runs
        .iter()
        .enumerate()
        .filter(|(_, run)| run.mark == "finished")
        .filter_map(|(at, run)| {
            let value = run.values.get(column).copied().flatten()?;
            value.is_finite().then_some(Trial {
                run,
                at,
                value,
                step: 0,
                kept: true,
            })
        })
        .collect();
    if trials.is_empty() {
        return None;
    }
    let results: Vec<f64> = trials.iter().map(|t| t.value).collect();

    // How good each is, by rank: a result far off does not wash the others out.
    let mut order: Vec<usize> = (0..trials.len()).collect();
    order.sort_by(|a, b| results[*a].total_cmp(&results[*b]));
    if !high {
        order.reverse();
    }
    for (rank, trial) in order.iter().enumerate() {
        trials[*trial].step = rank * STEPS / trials.len();
    }

    let keys: BTreeSet<&String> = trials.iter().flat_map(|t| t.run.settings.keys()).collect();
    let mut settings: Vec<Setting> = keys
        .into_iter()
        .filter_map(|key| {
            let sent: Vec<Option<&Value>> =
                trials.iter().map(|t| t.run.settings.get(key)).collect();
            let numbers = sent
                .iter()
                .flatten()
                .all(|v| v.as_f64().is_some_and(f64::is_finite));
            if numbers {
                let values: Vec<Option<f64>> =
                    sent.iter().map(|v| v.and_then(Value::as_f64)).collect();
                let (low, high) = values
                    .iter()
                    .flatten()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| {
                        (a.0.min(*v), a.1.max(*v))
                    });
                if high <= low {
                    return None;
                }
                let scale = if low > 0.0 && high / low >= 10.0 {
                    Scale::Log(low, high)
                } else {
                    Scale::Linear(low, high)
                };
                let (xs, ys): (Vec<f64>, Vec<f64>) = values
                    .iter()
                    .zip(&results)
                    .filter_map(|(x, y)| Some(((*x)?, *y)))
                    .unzip();
                let mut few: Vec<f64> = xs.clone();
                few.sort_by(f64::total_cmp);
                few.dedup();
                Some(Setting {
                    key: key.clone(),
                    scale,
                    values,
                    rho: rank_correlation(&xs, &ys),
                    few: if few.len() <= FEW { few } else { Vec::new() },
                })
            } else {
                let words: Vec<Option<String>> = sent.iter().map(|v| v.map(plain)).collect();
                let names: Vec<String> = words
                    .iter()
                    .flatten()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .cloned()
                    .collect();
                if names.len() < 2 {
                    return None;
                }
                let values = words
                    .iter()
                    .map(|w| {
                        let w = w.as_ref()?;
                        names.iter().position(|n| n == w).map(|i| i as f64)
                    })
                    .collect();
                Some(Setting {
                    key: key.clone(),
                    scale: Scale::Names(names),
                    values,
                    rho: None,
                    few: Vec::new(),
                })
            }
        })
        .collect();
    settings.sort_by(|a, b| {
        let strength = |s: &Setting| s.rho.map_or(-1.0, f64::abs);
        strength(b)
            .total_cmp(&strength(a))
            .then_with(|| a.key.cmp(&b.key))
    });

    // The axis of results follows the bulk: three spreads of the middle half past it.
    let mut sorted = results.clone();
    sorted.sort_by(f64::total_cmp);
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    let (q1, q3) = (at(0.25), at(0.75));
    let reach = (q3 - q1) * 3.0;
    let (low, high_end) = (sorted[0], sorted[sorted.len() - 1]);
    let range = if reach > 0.0 {
        (low.max(q1 - reach), high_end.min(q3 + reach))
    } else {
        (low, high_end)
    };
    let range = if range.1 > range.0 {
        range
    } else {
        (range.0 - 0.5, range.1 + 0.5)
    };

    let keep: Vec<(String, f64, f64)> = kept(ask.keep.as_deref())
        .into_iter()
        .filter(|(key, ..)| key == RESULT || settings.iter().any(|s| s.key == *key))
        .collect();
    for (i, trial) in trials.iter_mut().enumerate() {
        trial.kept = keep.iter().all(|(key, from, to)| {
            let value = if key == RESULT {
                Some(trial.value)
            } else {
                settings
                    .iter()
                    .find(|s| s.key == *key)
                    .and_then(|s| s.values[i])
            };
            value.is_some_and(|v| v >= *from && v <= *to)
        });
    }
    Some(Search {
        column,
        high,
        trials,
        settings,
        range,
        keep,
    })
}

impl Search<'_> {
    /// The two settings of the pair: the ones the address names, else the first two.
    pub fn pair(&self, ask: &Ask) -> Option<(&Setting, &Setting)> {
        let named: Vec<&Setting> = ask
            .pair
            .as_deref()
            .unwrap_or_default()
            .split('~')
            .filter_map(|key| self.settings.iter().find(|s| s.key == key))
            .collect();
        match named[..] {
            [a, b] if a.key != b.key => Some((a, b)),
            [a] => Some((a, self.settings.iter().find(|s| s.key != a.key)?)),
            _ => Some((self.settings.first()?, self.settings.get(1)?)),
        }
    }

    /// The address part that keeps a range more, or one less.
    pub fn keeping(&self, key: &str, range: Option<(f64, f64)>) -> Option<String> {
        let mut keep: Vec<(String, f64, f64)> =
            self.keep.iter().filter(|k| k.0 != key).cloned().collect();
        if let Some((from, to)) = range {
            keep.push((key.to_string(), from, to));
        }
        written(&keep)
    }

    fn up(&self, value: f64) -> f64 {
        ((value - self.range.0) / (self.range.1 - self.range.0)).clamp(0.0, 1.0)
    }

    fn result_scale(&self) -> Scale {
        Scale::Linear(self.range.0, self.range.1)
    }
}

/// Where a mark sits in a plot, in percent: a little inside the edges.
fn inside(place: f64) -> f64 {
    4.0 + place.clamp(0.0, 1.0) * 92.0
}

/// A number from 0 to 1 that is the same for the same trial every time: how far a dot in a
/// column of names stands from the column's middle.
fn scatter(at: usize) -> f64 {
    ((at as u64).wrapping_mul(2_654_435_761) % 1000) as f64 / 1000.0
}

fn class(colour: Option<usize>) -> &'static str {
    crate::chart::class(colour).0
}

/// The dots of a plot as one picture: a path per colour, the trials left out first and the
/// better ones last, so they lie on top. Beside it, each trial's place on the plot in tenths
/// of a percent, in the order the trials ran, for the hover to find and light them.
fn dots(
    s: &Search,
    colours: &BTreeMap<&str, Option<usize>>,
    by_result: bool,
    at: &dyn Fn(usize) -> Option<(f64, f64, bool)>,
) -> (String, String) {
    let mut groups: BTreeMap<(bool, usize, &str, bool), String> = BTreeMap::new();
    let mut places = Vec::with_capacity(s.trials.len());
    for (i, trial) in s.trials.iter().enumerate() {
        let Some((x, y, far)) = at(i) else {
            places.push(String::new());
            continue;
        };
        let (x, y) = (
            (inside(x) * 10.0).round() as i32,
            ((100.0 - inside(y)) * 10.0).round() as i32,
        );
        let colour = if by_result {
            STEP_CLASSES[trial.step.min(STEPS - 1)]
        } else {
            class(colours.get(trial.run.variant.as_str()).copied().flatten())
        };
        let _ = write!(
            groups
                .entry((trial.kept, trial.step, colour, far))
                .or_default(),
            "M{x} {y}h0"
        );
        places.push(format!("{x} {y}"));
    }
    // The trials left out are faded as one group, so a hollow dot stays hollow.
    let (mut out, mut svg) = (String::new(), String::new());
    for ((kept, _, colour, far), d) in &groups {
        let into = if *kept { &mut svg } else { &mut out };
        let _ = write!(into, r#"<path class="dt {colour}" d="{d}"/>"#);
        if *far {
            let _ = write!(into, r#"<path class="dt hole" d="{d}"/>"#);
        }
    }
    if !out.is_empty() {
        svg = format!(r#"<g class="out">{out}</g>{svg}"#);
    }
    (svg, places.join(","))
}

/// A trial as the list and the hover name it: its variant, and its repeat when it has one.
fn named(trial: &Trial) -> String {
    if trial.run.label.is_empty() {
        trial.run.variant.clone()
    } else {
        format!("{} · {}", trial.run.variant, trial.run.label)
    }
}

/// The marks of the result up the side of a plot.
fn side(s: &Search, about: usize) -> Markup {
    html! {
        @for (place, words) in s.result_scale().marks(about) {
            span.yt style=(format!("top:{:.2}%", 100.0 - inside(place))) { (words) }
        }
    }
}

/// The marks of a setting along the foot of a plot.
fn foot(setting: &Setting, about: usize) -> Markup {
    let marks = setting.marks(about, 0.6 / about.max(1) as f64);
    // Names too many to read side by side are left to the hover.
    let crowded = matches!(&setting.scale, Scale::Names(names) if names.len() > about.max(2) * 2);
    html! {
        @if !crowded {
            @for (place, words) in &marks {
                span.xt style=(format!("left:{:.2}%", inside(*place))) { (words) }
            }
        }
    }
}

/// Faint lines across at the result's marks.
fn rules(s: &Search, about: usize) -> String {
    let mut svg = String::new();
    for (place, _) in s.result_scale().marks(about) {
        let y = (100.0 - inside(place)) * 10.0;
        let _ = write!(svg, r#"<path class="g" d="M0 {y:.1}H1000"/>"#);
    }
    svg
}

fn svg(inner: &str, label: &str) -> Markup {
    PreEscaped(format!(
        r#"<svg viewBox="0 0 1000 1000" preserveAspectRatio="none" role="img" aria-label="{}">{inner}</svg>"#,
        label.replace(['"', '<', '&'], " ")
    ))
}

fn rho(value: Option<f64>) -> Markup {
    html! {
        @if let Some(rho) = value {
            span.rho title="Rank correlation with the result: 1 rises together, −1 one falls as the other rises, 0 neither" {
                "ρ " (format!("{rho:+.2}").replace('-', "−"))
            }
        }
    }
}

/// Gives the experiment's address with some of its parts changed.
pub type Link<'a> = dyn Fn(&[(&str, Option<&str>)]) -> String + 'a;

/// The search view of an experiment's screen. `link` gives the address with parts changed.
pub fn view(e: &Experiment, ask: &Ask, s: &Search, link: &Link) -> Markup {
    let column = &e.columns[s.column];
    let colours: BTreeMap<&str, Option<usize>> = e
        .variants
        .iter()
        .map(|v| (v.name.as_str(), v.colour))
        .collect();
    let trials = s.trials.len();
    let kept = s.trials.iter().filter(|t| t.kept).count();
    let far = |value: f64| value < s.range.0 || value > s.range.1;
    let results: Vec<(String, String, bool)> = e
        .columns
        .iter()
        .map(|c| {
            (
                c.label.clone(),
                link(&[("sort", Some(&c.id)), ("dir", None), ("keep", None)]),
                c.id == column.id,
            )
        })
        .collect();
    let pair = s.pair(ask);
    let axes: Vec<&Setting> = s.settings.iter().take(AXES).collect();

    // The best so far, as steps along the order the trials ran in.
    let mut best = String::new();
    let mut so_far: Option<f64> = None;
    for (i, trial) in s.trials.iter().enumerate() {
        let better = so_far.is_none_or(|b| {
            if s.high {
                trial.value > b
            } else {
                trial.value < b
            }
        });
        if better {
            so_far = Some(trial.value);
        }
        // The line steps only where the best changes.
        let x = (inside((i as f64 + 0.5) / trials as f64) * 10.0).round() as i32;
        let y = ((100.0 - inside(s.up(so_far.unwrap_or(trial.value)))) * 10.0).round() as i32;
        if i == 0 {
            let _ = write!(best, "M{x} {y}");
        } else if better {
            let _ = write!(best, "H{x}V{y}");
        }
    }
    let _ = write!(best, "H{}", (inside(1.0) * 10.0).round() as i32);

    // The parallel lines: an axis per setting, the result last.
    let columns = axes.len() + 1;
    let across = |axis: usize| (axis as f64 + 0.5) / columns as f64 * 100.0;
    let mut lines = String::new();
    for axis in 0..columns {
        let x = across(axis) * 10.0;
        let _ = write!(lines, r#"<path class="g ax" d="M{x:.1} 40V960"/>"#);
        let key = axes.get(axis).map_or(RESULT, |a| a.key.as_str());
        if let Some((_, from, to)) = s.keep.iter().find(|k| k.0 == key) {
            let place = |v: f64| match axes.get(axis) {
                Some(setting) => setting.scale.place(v),
                None => s.up(v),
            };
            // A range of names reaches to the edges of their columns.
            let pad = if matches!(axes.get(axis).map(|a| &a.scale), Some(Scale::Names(_))) {
                0.5
            } else {
                0.0
            };
            let (a, b) = (
                (100.0 - inside(place(*from - pad))) * 10.0,
                (100.0 - inside(place(*to + pad))) * 10.0,
            );
            let _ = write!(lines, r#"<path class="keep" d="M{x:.1} {a:.1}V{b:.1}"/>"#);
        }
    }
    let mut order: Vec<usize> = (0..trials).collect();
    order.sort_by_key(|i| (s.trials[*i].kept, s.trials[*i].step));
    for i in order {
        let trial = &s.trials[i];
        let mut d = String::new();
        let mut pen_down = false;
        for axis in 0..columns {
            let place = match axes.get(axis) {
                Some(setting) => setting.values[i].map(|v| setting.scale.place(v)),
                None => Some(s.up(trial.value)),
            };
            match place {
                Some(place) => {
                    let (x, y) = (
                        (across(axis) * 10.0).round() as i32,
                        ((100.0 - inside(place)) * 10.0).round() as i32,
                    );
                    let _ = write!(d, "{}{x} {y}", if pen_down { "L" } else { "M" });
                    pen_down = true;
                }
                None => pen_down = false,
            }
        }
        let out = if trial.kept { "" } else { " out" };
        let _ = write!(
            lines,
            r#"<path class="pl q{}{out}" data-i="{i}" d="{d}"/>"#,
            trial.step
        );
    }

    // The kept trials, the best first, as far as the fold unless all are asked for.
    let all = ask.runs.is_some();
    let mut listed: Vec<usize> = (0..trials).filter(|i| s.trials[*i].kept).collect();
    listed.sort_by(|a, b| {
        let order = s.trials[*a].value.total_cmp(&s.trials[*b].value);
        if s.high {
            order.reverse()
        } else {
            order
        }
    });
    listed.truncate(if all { usize::MAX } else { LISTED });

    // What the hover says of every trial, once for the whole screen: its name, its run, its
    // result and its settings, as words.
    let said: Vec<Vec<String>> = s
        .trials
        .iter()
        .enumerate()
        .map(|(i, trial)| {
            [named(trial), trial.run.id.clone(), num(trial.value)]
                .into_iter()
                .chain(
                    s.settings
                        .iter()
                        .take(SLICES)
                        .map(|setting| setting.words(i)),
                )
                .collect()
        })
        .collect();
    let heads: Vec<&str> = std::iter::once(column.label.as_str())
        .chain(
            s.settings
                .iter()
                .take(SLICES)
                .map(|setting| setting.key.as_str()),
        )
        .collect();
    let said = serde_json::json!({ "names": heads, "trials": said })
        .to_string()
        .replace('<', "\\u003c");

    html! {
        script.trials type="application/json" { (PreEscaped(said)) }
        section.panel.search data-keep=(written(&s.keep).unwrap_or_default()) {
            header.wide {
                h2 { (column.label) }
                div.view {
                    @if results.len() > 1 { span.opts { span { "result" } (crate::chart::menu("Result", true, &results)) } }
                    span.opts {
                        span { "best" }
                        a.on[!s.high] href=(link(&[("best", None)])) aria-current=[(!s.high).then_some("true")] { "lowest" }
                        a.on[s.high] href=(link(&[("best", Some("high"))])) aria-current=[s.high.then_some("true")] { "highest" }
                    }
                    span { (num(kept as f64)) @if kept < trials { " of " (num(trials as f64)) } @if trials == 1 { " trial" } @else { " trials" } @if kept < trials { " kept" } }
                    @if !s.keep.is_empty() { a.act href=(link(&[("keep", None)])) { "keep all" } }
                }
            }
            @if s.settings.is_empty() {
                p.small { "No setting differs between these runs." }
            } @else {
                div.slices {
                    @for setting in s.settings.iter().take(SLICES) {
                        div.slice {
                            div.cap { b { (setting.key) } (rho(setting.rho)) @if matches!(setting.scale, Scale::Log(..)) { span { "log" } } }
                            @let (drawn, places) = dots(s, &colours, false, &|i| {
                                let value = setting.values[i]?;
                                let x = match &setting.scale {
                                    // Dots of one name spread across its column, each always at the same place.
                                    Scale::Names(names) => (value + 0.15 + 0.7 * scatter(s.trials[i].at)) / names.len() as f64,
                                    scale => scale.place(value),
                                };
                                Some((x, s.up(s.trials[i].value), far(s.trials[i].value)))
                            });
                            div.sp data-k=(setting.key) data-xy=(places) {
                                (svg(&format!("{}{drawn}", rules(s, 3)), &format!("{} against {}", column.label, setting.key)))
                                (side(s, 3))
                                (foot(setting, 3))
                            }
                        }
                    }
                }
                @if s.settings.len() > SLICES { p.small { (s.settings.len() - SLICES) " more settings differ; the " (SLICES) " that follow the result most closely are drawn." } }
                div.legend {
                    @for v in e.variants.iter().filter(|v| v.colour.is_some()) { span { i.sw.(class(v.colour)) {} (v.name) } }
                    span.grow {}
                    span { "each dot a finished run · hollow: off the scale" }
                }
            }
        }
        @if !s.settings.is_empty() {
            div.two.wide {
                @if let Some((a, b)) = pair {
                    @let choose = |other: &Setting, first: bool| -> Vec<(String, String, bool)> {
                        s.settings.iter().filter(|c| c.key != other.key).map(|c| {
                            let pair = if first { format!("{}~{}", c.key, other.key) } else { format!("{}~{}", other.key, c.key) };
                            (c.key.clone(), link(&[("pair", Some(&pair))]), c.key == *if first { &a.key } else { &b.key })
                        }).collect()
                    };
                    section.panel.search {
                        header.wide {
                            h2 { "Pair" }
                            div.view {
                                span.opts { span { "across" } (crate::chart::menu("Across", true, &choose(b, true))) }
                                span.opts { span { "up" } (crate::chart::menu("Up", true, &choose(a, false))) }
                            }
                        }
                        @let (drawn, places) = dots(s, &colours, true, &|i| {
                            let spread = |scale: &Scale, value: f64, turn: usize| match scale {
                                Scale::Names(names) => (value + 0.2 + 0.6 * scatter(s.trials[i].at + turn)) / names.len() as f64,
                                scale => scale.place(value),
                            };
                            Some((spread(&a.scale, a.values[i]?, 0), spread(&b.scale, b.values[i]?, 7), false))
                        });
                        div.sp.tall data-k=(a.key) data-xy=(places) {
                            (svg(&drawn, &format!("{} against {}, coloured by {}", b.key, a.key, column.label)))
                            @for (place, words) in b.marks(5, 0.08) { span.yt style=(format!("top:{:.2}%", 100.0 - inside(place))) { (words) } }
                            (foot(a, 5))
                        }
                        div.foot { (ramp(s)) span.by { (b.key) " up, " (a.key) " across" } }
                    }
                }
                section.panel.search {
                    header { h2 { "Order" } span.hint { "the result as the trials ran, and the best so far" } }
                    @let (drawn, places) = dots(s, &colours, false, &|i| Some(((i as f64 + 0.5) / trials as f64, s.up(s.trials[i].value), far(s.trials[i].value))));
                    div.sp.tall data-xy=(places) {
                        (svg(&format!(r#"{}<path class="ln cg best" d="{best}"/>{drawn}"#, rules(s, 4)), &format!("{} in the order the trials ran", column.label)))
                        (side(s, 4))
                        span.xt style=(format!("left:{:.2}%", inside(0.5 / trials as f64))) { "1" }
                        @if trials > 1 { span.xt style=(format!("left:{:.2}%", inside(1.0 - 0.5 / trials as f64))) { (num(trials as f64)) } }
                    }
                    div.foot { div.legend { span { i.sw.cg {} "best so far" } } span.by { "trial" } }
                }
            }
            section.panel.search {
                header { h2 { "Settings together" } span.hint { "a line per trial · drag along an axis to keep a range" } }
                div.scroll { div.sp.par style=(format!("min-width:{}px", columns * 84)) {
                    (svg(&lines, &format!("A line per trial across {} settings and {}", axes.len(), column.label)))
                    @for axis in 0..columns {
                        @let setting = axes.get(axis);
                        @let scale = setting.map_or_else(|| s.result_scale(), |a| a.scale.clone());
                        @let key = setting.map_or(RESULT, |a| a.key.as_str());
                        @let (low, high) = scale.ends();
                        @let held = s.keep.iter().find(|k| k.0 == key);
                        div.axis style=(format!("left:{:.2}%", across(axis))) data-k=(key) data-scale=(scale.word()) data-lo=(low) data-hi=(high)
                            data-off=[held.and_then(|_| s.keeping(key, None).or(Some(String::new())))] {
                            b title=(setting.map_or(column.label.as_str(), |a| a.key.as_str())) { (setting.map_or(column.label.as_str(), |a| a.key.as_str())) }
                            @match (&scale, setting) {
                                (Scale::Names(names), _) if names.len() <= 8 => {
                                    @for (place, words) in scale.marks(8) { span style=(format!("top:{:.2}%", 100.0 - inside(place))) { (words) } }
                                }
                                (Scale::Names(_), _) => {}
                                (_, Some(setting)) if !setting.few.is_empty() => {
                                    @for (place, words) in setting.marks(8, 0.07) { span style=(format!("top:{:.2}%", 100.0 - inside(place))) { (words) } }
                                }
                                _ => {
                                    span style=(format!("top:{:.2}%", 100.0 - inside(1.0))) { (short(high)) }
                                    span style=(format!("top:{:.2}%", 100.0 - inside(0.0))) { (short(low)) }
                                }
                            }
                        }
                    }
                } }
                div.foot { (ramp(s)) @if s.settings.len() > AXES { span.by { (AXES) " of " (s.settings.len()) " settings" } } }
            }
        }
        section.panel.search {
            header { h2 { "Trials" } span.hint { @if s.high { "highest" } @else { "lowest" } " " (column.label) " first" } }
            div.scroll { table.trials.all[all] {
                thead { tr {
                    th.l { "run" }
                    @for setting in &axes { th { (setting.key) } }
                    th { (column.label) }
                } }
                tbody {
                    @for i in &listed {
                        @let trial = &s.trials[*i];
                        tr data-i=(i) {
                            td.l { a.who href=(format!("/r/{}", trial.run.id)) { i.sw.(class(colours.get(trial.run.variant.as_str()).copied().flatten())) {} (named(trial)) } }
                            @for setting in &axes { td { (setting.words(*i)) } }
                            td { b { (num(trial.value)) } }
                        }
                    }
                }
            } }
            @if kept > LISTED && !all {
                div.more.flat { a href=(link(&[("runs", Some("1"))])) { "all " (num(kept as f64)) } }
            }
        }
    }
}

/// The colour that says how good a result is, as a legend.
fn ramp(s: &Search) -> Markup {
    html! {
        div.legend {
            span.ramp { "worst" @for step in 0..STEPS { i.sw.(format!("q{step}")) {} } "best" }
            span { "by rank: " @if s.high { "highest" } @else { "lowest" } " is best" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_correlation_reads_order_not_size() {
        // Rising together, however unevenly: 1. Falling: −1.
        let xs = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(
            rank_correlation(&xs, &[1.0, 10.0, 11.0, 500.0, 1e9]),
            Some(1.0)
        );
        assert_eq!(
            rank_correlation(&xs, &[5.0, 4.0, 3.0, 2.0, 1.0]),
            Some(-1.0)
        );
        // Worked by hand: ranks 1 2 3 4 5 against 2 1 4 3 5, d² = 1+1+1+1+0, 1 − 6·4/120.
        let rho = rank_correlation(&xs, &[20.0, 10.0, 40.0, 30.0, 50.0]).unwrap();
        assert!((rho - 0.8).abs() < 1e-12);
        // Ties share their mean rank: x ranks 1.5 1.5 3 4, y ranks 1 2 3 4.
        let rho = rank_correlation(&[1.0, 1.0, 2.0, 3.0], &[1.0, 2.0, 3.0, 4.0]).unwrap();
        assert!((rho - 4.5 / (4.5f64 * 5.0).sqrt()).abs() < 1e-12);
        // Too few to say, or nothing that varies.
        assert_eq!(rank_correlation(&[1.0, 2.0], &[1.0, 2.0]), None);
        assert_eq!(rank_correlation(&[1.0, 1.0, 1.0], &[1.0, 2.0, 3.0]), None);
    }

    #[test]
    fn a_scale_places_numbers_and_names() {
        assert_eq!(Scale::Linear(0.0, 10.0).place(2.5), 0.25);
        let log = Scale::Log(0.001, 0.1);
        assert!((log.place(0.01) - 0.5).abs() < 1e-12);
        assert_eq!(
            log.marks(3)
                .iter()
                .map(|m| m.1.as_str())
                .collect::<Vec<_>>(),
            ["0.001", "0.01", "0.1"]
        );
        let names = Scale::Names(vec!["adam".into(), "sgd".into()]);
        assert_eq!((names.place(0.0), names.place(1.0)), (0.25, 0.75));
        assert_eq!(names.ends(), (-0.5, 1.5));
    }

    #[test]
    fn kept_ranges_are_read_and_written_the_same() {
        let keep = kept(Some("lr~0.01~0.001|model.width~64~256|bad|x~a~b|=~0~1"));
        assert_eq!(
            keep,
            vec![
                ("lr".to_string(), 0.001, 0.01),
                ("model.width".to_string(), 64.0, 256.0),
                ("=".to_string(), 0.0, 1.0)
            ]
        );
        assert_eq!(
            written(&keep).as_deref(),
            Some("lr~0.001~0.01|model.width~64~256|=~0~1")
        );
        assert_eq!(written(&[]), None);
    }
}
