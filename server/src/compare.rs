//! Compare: up to six runs side by side, to find why they differ. Settings that differ, numbers,
//! curves on one chart, and pictures that share a file name. It gives no verdict.

use crate::chart::{self, Line};
use crate::files::FileRow;
use crate::model;
use crate::stats::{decimals, fixed};
use crate::view::swatch;
use maud::{html, Markup};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The most runs one comparison holds.
pub const MOST: usize = 6;
/// More curves than this, and the links give way to a drop-down.
const LINKS: usize = 12;

/// The run ids an address names. `runs=a,b` and `runs=a&runs=b` both work. In order, each once.
pub fn ids(pairs: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, value) in pairs.iter().filter(|(name, _)| name == "runs") {
        for id in value.split(',').map(str::trim).filter(|id| !id.is_empty()) {
            if !out.iter().any(|have| have == id) {
                out.push(id.to_string());
            }
        }
    }
    out
}

/// One run of the comparison: what the run screen knows, with its points and its files.
pub struct Run {
    pub json: Value,
    pub points: crate::read::Points,
    pub files: Vec<FileRow>,
}

impl Run {
    fn id(&self) -> &str {
        self.json["id"].as_str().unwrap_or_default()
    }

    fn label(&self) -> String {
        let variant = self.json["variant"].as_str().unwrap_or("default");
        let repeat = model::words(Some(&self.json["repeat"]).filter(|r| !r.is_null()));
        if repeat.is_empty() {
            variant.to_string()
        } else {
            format!("{variant} · {repeat}")
        }
    }

    fn place(&self) -> String {
        let part = |key: &str| self.json[key].as_str().unwrap_or_default().to_string();
        format!("{}/{}", part("project"), part("experiment"))
    }
}

pub struct Rows {
    /// Settings and facts that are not the same in every run: the name, then a value per run.
    pub differ: Vec<(String, Vec<Option<String>>)>,
    /// How many settings every run shares.
    pub same: usize,
    /// Numbers, and the last value of each curve: the name, then a value per run.
    pub numbers: Vec<(String, Vec<Option<f64>>)>,
    /// Curve keys, those most runs have first.
    pub curves: Vec<String>,
    /// Pictures that two or more runs hold under one name: the name, then who holds it.
    pub pictures: Vec<(String, Vec<bool>)>,
}

pub fn rows(runs: &[Run]) -> Rows {
    let n = runs.len();
    // Facts first, then the settings by name.
    let mut differ = Vec::new();
    let facts: [(&str, Vec<Option<String>>); 2] = [
        (
            "commit",
            runs.iter()
                .map(|run| {
                    let commit = run.json["commit"].as_str()?;
                    let short = commit.get(..7).unwrap_or(commit);
                    Some(match run.json["dirty"].as_bool() {
                        Some(true) => format!("{short}, dirty"),
                        _ => short.to_string(),
                    })
                })
                .collect(),
        ),
        (
            "data",
            runs.iter()
                .map(|run| run.json["data"].as_str().map(str::to_string))
                .collect(),
        ),
    ];
    for (name, values) in facts {
        if values.iter().any(|value| *value != values[0]) {
            differ.push((name.to_string(), values));
        }
    }
    let mut settings: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
    for (at, run) in runs.iter().enumerate() {
        let mut flat = BTreeMap::new();
        if run.json["config"].is_object() {
            model::flatten("", &run.json["config"], &mut flat, 0);
        }
        for (key, value) in flat {
            settings.entry(key).or_insert_with(|| vec![None; n])[at] = Some(value);
        }
    }
    let mut same = 0;
    for (name, values) in settings {
        if values.iter().any(|value| *value != values[0]) {
            differ.push((name, values));
        } else {
            same += 1;
        }
    }

    let mut numbers: BTreeMap<String, Vec<Option<f64>>> = BTreeMap::new();
    let mut curves: BTreeMap<String, usize> = BTreeMap::new();
    for (at, run) in runs.iter().enumerate() {
        for (key, value) in run.json["numbers"].as_object().into_iter().flatten() {
            numbers.entry(key.clone()).or_insert_with(|| vec![None; n])[at] = value.as_f64();
        }
        for (key, curve) in run.json["curves"].as_object().into_iter().flatten() {
            numbers
                .entry(format!("{key}, last"))
                .or_insert_with(|| vec![None; n])[at] = curve["last"].as_f64();
            *curves.entry(key.clone()).or_default() += 1;
        }
    }
    let mut curves: Vec<(String, usize)> = curves.into_iter().collect();
    curves.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut pictures: BTreeMap<&str, Vec<bool>> = BTreeMap::new();
    for (at, run) in runs.iter().enumerate() {
        for file in run.files.iter().filter(|file| file.is_image()) {
            pictures.entry(&file.path).or_insert_with(|| vec![false; n])[at] = true;
        }
    }

    Rows {
        differ,
        same,
        numbers: numbers.into_iter().collect(),
        curves: curves.into_iter().map(|(key, _)| key).collect(),
        pictures: pictures
            .into_iter()
            .filter(|(_, held)| held.iter().filter(|h| **h).count() > 1)
            .map(|(name, held)| (name.to_string(), held))
            .collect(),
    }
}

