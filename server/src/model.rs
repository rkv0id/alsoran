//! What a screen shows, worked out from what runs sent when the screen is asked for.
//! Nothing here is stored, and nothing here judges: it counts, averages, subtracts and sorts.

use crate::db::{Db, Q};
use crate::lines::Error;
use crate::stats::{natural, stat, Stat};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The most x positions a chart line has.
const BUCKETS: usize = 200;
/// Variants drawn in colour. The rest are grey.
pub const COLOURS: usize = 8;

/// What the address asks for.
#[derive(Debug, Default, Deserialize)]
pub struct Ask {
    /// A column: "variant", "n", "time" or a metric.
    pub sort: Option<String>,
    /// "down" for largest first.
    pub dir: Option<String>,
    pub curve: Option<String>,
    /// A key of the repeat, such as "seed".
    pub split: Option<String>,
    /// Anything: show the run list open.
    pub runs: Option<String>,
    /// How the chart is drawn: see `chart::View`.
    pub log: Option<String>,
    pub logx: Option<String>,
    pub all: Option<String>,
    pub read: Option<String>,
    pub smooth: Option<String>,
    pub strength: Option<String>,
    pub on: Option<String>,
    pub x: Option<String>,
    pub by: Option<String>,
    pub latest: Option<String>,
    pub dist: Option<String>,
    pub at: Option<String>,
    pub logc: Option<String>,
    pub of: Option<String>,
    /// "search": the experiment as a search over its settings.
    pub view: Option<String>,
    /// In the search view: "high" when the highest result is the best, the two settings of
    /// the pair, and the ranges kept.
    pub best: Option<String>,
    pub pair: Option<String>,
    pub keep: Option<String>,
}