/// The same comparison for an agent: the rows, and each run without its points.
pub fn answer(runs: &[Run], rows: &Rows, missing: &[String]) -> Value {
    json!({
        "runs": runs.iter().map(|run| json!({
            "id": run.id(), "project": run.json["project"], "experiment": run.json["experiment"],
            "variant": run.json["variant"], "repeat": run.json["repeat"], "status": run.json["status"],
        })).collect::<Vec<_>>(),
        "not_found": missing,
        "differ": rows.differ.iter().map(|(name, values)| json!({"name": name, "values": values})).collect::<Vec<_>>(),
        "same": rows.same,
        "numbers": rows.numbers.iter().map(|(name, values)| json!({"name": name, "values": values})).collect::<Vec<_>>(),
        "curves": rows.curves,
        "pictures": rows.pictures.iter().map(|(name, held)| json!({"name": name, "runs": held})).collect::<Vec<_>>(),
    })
}

/// The comparison's address: these runs, this curve, the charts drawn this way.
fn address(ids: &[&str], curve: Option<&str>, look: &chart::View) -> String {
    let runs = ids
        .iter()
        .map(|id| crate::page::encode(id))
        .collect::<Vec<_>>()
        .join(",");
    let mut address = format!("/compare?runs={runs}");
    if let Some(curve) = curve {
        address += &format!("&curve={}", crate::page::encode(curve));
    }
    let query = look.query();
    if !query.is_empty() {
        address += &format!("&{query}");
    }
    address
}

/// One run's curve along the x the screen runs on: its own, the time since the run started,
/// or the time of day. None when the run has no such curve, or sent it without times.
fn across<'a>(
    run: &'a Run,
    key: &str,
    on: chart::On,
) -> Option<(&'a crate::read::Curve, std::borrow::Cow<'a, [f64]>)> {
    use std::borrow::Cow;
    let curve = run.points.curves.get(key)?;
    let started = run.json["started"].as_f64().unwrap_or(0.0);
    let xs = match on {
        chart::On::Own => Cow::Borrowed(curve.xs.as_slice()),
        _ if curve.ts.is_empty() => return None,
        chart::On::Elapsed => Cow::Borrowed(curve.ts.as_slice()),
        chart::On::Clock => Cow::Owned(curve.ts.iter().map(|t| started + t).collect()),
    };
    Some((curve, xs))
}

/// The screen when the address names no run, or too many.
pub fn refused(words: &str) -> Markup {
    html! { main.cmp { div.title { div { h1 { "Compare" } } } p.refused { (words) "." } } }
}