impl Ask {
    /// What the address asks of the charts.
    pub fn view(&self) -> crate::chart::View {
        crate::chart::View::read(&|part| {
            match part {
                "log" => &self.log,
                "logx" => &self.logx,
                "all" => &self.all,
                "read" => &self.read,
                "smooth" => &self.smooth,
                "strength" => &self.strength,
                "on" => &self.on,
                "x" => &self.x,
                "by" => &self.by,
                "latest" => &self.latest,
                "dist" => &self.dist,
                "at" => &self.at,
                "logc" => &self.logc,
                "of" => &self.of,
                _ => &None,
            }
            .clone()
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Column {
    pub id: String,
    pub label: String,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Diff {
    pub value: f64,
    pub percent: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Variant {
    pub name: String,
    /// Its place among the coloured variants, if it has one.
    pub colour: Option<usize>,
    /// Runs that enter the means, of the repeats this variant has.
    pub counted: usize,
    pub slots: usize,
    /// Mean duration of the counted runs.
    pub seconds: Option<f64>,
    pub baseline: bool,
    /// One per column.
    pub cells: Vec<Option<Stat>>,
    /// Mean minus the baseline's, when a baseline is set.
    pub diffs: Vec<Option<Diff>>,
    /// One per split value, for the sorted metric.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub split: Vec<Option<Stat>>,
}

#[derive(Debug, Serialize)]
pub struct RunRow {
    pub id: String,
    pub variant: String,
    pub repeat: Option<Value>,
    /// The repeat as words: "seed 7".
    pub label: String,
    pub status: String,
    /// finished, replaced, aside, failed, silent or running.
    pub mark: &'static str,
    pub started: Option<f64>,
    pub when: Option<String>,
    pub seconds: Option<f64>,
    /// The run's own value in each column.
    pub values: Vec<Option<f64>>,
    /// Its settings that differ from another run's, flat: "model.width" = 128.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, Value>,
}

#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub runs: usize,
    pub counted: usize,
    pub running: usize,
    /// Failed and silent runs that no later run has replaced.
    pub failed: usize,
    pub silent: usize,
    pub replaced: usize,
    pub aside: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Differs {
    pub between: Vec<String>,
    pub inside: Vec<String>,
    pub same: usize,
    pub commits: Vec<String>,
    pub dirty: usize,
    pub data: Vec<String>,
    pub hosts: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct CurveKey {
    pub key: String,
    pub unit: Option<String>,
    pub x_label: Option<String>,
    /// The chart it is drawn in, with every other curve that names the same one.
    pub chart: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Series {
    pub variant: String,
    pub colour: Option<usize>,
    pub runs: usize,
    /// x, mean, spread.
    pub points: Vec<(f64, f64, Option<f64>)>,
    /// Runs still running, one line each.
    pub live: Vec<Vec<(f64, f64)>>,
}

#[derive(Debug, Serialize)]
pub struct Chart {
    pub key: String,
    pub unit: Option<String>,
    pub x_label: Option<String>,
    pub x: (f64, f64),
    pub y: (f64, f64),
    pub series: Vec<Series>,
    /// Some run has its points' times: the chart can run along time.
    pub timed: bool,
}

#[derive(Debug, Serialize)]
pub struct Split {
    pub key: String,
    pub values: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Experiment {
    pub project: String,
    pub name: String,
    pub title: Option<String>,
    pub note: Option<String>,
    pub conclusion: Option<String>,
    pub baseline: Option<String>,
    /// The page, as the markdown that was written.
    pub page: Option<String>,
    pub sort: String,
    pub down: bool,
    /// The column the table is read by: the sorted metric, or the first one.
    pub focus: Option<usize>,
    pub columns: Vec<Column>,
    pub variants: Vec<Variant>,
    pub counts: Counts,
    pub repeat_keys: Vec<String>,
    pub split: Option<Split>,
    pub differs: Differs,
    pub curves: Vec<CurveKey>,
    pub chart: Option<Chart>,
    pub runs: Vec<RunRow>,
}

struct Raw {
    id: String,
    variant: String,
    repeat: Option<Value>,
    status: String,
    started: Option<f64>,
    ended: Option<f64>,
    when: Option<String>,
    config: Option<Value>,
    commit: Option<String>,
    dirty: Option<bool>,
    data: Option<String>,
    host: Option<String>,
    aside: bool,
}

struct Meta {
    key: String,
    kind: String,
    unit: Option<String>,
    x_label: Option<String>,
    summary: String,
    read_at: Option<Vec<f64>>,
    chart: Option<String>,
}

/// What is kept of one curve of one run: where each place is, its mean, its time since the
/// run started, and how many points it stands for.
#[derive(Default)]
struct Loaded {
    xs: Vec<f64>,
    ys: Vec<f64>,
    ts: Vec<f64>,
    ws: Vec<f64>,
    /// False once a place came without its time.
    untimed: bool,
}

type Points = HashMap<(usize, String), Loaded>;

/// One run's places along a chart's x: where, the value, and how many points stand there.
type Along = Vec<(f64, f64, f64)>;

pub async fn experiment(
    db: &Db,
    zone: &str,
    project: &str,
    name: &str,
    ask: &Ask,
) -> Result<Option<Experiment>, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);
    let Some(row) = q
        .query_opt(
            "select e.id, e.title, e.note, e.conclusion, e.baseline, e.page \
             from experiment e join project p on p.id = e.project \
             where p.name = $1 and e.name = $2 and e.deleted is null and p.deleted is null",
            &[&project, &name],
        )
        .await?
    else {
        return Ok(None);
    };
    let id: i64 = row.get(0);

    let metrics: Vec<Meta> = q
        .query(
            "select key, kind, unit, x_label, summary, read_at, chart from metric \
             where experiment = $1 order by seq, key",
            &[&id],
        )
        .await?
        .iter()
        .map(|m| Meta {
            key: m.get(0),
            kind: m.get(1),
            unit: m.get(2),
            x_label: m.get(3),
            summary: m.get(4),
            read_at: m.get(5),
            chart: m.get(6),
        })
        .collect();

    let raws: Vec<Raw> = q
        .query(
            concat!(
                "select r.id, r.variant, r.repeat, ",
                status_sql!(),
                ", extract(epoch from r.started)::float8, extract(epoch from r.ended)::float8, \
                 to_char(r.started at time zone $2, 'FMDD Mon, HH24:MI'), r.config, r.commit_id, \
                 r.dirty, r.data_version, r.host, r.set_aside \
                 from run r where r.experiment = $1 and r.deleted is null order by r.started, r.id"
            ),
            &[&id, &zone],
        )
        .await?
        .iter()
        .map(|r| Raw {
            id: r.get(0),
            variant: r.get(1),
            repeat: r.get(2),
            status: r.get(3),
            started: r.get(4),
            ended: r.get(5),
            when: r.get(6),
            config: r.get(7),
            commit: r.get(8),
            dirty: r.get(9),
            data: r.get(10),
            host: r.get(11),
            aside: r.get(12),
        })
        .collect();
    let index: HashMap<&str, usize> = raws
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i))
        .collect();

    let mut numbers: HashMap<(usize, String), f64> = HashMap::new();
    for n in q
        .query(
            "select n.run, n.key, n.value from number n join run r on r.id = n.run \
             where r.experiment = $1 and r.deleted is null",
            &[&id],
        )
        .await?
    {
        if let Some(run) = index.get(n.get::<_, &str>(0)) {
            numbers.insert((*run, n.get(1)), n.get(2));
        }
    }
    let mut summaries: HashMap<(usize, String), [Option<f64>; 3]> = HashMap::new();
    for c in q
        .query(
            "select c.run, c.key, c.vlast, c.vmin, c.vmax from curve c join run r on r.id = c.run \
             where r.experiment = $1 and r.deleted is null",
            &[&id],
        )
        .await?
    {
        if let Some(run) = index.get(c.get::<_, &str>(0)) {
            summaries.insert((*run, c.get(1)), [c.get(2), c.get(3), c.get(4)]);
        }
    }

    // The table's columns, in the order the metrics first appeared.
    let mut columns = Vec::new();
    let mut curves = Vec::new();
    for m in &metrics {
        match m.kind.as_str() {
            "number" => columns.push(Column {
                id: m.key.clone(),
                label: m.key.clone(),
                unit: m.unit.clone(),
            }),
            "curve" => {
                columns.push(Column {
                    id: m.key.clone(),
                    label: format!("{}, {}", m.key, m.summary),
                    unit: m.unit.clone(),
                });
                for x in m.read_at.iter().flatten() {
                    columns.push(Column {
                        id: format!("{}@{x}", m.key),
                        label: format!("{} @{}", m.key, crate::stats::num(*x)),
                        unit: m.unit.clone(),
                    });
                }
                curves.push(CurveKey {
                    key: m.key.clone(),
                    unit: m.unit.clone(),
                    x_label: m.x_label.clone(),
                    chart: m.chart.clone(),
                });
            }
            _ => {}
        }
    }
    let sort = ask
        .sort
        .clone()
        .filter(|s| matches!(s.as_str(), "n" | "time") || columns.iter().any(|c| c.id == *s));
    let sort = sort.unwrap_or_else(|| "variant".into());
    let down = ask.dir.as_deref() == Some("down");
    let focus = columns
        .iter()
        .position(|c| c.id == sort)
        .or((!columns.is_empty()).then_some(0));

    // The chart's curve: the one asked for, else the sorted metric's, else the first.
    let focus_key = focus.map(|f| columns[f].id.split('@').next().unwrap_or("").to_string());
    let charted = [ask.curve.clone(), focus_key]
        .into_iter()
        .flatten()
        .find(|key| curves.iter().any(|c| c.key == *key))
        .or_else(|| curves.first().map(|c| c.key.clone()));
    let mut wanted: Vec<String> = metrics
        .iter()
        .filter(|m| m.kind == "curve" && m.read_at.as_ref().is_some_and(|at| !at.is_empty()))
        .map(|m| m.key.clone())
        .collect();
    wanted.extend(charted.clone());
    let mut points: Points = HashMap::new();
    if !wanted.is_empty() {
        for c in q
            .query(
                "select c.run, c.key, c.xs, c.ys, c.ts, coalesce(c.every, k.stride), k.timed \
                 from chunk c join curve k on k.run = c.run and k.key = c.key \
                 join run r on r.id = c.run \
                 where r.experiment = $1 and r.deleted is null and c.key = any($2) \
                 order by c.run, c.key, c.no",
                &[&id, &wanted],
            )
            .await?
        {
            if let Some(run) = index.get(c.get::<_, &str>(0)) {
                let entry = points.entry((*run, c.get(1))).or_default();
                let xs: Vec<f64> = c.get(2);
                let ts: Option<Vec<f32>> = c.get(4);
                match ts.filter(|ts| c.get::<_, bool>(6) && ts.len() == xs.len()) {
                    Some(ts) => entry.ts.extend(ts.into_iter().map(f64::from)),
                    None => entry.untimed = true,
                }
                entry
                    .ws
                    .extend(std::iter::repeat_n(f64::from(c.get::<_, i32>(5)), xs.len()));
                entry.xs.extend(xs);
                entry.ys.extend(c.get::<_, Vec<f64>>(3));
            }
        }
        // The stretch of a long curve that is not full yet closes it.
        for k in q
            .query(
                "select k.run, k.key, k.pn, k.px, k.py, k.pt from curve k join run r on r.id = k.run \
                 where r.experiment = $1 and r.deleted is null and k.key = any($2) and k.pn > 0",
                &[&id, &wanted],
            )
            .await?
        {
            if let Some(run) = index.get(k.get::<_, &str>(0)) {
                let entry = points.entry((*run, k.get(1))).or_default();
                let n = f64::from(k.get::<_, i32>(2));
                entry.xs.push(k.get::<_, f64>(3) / n);
                entry.ys.push(k.get::<_, f64>(4) / n);
                entry.ts.push(k.get::<_, f64>(5) / n);
                entry.ws.push(n);
            }
        }
    }
    drop(guard);

    // Each run's own value in each column.
    let value = |run: usize, column: &Column| -> Option<f64> {
        let (key, at) = match column.id.split_once('@') {
            Some((key, at)) if metrics.iter().any(|m| m.key == key && m.kind == "curve") => {
                (key, at.parse::<f64>().ok())
            }
            _ => (column.id.as_str(), None),
        };
        let meta = metrics.iter().find(|m| m.key == key)?;
        match (meta.kind.as_str(), at) {
            ("number", _) => numbers.get(&(run, key.to_string())).copied(),
            (_, Some(at)) => {
                let Loaded { xs, ys, .. } = points.get(&(run, key.to_string()))?;
                // The last point at or before the read position; none if the run never got there.
                let reached = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max) >= at;
                let best = xs
                    .iter()
                    .zip(ys)
                    .filter(|(x, _)| **x <= at)
                    .max_by(|a, b| a.0.total_cmp(b.0));
                best.filter(|_| reached).map(|(_, y)| *y)
            }
            _ => {
                let [last, min, max] = *summaries.get(&(run, key.to_string()))?;
                match meta.summary.as_str() {
                    "min" => min,
                    "max" => max,
                    _ => last,
                }
            }
        }
    };

    // What counts: finished, not set aside, and the latest of its variant and repeat.
    let mut latest: HashMap<(&str, String), usize> = HashMap::new();
    for (i, r) in raws.iter().enumerate() {
        if r.status != "finished" || r.aside {
            continue;
        }
        if let Some(repeat) = &r.repeat {
            let slot = latest
                .entry((r.variant.as_str(), repeat.to_string()))
                .or_insert(i);
            if raws[i].ended.or(raws[i].started) >= raws[*slot].ended.or(raws[*slot].started) {
                *slot = i;
            }
        }
    }
    let counts_of = |i: usize| -> bool {
        let r = &raws[i];
        r.status == "finished"
            && !r.aside
            && r.repeat.as_ref().is_none_or(|repeat| {
                latest.get(&(r.variant.as_str(), repeat.to_string())) == Some(&i)
            })
    };
    let replaced_by_a_rerun = |i: usize| -> bool {
        let r = &raws[i];
        r.repeat.as_ref().is_some_and(|repeat| {
            latest
                .get(&(r.variant.as_str(), repeat.to_string()))
                .is_some_and(|l| *l != i && raws[*l].started >= r.started)
        })
    };

    let mut counts = Counts {
        runs: raws.len(),
        ..Counts::default()
    };
    let mut runs = Vec::with_capacity(raws.len());
    for (i, r) in raws.iter().enumerate() {
        let mark = match (r.aside, r.status.as_str(), counts_of(i)) {
            (true, _, _) => "aside",
            (_, "finished", true) => "finished",
            (_, "finished", false) => "replaced",
            (_, "failed", _) => "failed",
            (_, "silent", _) => "silent",
            _ => "running",
        };
        match mark {
            "aside" => counts.aside += 1,
            "finished" => counts.counted += 1,
            "replaced" => counts.replaced += 1,
            "running" => counts.running += 1,
            "failed" if !replaced_by_a_rerun(i) => counts.failed += 1,
            "silent" if !replaced_by_a_rerun(i) => counts.silent += 1,
            _ => {}
        }
        runs.push(RunRow {
            id: r.id.clone(),
            variant: r.variant.clone(),
            repeat: r.repeat.clone(),
            label: words(r.repeat.as_ref()),
            status: r.status.clone(),
            mark,
            started: r.started,
            when: r.when.clone(),
            seconds: r.started.zip(r.ended).map(|(s, e)| e - s),
            values: columns.iter().map(|c| value(i, c)).collect(),
            settings: BTreeMap::new(),
        });
    }

    let mut repeat_keys = BTreeSet::new();
    for r in &raws {
        if let Some(Value::Object(map)) = &r.repeat {
            repeat_keys.extend(map.keys().cloned());
        }
    }
    let split_key = ask.split.clone().filter(|key| repeat_keys.contains(key));
    let part = |i: usize, key: &str| raws[i].repeat.as_ref().and_then(|r| r.get(key)).map(plain);
    let split = split_key.map(|key| {
        let mut values: Vec<String> = (0..raws.len()).filter_map(|i| part(i, &key)).collect();
        values.sort_by(|a, b| natural(a, b));
        values.dedup();
        Split { key, values }
    });

    // One row per variant.
    let mut names: Vec<&str> = raws.iter().map(|r| r.variant.as_str()).collect();
    names.sort_by(|a, b| natural(a, b));
    names.dedup();
    let mut variants: Vec<Variant> = names
        .iter()
        .map(|name| {
            let own: Vec<usize> = (0..raws.len())
                .filter(|i| raws[*i].variant == *name)
                .collect();
            let counted: Vec<usize> = own.iter().copied().filter(|i| counts_of(*i)).collect();
            let mut slots = BTreeSet::new();
            let mut loose = 0;
            for i in own.iter().filter(|i| !raws[**i].aside) {
                match &raws[*i].repeat {
                    Some(repeat) => {
                        slots.insert(repeat.to_string());
                    }
                    None => loose += 1,
                }
            }
            let mean = |column: &Column, of: &[usize]| {
                stat(
                    &of.iter()
                        .filter_map(|i| value(*i, column))
                        .collect::<Vec<_>>(),
                )
            };
            let seconds: Vec<f64> = counted
                .iter()
                .filter_map(|i| raws[*i].started.zip(raws[*i].ended))
                .map(|(s, e)| e - s)
                .collect();
            Variant {
                name: (*name).to_string(),
                colour: None,
                counted: counted.len(),
                slots: slots.len() + loose,
                seconds: stat(&seconds).map(|s| s.mean),
                baseline: row.get::<_, Option<&str>>(4) == Some(*name),
                cells: columns.iter().map(|c| mean(c, &counted)).collect(),
                diffs: Vec::new(),
                split: match (&split, focus) {
                    (Some(split), Some(f)) => split
                        .values
                        .iter()
                        .map(|v| {
                            let with: Vec<usize> = counted
                                .iter()
                                .copied()
                                .filter(|i| part(*i, &split.key).as_ref() == Some(v))
                                .collect();
                            mean(&columns[f], &with)
                        })
                        .collect(),
                    _ => Vec::new(),
                },
            }
        })
        .collect();

    let base: Option<Vec<Option<Stat>>> = variants
        .iter()
        .find(|v| v.baseline)
        .map(|v| v.cells.clone());
    for v in &mut variants {
        v.diffs = match &base {
            Some(base) => v
                .cells
                .iter()
                .zip(base)
                .map(|(cell, base)| {
                    let (cell, base) = (cell.as_ref()?, base.as_ref()?);
                    let value = cell.mean - base.mean;
                    Some(Diff {
                        value,
                        percent: (base.mean != 0.0).then(|| value / base.mean.abs() * 100.0),
                    })
                })
                .collect(),
            None => Vec::new(),
        };
    }

    // Few variants keep their colour whatever the sort. Many: the first eight rows as sorted.
    let few = variants.len() <= COLOURS;
    if few {
        for (i, v) in variants.iter_mut().enumerate() {
            v.colour = Some(i);
        }
    }
    let by = |v: &Variant| -> Option<f64> {
        match sort.as_str() {
            "variant" => None,
            "n" => Some(v.counted as f64),
            "time" => v.seconds,
            _ => focus.and_then(|f| v.cells[f].as_ref()).map(|s| s.mean),
        }
    };
    variants.sort_by(|a, b| {
        let order = match (by(a), by(b)) {
            (Some(x), Some(y)) if down => y.total_cmp(&x),
            (Some(x), Some(y)) => x.total_cmp(&y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        order.then_with(|| match (sort.as_str(), down) {
            ("variant", true) => natural(&b.name, &a.name),
            _ => natural(&a.name, &b.name),
        })
    });
    if !few {
        for (i, v) in variants.iter_mut().take(COLOURS).enumerate() {
            v.colour = Some(i);
        }
    }

    let chart = charted.and_then(|key| {
        let meta = curves.iter().find(|c| c.key == key)?;
        chart(
            &key,
            meta,
            &variants,
            &raws,
            &points,
            &counts_of,
            &ask.view(),
        )
    });

    // Each run's settings that differ somewhere, as they were sent. What tells repeats
    // apart is not a setting.
    let differs = differs(&raws);
    let varying: BTreeSet<&String> = differs
        .between
        .iter()
        .chain(&differs.inside)
        .filter(|key| !repeat_keys.contains(*key))
        .collect();
    if !varying.is_empty() {
        for (run, raw) in runs.iter_mut().zip(&raws) {
            if let Some(config) = &raw.config {
                crate::search::leaves("", config, &mut run.settings, 0);
                run.settings.retain(|key, _| varying.contains(key));
            }
        }
    }

    Ok(Some(Experiment {
        project: project.to_string(),
        name: name.to_string(),
        title: row.get(1),
        note: row.get(2),
        conclusion: row.get(3),
        baseline: row.get(4),
        page: row.get(5),
        sort,
        down,
        focus,
        differs,
        columns,
        variants,
        counts,
        repeat_keys: repeat_keys.into_iter().collect(),
        split,
        curves,
        chart,
        runs,
    }))
}

/// Cuts x into buckets that lie evenly along the axis as it is shown, linear or log. Per
/// variant, the line is the mean over its runs and the band their spread.
fn chart(
    key: &str,
    meta: &CurveKey,
    variants: &[Variant],
    raws: &[Raw],
    points: &Points,
    counts_of: &dyn Fn(usize) -> bool,
    look: &crate::chart::View,
) -> Option<Chart> {
    use crate::chart::{along, On};
    // The experiment's chart runs along the metric's own x or along time since each run
    // started. The time of day would set runs apart that are meant to be read together.
    let on = if look.on == On::Elapsed {
        On::Elapsed
    } else {
        On::Own
    };
    let by = on.by(meta.x_label.as_deref());
    let log = look.log_x();
    let shown = |i: usize| counts_of(i) || (raws[i].status == "running" && !raws[i].aside);
    // One run's places along the axis: where, the value, and how many points stand there.
    let places = |run: usize| -> Along {
        let Some(loaded) = points.get(&(run, key.to_string())) else {
            return Vec::new();
        };
        let across = match on {
            On::Own => &loaded.xs,
            _ if loaded.untimed => return Vec::new(),
            _ => &loaded.ts,
        };
        across
            .iter()
            .zip(&loaded.ys)
            .zip(&loaded.ws)
            .map(|((x, y), w)| (*x, *y, *w))
            .filter(|(x, y, _)| x.is_finite() && y.is_finite())
            .collect()
    };
    let all: Vec<(usize, Along)> = (0..raws.len())
        .filter(|i| shown(*i))
        .map(|i| (i, places(i)))
        .collect();
    let extent = |range: Option<(f64, f64)>| {
        all.iter()
            .flat_map(|(_, places)| places.iter().map(|p| p.0))
            .filter(|x| range.is_none_or(|(from, to)| *x >= from && *x <= to))
            .filter(|x| !log || *x > 0.0)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, x| {
                (a.0.min(x), a.1.max(x))
            })
    };
    let whole = extent(None);
    let zoom = look.range(by, whole.0.is_finite().then_some(whole));
    let inside = |x: f64| zoom.is_none_or(|(from, to)| x >= from && x <= to);
    // Zoomed, the plot spans the stretch asked for, and the buckets divide that stretch.
    let (low, high) = extent(zoom);
    if !low.is_finite() {
        return None;
    }
    let strip = log
        && all
            .iter()
            .any(|(_, places)| places.iter().any(|p| p.0 <= 0.0 && inside(p.0)));
    // Per run: the mean x and y of its points in each bucket.
    let buckets = |run: usize| -> Vec<Option<(f64, f64)>> {
        let mut sums = vec![(0.0, 0.0, 0.0); BUCKETS];
        let own = all
            .iter()
            .find(|(i, _)| *i == run)
            .map(|(_, places)| places);
        for (x, y, w) in own.into_iter().flatten().filter(|p| inside(p.0)) {
            let at = (along(*x, low, high, log, strip) * BUCKETS as f64) as usize;
            let sum = &mut sums[at.min(BUCKETS - 1)];
            *sum = (sum.0 + x * w, sum.1 + y * w, sum.2 + w);
        }
        sums.into_iter()
            .map(|(x, y, w)| (w > 0.0).then(|| (x / w, y / w)))
            .collect()
    };
    let (mut bottom, mut top) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut series = Vec::new();
    for v in variants {
        let own = |want_live: bool| {
            (0..raws.len())
                .filter(move |i| {
                    raws[*i].variant == v.name && shown(*i) && counts_of(*i) != want_live
                })
                .map(&buckets)
                .collect::<Vec<_>>()
        };
        let counted = own(false);
        let mut line = Vec::new();
        for b in 0..BUCKETS {
            let here: Vec<(f64, f64)> = counted.iter().filter_map(|run| run[b]).collect();
            if let Some(y) = stat(&here.iter().map(|p| p.1).collect::<Vec<_>>()) {
                let x = here.iter().map(|p| p.0).sum::<f64>() / here.len() as f64;
                let spread = y.sd.unwrap_or(0.0);
                bottom = bottom.min(y.mean - spread);
                top = top.max(y.mean + spread);
                line.push((x, y.mean, y.sd));
            }
        }
        let live: Vec<Vec<(f64, f64)>> = own(true)
            .into_iter()
            .map(|run| run.into_iter().flatten().collect())
            .collect();
        for (_, y) in live.iter().flatten() {
            bottom = bottom.min(*y);
            top = top.max(*y);
        }
        if !line.is_empty() || live.iter().any(|l| !l.is_empty()) {
            series.push(Series {
                variant: v.name.clone(),
                colour: v.colour,
                runs: counted.len(),
                points: line,
                live,
            });
        }
    }
    bottom.is_finite().then(|| Chart {
        key: key.to_string(),
        unit: meta.unit.clone(),
        x_label: meta.x_label.clone(),
        x: zoom.unwrap_or((low, high)),
        y: (bottom, top),
        series,
        timed: all.iter().any(|(i, _)| {
            points
                .get(&(*i, key.to_string()))
                .is_some_and(|l| !l.untimed && !l.ts.is_empty())
        }),
    })
}

/// The settings and provenance fields that take more than one value over the runs.
fn differs(raws: &[Raw]) -> Differs {
    let settings: Vec<BTreeMap<String, String>> = raws.iter().map(settings).collect();
    let mut keys = BTreeSet::new();
    for s in &settings {
        keys.extend(s.keys().cloned());
    }
    let mut out = Differs::default();
    for key in keys {
        let all: BTreeSet<Option<&String>> = settings.iter().map(|s| s.get(&key)).collect();
        if all.len() < 2 {
            out.same += 1;
            continue;
        }
        let mut per_variant: BTreeMap<&str, BTreeSet<Option<&String>>> = BTreeMap::new();
        for (r, s) in raws.iter().zip(&settings) {
            per_variant
                .entry(&r.variant)
                .or_default()
                .insert(s.get(&key));
        }
        if per_variant.values().any(|values| values.len() > 1) {
            out.inside.push(key);
        } else {
            out.between.push(key);
        }
    }
    let distinct = |of: &dyn Fn(&Raw) -> Option<String>| -> Vec<String> {
        raws.iter()
            .filter_map(of)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };
    out.commits = distinct(&|r| r.commit.as_ref().map(|c| c.chars().take(7).collect()));
    out.data = distinct(&|r| r.data.clone());
    out.hosts = distinct(&|r| r.host.clone());
    out.dirty = raws.iter().filter(|r| r.dirty == Some(true)).count();
    out
}

/// A run's settings as flat pairs: its config, then its repeat.
fn settings(raw: &Raw) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(config) = &raw.config {
        flatten("", config, &mut out, 0);
    }
    if let Some(Value::Object(repeat)) = &raw.repeat {
        for (key, value) in repeat {
            out.entry(key.clone()).or_insert_with(|| plain(value));
        }
    }
    out
}

/// {"a": {"b": 1}} becomes "a.b" = "1".
pub fn flatten(prefix: &str, value: &Value, out: &mut BTreeMap<String, String>, depth: usize) {
    match value {
        Value::Object(map) if depth < 6 && !map.is_empty() => {
            for (key, value) in map {
                let name = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten(&name, value, out, depth + 1);
            }
        }
        _ if prefix.is_empty() => {
            out.insert("config".into(), plain(value));
        }
        _ => {
            out.insert(prefix.to_string(), plain(value));
        }
    }
}

/// A JSON value as a person would write it: text without quotes, the rest as JSON.
pub fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(n) => n.as_f64().map_or_else(|| n.to_string(), crate::stats::num),
        other => other.to_string(),
    }
}

/// A repeat as words: {"seed": 7, "task": "unseen"} is "seed 7 · task unseen".
pub fn words(repeat: Option<&Value>) -> String {
    match repeat {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| format!("{k} {}", plain(v)))
            .collect::<Vec<_>>()
            .join(" · "),
        Some(other) => plain(other),
        None => String::new(),
    }
}

/// One experiment in a list.
#[derive(Debug, Serialize)]
pub struct Listed {
    pub project: String,
    pub name: String,
    pub title: Option<String>,
    pub note: Option<String>,
    pub conclusion: Option<String>,
    pub runs: i64,
    pub running: i64,
    pub failed: i64,
    pub silent: i64,
    /// Seconds since anything arrived.
    pub quiet: Option<f64>,
}

/// Experiments, the latest first. All of them, or one project's.
pub async fn list(db: &Db, project: Option<&str>) -> Result<Vec<Listed>, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let rows = Q::new(&conn.client, &mut conn.cache)
        .query(
            concat!(
                "select p.name, e.name, e.title, e.note, e.conclusion, count(r.id), \
                 count(*) filter (where s.status = 'running'), \
                 count(*) filter (where s.status = 'failed' and not s.replaced), \
                 count(*) filter (where s.status = 'silent' and not s.replaced), \
                 extract(epoch from now() - coalesce(max(r.last_seen), e.created))::float8 \
                 from experiment e join project p on p.id = e.project \
                 left join run r on r.experiment = e.id and r.deleted is null \
                 left join lateral (select ",
                status_sql!(),
                " as status, exists (select 1 from run f where f.experiment = r.experiment \
                 and f.variant = r.variant and f.repeat = r.repeat and f.status = 'finished' \
                 and not f.set_aside and f.deleted is null and f.started >= r.started and f.id <> r.id) \
                 as replaced) s on true \
                 where e.deleted is null and p.deleted is null and ($1::text is null or p.name = $1) \
                 group by p.name, e.id \
                 order by max(r.last_seen) desc nulls last, e.id desc limit 200"
            ),
            &[&project],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| Listed {
            project: r.get(0),
            name: r.get(1),
            title: r.get(2),
            note: r.get(3),
            conclusion: r.get(4),
            runs: r.get(5),
            running: r.get(6),
            failed: r.get(7),
            silent: r.get(8),
            quiet: r.get(9),
        })
        .collect())
}

/// How many runs are running and how many are silent, for the top bar.
pub async fn live(db: &Db) -> Result<(i64, i64), Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let row = Q::new(&conn.client, &mut conn.cache)
        .query_one(
            concat!(
                "select count(*) filter (where s = 'running'), count(*) filter (where s = 'silent') \
                 from (select ",
                status_sql!(),
                " as s from run r where r.deleted is null and r.status in ('running', 'silent')) t"
            ),
            &[],
        )
        .await?;
    Ok((row.get(0), row.get(1)))
}

/// What the run screen needs beyond the run itself.
#[derive(Debug)]
pub struct Around {
    pub title: Option<String>,
    /// "8 Dec, 14:02 to 14:43"
    pub when: String,
    /// Key, unit and x label of each curve.
    pub curves: Vec<CurveKey>,
    /// Settings that take more than one value inside the run's experiment.
    pub varying: BTreeSet<String>,
    /// How many seconds the reader's clock is ahead of UTC when the run started.
    pub offset: f64,
}

/// How many seconds the clock in `zone` is ahead of UTC right now.
pub async fn offset(db: &Db, zone: &str) -> Result<f64, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);
    let row = q
        .query_one(
            "select extract(epoch from (now() at time zone $1) - (now() at time zone 'UTC'))::float8",
            &[&zone],
        )
        .await?;
    Ok(row.get::<_, Option<f64>>(0).unwrap_or(0.0))
}