/// `look`: what the address asks of the chart.
/// `offset`: how many seconds the reader's clock is ahead of UTC.
pub fn view(
    runs: &[Run],
    rows: &Rows,
    missing: &[String],
    curve: Option<&str>,
    look: &chart::View,
    offset: f64,
) -> Markup {
    let ids: Vec<&str> = runs.iter().map(Run::id).collect();
    let one_place = runs.iter().all(|run| run.place() == runs[0].place());
    let curve = curve
        .filter(|c| rows.curves.iter().any(|k| k == c))
        .or(rows.curves.first().map(String::as_str));
    let cell = |value: Option<&String>| value.map_or("–", String::as_str).to_string();
    html! {
        main.cmp {
            div.title {
                div {
                    h1 { "Compare" }
                    span.soft { (runs.len()) @if runs.len() == 1 { " run" } @else { " runs" } @if one_place { " of " a href=(format!("/p/{}", runs[0].place())) { (runs[0].place()) } } }
                }
                @if runs.len() < MOST {
                    form.add method="get" action="/compare" {
                        input type="hidden" name="runs" value=(ids.join(","));
                        @if let Some(curve) = curve { input type="hidden" name="curve" value=(curve); }
                        @for (name, value) in look.parts() { @if let Some(value) = value { input type="hidden" name=(name) value=(value); } }
                        input name="runs" placeholder="a run id" aria-label="Add a run by its id" required;
                        button.link { "Add" }
                    }
                }
            }
            @if !missing.is_empty() { p.refused { "Not found: " (missing.join(", ")) "." } }
            section.panel { div.scroll { table.cmpt {
                thead { tr {
                    th.l {}
                    @for (at, run) in runs.iter().enumerate() {
                        th {
                            a.who href=(format!("/r/{}", run.id())) { (swatch(Some(at))) (run.label()) }
                            span.sub {
                                @if !one_place { a href=(format!("/p/{}", run.place())) { (run.place()) } " · " }
                                span.red[matches!(run.json["status"].as_str(), Some("failed" | "silent"))] { (run.json["status"].as_str().unwrap_or("running")) }
                                @if runs.len() > 1 {
                                    @let others: Vec<&str> = ids.iter().copied().filter(|id| *id != run.id()).collect();
                                    " · " a href=(address(&others, curve, look)) title="Take this run out of the comparison" { "leave out" }
                                }
                            }
                        }
                    }
                } }
                tbody {
                    tr.sec { td.l colspan=(runs.len() + 1) { b { "Settings that differ" } span.soft { (rows.same) " the same" } } }
                    @for (name, values) in &rows.differ {
                        tr { td.l.soft title=(name) { (name) } @for value in values { td { (cell(value.as_ref())) } } }
                    }
                    @if rows.differ.is_empty() { tr { td.l.soft colspan=(runs.len() + 1) { "None." } } }
                    tr.sec { td.l colspan=(runs.len() + 1) { b { "Numbers" } } }
                    @for (name, values) in &rows.numbers {
                        @let places = values.iter().flatten().copied().map(decimals).max().unwrap_or(0);
                        tr { td.l.soft title=(name) { (name) } @for value in values { td { (value.map_or_else(|| "–".into(), |v| fixed(v, places))) } } }
                    }
                    @if rows.numbers.is_empty() { tr { td.l.soft colspan=(runs.len() + 1) { "Nothing sent yet." } } }
                }
            } } }
            @if let Some(key) = curve {
                @let timed = runs.iter().any(|run| run.points.curves.get(key).is_some_and(|c| !c.ts.is_empty()));
                @let on = if timed { look.on } else { chart::On::Own };
                // The x-axis of a curve has no name here: a zoom holds for the curve it was made on.
                @let by = on.by(None);
                @let drawn: Vec<(usize, &Run, &crate::read::Curve, std::borrow::Cow<[f64]>)> = runs.iter().enumerate()
                    .filter_map(|(at, run)| across(run, key, on).map(|(curve, xs)| (at, run, curve, xs))).collect();
                @let extent = drawn.iter().flat_map(|d| d.3.iter().copied()).filter(|x| x.is_finite())
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |a, x| (a.0.min(x), a.1.max(x)));
                @let range = look.zoom.as_ref().map(|z| (z.0, z.1)).or_else(|| look.range(by, extent.0.is_finite().then_some(extent)));
                @let logx = look.log_x();
                @let lines: Vec<Line> = drawn.iter().filter_map(|(at, run, curve, xs)| {
                    let kept = chart::Kept { xs, ys: &curve.ys, lo: &curve.lo, hi: &curve.hi, counts: &curve.counts };
                    let places = chart::place(kept, look.smooth, range, logx, chart::DRAWN);
                    let (class, dashed) = chart::class(Some(*at));
                    (!places.is_empty()).then(|| Line::of(run.label(), class, dashed, &places, look.smooth.on()))
                }).collect();
                @let (xs, ys) = chart::span(&lines, look.whole_y(key));
                @let here = |look: &chart::View| address(&ids, Some(key), look);
                section.panel {
                    header.wide {
                        h2 { (key) }
                        (chart::strip(look, "/compare", &[("runs", ids.join(",")), ("curve", key.to_string())], &here, chart::Strip {
                            ons: if timed { &chart::On::ALL } else { &[] },
                            own: "steps",
                            live: runs.iter().any(|run| run.json["status"] == "running"),
                            chart: Some(chart::switches(look, key, chart::spikes(&lines), &here)),
                            hint: false,
                        }))
                    }
                    @if rows.curves.len() > LINKS {
                        @let items: Vec<(String, String, bool)> = rows.curves.iter().map(|k| (k.to_string(), address(&ids, Some(k), &look.whole()), k == key)).collect();
                        div.more.flat { span { "curve" } (chart::menu("Curve", true, &items)) }
                    } @else if rows.curves.len() > 1 {
                        div.more.flat { span { "curve" } @for k in &rows.curves { a.on[k == key] href=(address(&ids, Some(k), &look.whole())) { (k) } } }
                    }
                    @if lines.is_empty() { p.small { "Nothing in this stretch." } } @else {
                        (chart::lines(key, &lines, range.unwrap_or(xs), ys, chart::Look { named: false, log: look.log(key), logx, on, offset, by, cells: &[] }))
                    }
                    div.foot {
                        div.legend { @for (at, run) in runs.iter().enumerate() { @if run.json["curves"][key].is_object() { span { (swatch(Some(at))) (run.label()) } } } }
                        span.by { @match on { chart::On::Own => {}, chart::On::Elapsed => { "time since each start" }, chart::On::Clock => { "time of day" } } }
                    }
                }
            }
            @let kinds: std::collections::BTreeSet<&String> = runs.iter().flat_map(|run| run.points.dists.keys()).collect();
            @if let Some(key) = look.of.as_ref().filter(|of| kinds.contains(of)).or(kinds.first().copied()) {
                @let here = |look: &chart::View| address(&ids, curve, look);
                @let with: Vec<(usize, &Run, &crate::read::Dist)> = runs.iter().enumerate().filter_map(|(at, run)| Some((at, run, run.points.dists.get(key)?))).collect();
                @let laid: Vec<(&'static str, &crate::read::Dist)> = with.iter().map(|(at, _, dist)| (chart::class(Some(*at)).0, *dist)).collect();
                @let items: Vec<(String, String, bool)> = kinds.iter().map(|k| (k.to_string(), here(&chart::View { of: Some(k.to_string()), at: None, ..look.clone() }), *k == key)).collect();
                section.panel {
                    header.wide {
                        h2 { (key) }
                        div.view {
                            @if items.len() > 1 { span.opts { span { "distribution" } (chart::menu("Distribution", true, &items)) } }
                            (chart::switch("log values", look.log(key), &here(&look.switched(key)), "The values on a log axis"))
                            (chart::switch("tails", look.whole_y(key), &here(&look.switched_all(key)), "Stretch the axis to every value, instead of all but the last hundredth"))
                            (chart::switch("log counts", look.logc, &here(&chart::View { logc: !look.logc, ..look.clone() }), "How much lies in each bin, on a log scale"))
                        }
                    }
                    @match crate::dist::overlay(key, &laid, look, &here) {
                        Some(drawn) => (drawn),
                        None => p.small { "Nothing to draw." },
                    }
                    div.foot {
                        div.legend { @for (at, run, _) in &with { span { (swatch(Some(*at))) (run.label()) } } }
                        span.by { "values across, the share in each bin up" }
                    }
                }
            }
            @if !rows.pictures.is_empty() {
                section.panel {
                    header { h2 { "Pictures" } span.hint { "the same file name in two or more runs" } }
                    @for (name, held) in &rows.pictures {
                        div.pics {
                            b { (name) }
                            // Only the runs that hold it, and never so few columns that a picture fills the screen.
                            div style=(format!("grid-template-columns:repeat({},minmax(0,1fr))", held.iter().filter(|h| **h).count().max(3))) {
                                @for (at, run) in runs.iter().enumerate().filter(|(at, _)| held[*at]) {
                                    @let href = format!("/files/r/{}/{}", run.id(), crate::page::encode(name));
                                    a href=(href) title=(run.label()) { img loading="lazy" src=(href) alt=(format!("{name} of {}", run.label())); span { (swatch(Some(at))) (run.label()) } }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, config: Value, numbers: Value, pictures: &[&str]) -> Run {
        Run {
            json: json!({"id": id, "project": "p", "experiment": "e", "variant": id, "commit": "abcdef0123", "dirty": id == "b",
                "config": config, "numbers": numbers, "curves": {"loss": {"last": 0.5}}}),
            points: crate::read::Points {
                curves: [(
                    "loss".to_string(),
                    crate::read::Curve {
                        xs: vec![0.0, 1.0],
                        ys: vec![1.0, 0.5],
                        ..Default::default()
                    },
                )]
                .into(),
                ..Default::default()
            },
            files: pictures
                .iter()
                .map(|path| FileRow {
                    id: 0,
                    path: (*path).to_string(),
                    bytes: 1,
                    kind: "image/png".into(),
                    by_run: true,
                })
                .collect(),
        }
    }

    #[test]
    fn ids_come_in_order_and_once() {
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
                .collect()
        };
        assert_eq!(
            ids(&pairs(&[
                ("runs", "b,a"),
                ("curve", "loss"),
                ("runs", "a"),
                ("runs", " c ,")
            ])),
            ["b", "a", "c"]
        );
        assert!(ids(&pairs(&[("curve", "loss")])).is_empty());
    }

    #[test]
    fn only_what_differs_is_listed() {
        let runs = [
            run(
                "a",
                json!({"lr": 0.1, "model": {"depth": 4}, "seed": 1}),
                json!({"mistakes": 200.0}),
                &["fig.png", "only-a.png"],
            ),
            run(
                "b",
                json!({"lr": 0.1, "model": {"depth": 8}}),
                json!({"mistakes": 180.5, "time": 3.0}),
                &["fig.png"],
            ),
        ];
        let rows = rows(&runs);
        let names: Vec<&str> = rows.differ.iter().map(|(name, _)| name.as_str()).collect();
        // The commit is the same but one tree was dirty; depth differs; seed is missing in one.
        assert_eq!(names, ["commit", "model.depth", "seed"]);
        assert_eq!(
            rows.differ[0].1,
            [
                Some("abcdef0".to_string()),
                Some("abcdef0, dirty".to_string())
            ]
        );
        assert_eq!(rows.differ[2].1, [Some("1".to_string()), None]);
        assert_eq!(rows.same, 1);
        let numbers: Vec<&str> = rows.numbers.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(numbers, ["loss, last", "mistakes", "time"]);
        assert_eq!(rows.numbers[2].1, [None, Some(3.0)]);
        assert_eq!(rows.curves, ["loss"]);
        assert_eq!(rows.pictures, [("fig.png".to_string(), vec![true, true])]);
        let html = view(
            &runs,
            &rows,
            &["zz".to_string()],
            None,
            &chart::View::default(),
            0.0,
        )
        .into_string();
        assert!(html.contains("Not found: zz.") && html.contains("/compare?runs=b&amp;curve=loss"));
        assert!(html.contains("src=\"/files/r/a/fig.png\"") && !html.contains("only-a.png"));
    }
}