pub async fn around(db: &Db, zone: &str, id: &str) -> Result<Option<Around>, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);
    let Some(row) = q
        .query_opt(
            "select e.id, e.title, to_char(r.started at time zone $2, 'FMDD Mon, HH24:MI'), \
             to_char(r.ended at time zone $2, case when (r.ended at time zone $2)::date = \
             (r.started at time zone $2)::date then 'HH24:MI' else 'FMDD Mon, HH24:MI' end), \
             extract(epoch from (r.started at time zone $2) - (r.started at time zone 'UTC'))::float8 \
             from run r join experiment e on e.id = r.experiment where r.id = $1 and r.deleted is null",
            &[&id, &zone],
        )
        .await?
    else {
        return Ok(None);
    };
    let experiment: i64 = row.get(0);
    let curves = q
        .query(
            "select key, unit, x_label, chart from metric where experiment = $1 and kind = 'curve' order by seq, key",
            &[&experiment],
        )
        .await?
        .iter()
        .map(|m| CurveKey {
            key: m.get(0),
            unit: m.get(1),
            x_label: m.get(2),
            chart: m.get(3),
        })
        .collect();
    let raws: Vec<Raw> = q
        .query(
            "select variant, repeat, config from run where experiment = $1 and deleted is null",
            &[&experiment],
        )
        .await?
        .iter()
        .map(|r| Raw {
            id: String::new(),
            variant: r.get(0),
            repeat: r.get(1),
            status: String::new(),
            started: None,
            ended: None,
            when: None,
            config: r.get(2),
            commit: None,
            dirty: None,
            data: None,
            host: None,
            aside: false,
        })
        .collect();
    let found = differs(&raws);
    let (start, end): (Option<String>, Option<String>) = (row.get(2), row.get(3));
    Ok(Some(Around {
        title: row.get(1),
        when: match (start, end) {
            (Some(start), Some(end)) => format!("{start} to {end}"),
            (Some(start), None) => format!("since {start}"),
            _ => String::new(),
        },
        curves,
        varying: found.between.into_iter().chain(found.inside).collect(),
        offset: row.get::<_, Option<f64>>(4).unwrap_or(0.0),
    }))
}
