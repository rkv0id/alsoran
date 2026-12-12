//! Lines in: a batch of numbered JSON lines, applied per run, in order, at most once.

use crate::db::{Db, Tx, Q};
use crate::limits as L;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Body {
    Start(Box<Start>),
    Metric(MetricDecl),
    Point(Point),
    Number {
        key: String,
        value: f64,
    },
    Note {
        text: String,
    },
    Beat,
    Hist(Snapshot),
    End {
        status: String,
        reason: Option<String>,
        ended: Option<f64>,
    },
}

#[derive(Deserialize)]
struct Start {
    project: String,
    experiment: String,
    variant: Option<String>,
    repeat: Option<Value>,
    config: Option<Value>,
    started: Option<f64>,
    host: Option<String>,
    env: Option<Value>,
    commit: Option<String>,
    dirty: Option<bool>,
    command: Option<String>,
    data: Option<String>,
    note: Option<String>,
    title: Option<String>,
    experiment_note: Option<String>,
    silent_after: Option<i32>,
    beats: Option<bool>,
}

#[derive(Deserialize)]
struct MetricDecl {
    key: String,
    unit: Option<String>,
    x_label: Option<String>,
    summary: Option<String>,
    read_at: Option<Vec<f64>>,
    chart: Option<String>,
}

/// One point as `x`, `y` and `at`, or many as `xs`, `ys` and `ats`. The time is in seconds
/// since the run started, and may be left out.
#[derive(Deserialize)]
struct Point {
    key: String,
    x: Option<f64>,
    y: Option<f64>,
    at: Option<f64>,
    xs: Option<Vec<f64>>,
    ys: Option<Vec<f64>>,
    ats: Option<Vec<f64>>,
}

/// A distribution at one step: equal bins between `lo` and `hi`, and how many values fell in
/// each. The run side reduces the values; they are never sent.
#[derive(Deserialize)]
struct Snapshot {
    key: String,
    x: Option<f64>,
    at: Option<f64>,
    lo: f64,
    hi: f64,
    mean: Option<f64>,
    bins: Vec<f64>,
}

/// What is known about a run while its lines are applied.
struct St {
    exists: bool,
    exp: i64,
    next: i64,
    status: String,
    refused: i32,
    metrics: HashSet<String>,
    numbers: Option<i64>,
}

/// The points of a batch, by curve: x, y, and the time of each (not a number when none came).
type Curves = BTreeMap<String, (Vec<f64>, Vec<f64>, Vec<f64>)>;

/// How many stretches a curve keeps for each doubling of its length (ALSORAN_CURVE_DETAIL).
pub static DETAIL: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

pub fn detail() -> i64 {
    *DETAIL.get().unwrap_or(&L::CURVE_DETAIL)
}

/// The answer to a batch.
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Answer {
    /// Per run, the number of the next line the server expects.
    pub next: BTreeMap<String, i64>,
    /// Lines that were not JSON, or had no run or number. They are dropped.
    pub unreadable: usize,
}

/// Applies a batch of lines.
pub async fn apply_batch(db: &Db, body: &str) -> Result<Answer, Error> {
    let mut unreadable = 0;
    let mut order: Vec<String> = Vec::new();
    let mut by_run: BTreeMap<String, Vec<(i64, Option<Body>)>> = BTreeMap::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            unreadable += 1;
            continue;
        };
        let run = value.get("run").and_then(Value::as_str);
        let n = value.get("n").and_then(Value::as_i64);
        let (Some(run), Some(n)) = (run, n) else {
            unreadable += 1;
            continue;
        };
        if run.is_empty() || run.len() > L::RUN_ID || run.contains('\0') {
            unreadable += 1;
            continue;
        }
        let run = run.to_string();
        // A line that names its run but cannot be read is consumed and counted as refused.
        let parsed = serde_json::from_value::<Body>(value).ok();
        if !by_run.contains_key(&run) {
            order.push(run.clone());
        }
        by_run.entry(run).or_default().push((n, parsed));
    }

    let mut guard = db.writer().await?;
    let conn = guard.as_mut().expect("connected");
    let tx = conn.client.transaction().await?;
    let mut q = Q::new(&tx, &mut conn.cache);
    let mut next = BTreeMap::new();
    for run in order {
        let lines = by_run.remove(&run).unwrap_or_default();
        let n = apply_run(&mut q, &run, lines).await?;
        next.insert(run, n);
    }
    tx.commit().await?;
    Ok(Answer { next, unreadable })
}

async fn apply_run(
    q: &mut Tx<'_, '_>,
    run: &str,
    lines: Vec<(i64, Option<Body>)>,
) -> Result<i64, Error> {
    let row = q
        .query_opt(
            "select experiment, next_line, status from run where id = $1 for update",
            &[&run],
        )
        .await?;
    let mut st = St {
        exists: row.is_some(),
        exp: row.as_ref().map_or(0, |r| r.get(0)),
        next: row.as_ref().map_or(0, |r| r.get(1)),
        status: row.as_ref().map_or_else(String::new, |r| r.get(2)),
        refused: 0,
        metrics: HashSet::new(),
        numbers: None,
    };
    let mut curves = Curves::new();
    let mut touched = false;
    for (n, body) in lines {
        if n < st.next {
            continue; // already applied
        }
        if n > st.next {
            break; // a gap: nothing past it is applied
        }
        match body {
            Some(Body::Start(s)) => start(q, run, *s, &mut st).await?,
            _ if !st.exists => break, // nothing applies before a start
            None => st.refused += 1,
            Some(Body::Metric(m)) => declare(q, &mut st, m).await?,
            Some(Body::Point(p)) => st.refused += i32::from(!collect(&mut curves, p)),
            Some(Body::Number { key, value }) => number(q, run, &mut st, &key, value).await?,
            Some(Body::Note { text }) => {
                let text = cut(&text, L::RUN_NOTE);
                q.execute(
                    "update run set note = $2 where id = $1 and coalesce(note, '') = ''",
                    &[&run, &text],
                )
                .await?;
            }
            Some(Body::Beat) => {}
            Some(Body::Hist(snapshot)) => {
                st.refused += i32::from(!distribution(q, run, &mut st, snapshot).await?);
            }
            Some(Body::End {
                status,
                reason,
                ended,
            }) => {
                st.status = if status == "finished" {
                    "finished".into()
                } else {
                    "failed".into()
                };
                let reason = reason.map(|r| cut(&r, L::REASON));
                let ended = time(ended);
                q.execute(
                    "update run set reason = $2, ended = coalesce(to_timestamp($3), now()) \
                     where id = $1",
                    &[&run, &reason, &ended],
                )
                .await?;
            }
        }
        st.next += 1;
        touched = true;
    }
    if !st.exists {
        return Ok(st.next);
    }
    for (key, (xs, ys, ts)) in curves {
        if !append(q, run, &mut st, &key, &xs, &ys, &ts).await? {
            st.refused += 1;
        }
    }
    if touched {
        if st.status == "silent" {
            st.status = "running".into();
        }
        q.execute(
            "update run set next_line = $2, last_seen = now(), refused = refused + $3, \
             status = $4 where id = $1",
            &[&run, &st.next, &st.refused, &st.status],
        )
        .await?;
    }
    Ok(st.next)
}

async fn start(q: &mut Tx<'_, '_>, run: &str, s: Start, st: &mut St) -> Result<(), Error> {
    if st.exists {
        // A start for a known run resumes it. Its facts stay as first sent.
        q.execute("update run set ended = null where id = $1", &[&run])
            .await?;
        st.status = "running".into();
        return Ok(());
    }
    let project = name(&s.project);
    let experiment = name(&s.experiment);
    let pid: i64 = q
        .query_one(
            "insert into project (name) values ($1) \
             on conflict (name) do update set name = excluded.name, deleted = null returning id",
            &[&project],
        )
        .await?
        .get(0);
    let eid: i64 = q
        .query_one(
            "insert into experiment (project, name) values ($1, $2) \
             on conflict (project, name) do update set name = excluded.name, deleted = null returning id",
            &[&pid, &experiment],
        )
        .await?
        .get(0);
    let title = s.title.map(|t| cut(&t, L::TITLE));
    let experiment_note = s.experiment_note.map(|t| cut(&t, L::NOTE));
    if title.is_some() || experiment_note.is_some() {
        // Text from a run fills a field only while it is empty.
        q.execute(
            "update experiment set title = coalesce(nullif(title, ''), $2), \
             note = coalesce(nullif(note, ''), $3) where id = $1",
            &[&eid, &title, &experiment_note],
        )
        .await?;
    }
    let sent = [s.repeat.is_some(), s.config.is_some(), s.env.is_some()];
    let repeat = s
        .repeat
        .filter(|v| v.as_object().is_some_and(|m| m.len() <= L::REPEAT_KEYS))
        .filter(|v| fits(v, L::REPEAT_BYTES));
    let config = s.config.filter(|v| fits(v, L::CONFIG_BYTES));
    let env = s.env.filter(|v| fits(v, L::ENV_BYTES));
    let kept = [repeat.is_some(), config.is_some(), env.is_some()];
    st.refused += sent.iter().zip(kept).filter(|(s, k)| **s && !k).count() as i32;
    let config_hash = config.as_ref().map(|c| hash(&c.to_string()));
    let variant = cut(s.variant.as_deref().unwrap_or("default"), L::VARIANT);
    let command = s.command.map(|c| cut(&c, L::COMMAND));
    let data = s.data.map(|d| cut(&d, L::DATA_VERSION));
    let note = s.note.map(|t| cut(&t, L::RUN_NOTE));
    let beats = s.beats.unwrap_or(true);
    let started = time(s.started);
    let host = s.host.map(|h| cut(&h, L::HOST));
    let commit = s.commit.map(|c| cut(&c, L::COMMIT));
    q.execute(
        "insert into run (id, experiment, variant, repeat, status, started, host, env, \
         commit_id, dirty, command, data_version, config, config_hash, note, silent_after, beats) \
         values ($1, $2, $3, $4, 'running', coalesce(to_timestamp($5), now()), $6, $7, \
         $8, $9, $10, $11, $12, $13, $14, $15, $16)",
        &[
            &run,
            &eid,
            &variant,
            &repeat,
            &started,
            &host,
            &env,
            &commit,
            &s.dirty,
            &command,
            &data,
            &config,
            &config_hash,
            &note,
            &s.silent_after,
            &beats,
        ],
    )
    .await?;
    st.exists = true;
    st.exp = eid;
    st.status = "running".into();
    Ok(())
}

/// Makes the metric row the first time a key is seen in an experiment.
async fn ensure(q: &mut Tx<'_, '_>, st: &mut St, key: &str, kind: &str) -> Result<(), Error> {
    if !st.metrics.insert(format!("{kind}:{key}")) {
        return Ok(());
    }
    q.execute(
        "insert into metric (experiment, key, kind, seq) values \
         ($1, $2, $3, (select count(*)::int from metric where experiment = $1)) \
         on conflict (experiment, key) do update set kind = excluded.kind \
         where metric.kind = 'declared'",
        &[&st.exp, &key, &kind],
    )
    .await?;
    Ok(())
}

async fn declare(q: &mut Tx<'_, '_>, st: &mut St, m: MetricDecl) -> Result<(), Error> {
    let key = cut(&m.key, L::KEY);
    ensure(q, st, &key, "declared").await?;
    let summary = m
        .summary
        .filter(|s| matches!(s.as_str(), "last" | "min" | "max"));
    let unit = m.unit.map(|u| cut(&u, L::UNIT));
    let x_label = m.x_label.map(|x| cut(&x, L::KEY));
    let chart = m.chart.map(|c| cut(&c, L::KEY));
    q.execute(
        "update metric set unit = coalesce($3, unit), x_label = coalesce($4, x_label), \
         summary = coalesce($5, summary), read_at = coalesce($6, read_at), \
         chart = case when chart_set then chart else coalesce($7, chart) end \
         where experiment = $1 and key = $2",
        &[&st.exp, &key, &unit, &x_label, &summary, &m.read_at, &chart],
    )
    .await?;
    Ok(())
}

async fn number(
    q: &mut Tx<'_, '_>,
    run: &str,
    st: &mut St,
    key: &str,
    value: f64,
) -> Result<(), Error> {
    let key = cut(key, L::KEY);
    let updated = q
        .execute(
            "update number set value = $3 where run = $1 and key = $2",
            &[&run, &key, &value],
        )
        .await?;
    if updated > 0 {
        return Ok(());
    }
    let count = match st.numbers {
        Some(count) => count,
        None => q
            .query_one("select count(*) from number where run = $1", &[&run])
            .await?
            .get(0),
    };
    if count >= L::NUMBERS {
        st.numbers = Some(count);
        st.refused += 1;
        return Ok(());
    }
    ensure(q, st, &key, "number").await?;
    q.execute(
        "insert into number (run, key, value) values ($1, $2, $3)",
        &[&run, &key, &value],
    )
    .await?;
    st.numbers = Some(count + 1);
    Ok(())
}

/// Gathers a point line. Returns false when it carried no usable point.
fn collect(curves: &mut Curves, p: Point) -> bool {
    let entry = curves.entry(cut(&p.key, L::KEY)).or_default();
    let before = entry.0.len();
    if let (Some(x), Some(y)) = (p.x, p.y) {
        entry.0.push(x);
        entry.1.push(y);
        entry.2.push(since(p.at));
    }
    if let (Some(xs), Some(ys)) = (p.xs, p.ys) {
        let n = xs.len().min(ys.len());
        entry.0.extend_from_slice(&xs[..n]);
        entry.1.extend_from_slice(&ys[..n]);
        let ats = p.ats.unwrap_or_default();
        entry.2.extend((0..n).map(|i| since(ats.get(i).copied())));
    }
    entry.0.len() > before
}

/// A point's time since its run started, in seconds: not a number when none was sent, or
/// when it is not a believable one.
fn since(at: Option<f64>) -> f64 {
    at.filter(|at| (0.0..=L::SINCE_MAX).contains(at))
        .unwrap_or(f64::NAN)
}

/// How many points one stretch stands for at point number `i` of a curve. One while the curve
/// is short; then twice as many each time the curve doubles. Every doubling so adds the same
/// number of stretches (`detail`): the start of a long run stays as fine as it was sent, which
/// is what a log axis needs, and its end stays as fine as a plot can show.
fn stride_at(i: i64, detail: i64) -> i32 {
    let doublings = (i / detail.max(1)).max(1) as u64;
    let stride = 1u64 << (63 - doublings.leading_zeros());
    stride.min(1 << 30) as i32
}

/// One kept stretch of a curve: where it is, its mean, its lowest and its highest value, its
/// time, and how many points it stands for.
#[derive(Clone, Copy)]
struct Slot {
    x: f64,
    y: f64,
    lo: f64,
    hi: f64,
    t: f64,
    n: i32,
}

/// The points of a stretch that is not full yet. It waits in the curve's own row.
#[derive(Clone, Copy, Default)]
struct Pending {
    n: i32,
    sum_x: f64,
    sum_y: f64,
    sum_t: f64,
    lo: f64,
    hi: f64,
}

impl Pending {
    fn add(&mut self, x: f64, y: f64, t: f64) {
        if self.n == 0 {
            (self.lo, self.hi) = (y, y);
        } else {
            (self.lo, self.hi) = (self.lo.min(y), self.hi.max(y));
        }
        self.n += 1;
        self.sum_x += x;
        self.sum_y += y;
        self.sum_t += t;
    }

    fn take(&mut self) -> Slot {
        let n = f64::from(self.n.max(1));
        let slot = Slot {
            x: self.sum_x / n,
            y: self.sum_y / n,
            lo: self.lo,
            hi: self.hi,
            t: self.sum_t / n,
            n: self.n.max(1),
        };
        *self = Pending::default();
        slot
    }
}

/// Adds points to a curve. Returns false when the run already has too many curves.
///
/// A stretch stands for as many points as `stride_at` says where it lies, and holds their
/// mean, their lowest and their highest, so a spike never leaves the curve. Stretches are
/// only ever added: nothing already kept is read or written again.
async fn append(
    q: &mut Tx<'_, '_>,
    run: &str,
    st: &mut St,
    key: &str,
    xs: &[f64],
    ys: &[f64],
    ts: &[f64],
) -> Result<bool, Error> {
    if xs.is_empty() {
        return Ok(true);
    }
    let all_timed = ts.len() == xs.len() && ts.iter().all(|t| t.is_finite());
    let row = q
        .query_opt(
            "select n, stride, seen, vmin, vmax, pn, px, py, plo, phi, pt, timed from curve \
             where run = $1 and key = $2 for update",
            &[&run, &key],
        )
        .await?;
    let (mut n, old, mut seen, mut lo, mut hi, timed): (
        i32,
        i32,
        i64,
        Option<f64>,
        Option<f64>,
        bool,
    );
    let mut pending = Pending::default();
    match row {
        Some(r) => {
            (n, old, seen, lo, hi) = (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4));
            pending = Pending {
                n: r.get(5),
                sum_x: r.get(6),
                sum_y: r.get(7),
                lo: r.get::<_, Option<f64>>(8).unwrap_or(0.0),
                hi: r.get::<_, Option<f64>>(9).unwrap_or(0.0),
                sum_t: r.get(10),
            };
            // One point without its time, and the curve has no time axis.
            timed = r.get::<_, bool>(11) && all_timed;
        }
        None => {
            let count: i64 = q
                .query_one("select count(*) from curve where run = $1", &[&run])
                .await?
                .get(0);
            if count >= L::CURVES {
                return Ok(false);
            }
            ensure(q, st, key, "curve").await?;
            q.execute(
                "insert into curve (run, key) values ($1, $2)",
                &[&run, &key],
            )
            .await?;
            (n, old, seen, lo, hi, timed) = (0, 1, 0, None, None, all_timed);
        }
    }

    // Last, min and max follow every point sent, whatever is kept.
    let detail = detail();
    let mut kept = Vec::new();
    for (i, (x, y)) in xs.iter().zip(ys).enumerate() {
        lo = Some(lo.map_or(*y, |v| v.min(*y)));
        hi = Some(hi.map_or(*y, |v| v.max(*y)));
        // A curve thinned before 0.2 never gets finer than it was left.
        let stride = old.max(stride_at(seen + i as i64, detail));
        pending.add(*x, *y, if timed { ts[i] } else { 0.0 });
        if pending.n >= stride {
            kept.push(pending.take());
        }
    }
    seen += xs.len() as i64;
    let last = ys[ys.len() - 1];

    if !kept.is_empty() {
        let tail = q
            .query_opt(
                "select no, cardinality(xs), every from chunk where run = $1 and key = $2 \
                 order by no desc limit 1",
                &[&run, &key],
            )
            .await?;
        // The last chunk takes more only while its stretches stand for as many points.
        let (mut no, mut have, mut size): (i32, usize, i32) = match tail {
            Some(tail) => (
                tail.get(0),
                tail.get::<_, i32>(1) as usize,
                tail.get::<_, Option<i32>>(2).unwrap_or(old),
            ),
            None => (-1, L::CHUNK, 0),
        };
        let mut at = 0;
        while at < kept.len() {
            let every = kept[at].n;
            let fits = if every == size && have < L::CHUNK {
                L::CHUNK - have
            } else {
                no += 1;
                (have, size) = (0, every);
                L::CHUNK
            };
            let same = kept[at..].iter().take_while(|s| s.n == every).count();
            let end = at + same.min(fits);
            put(q, run, key, no, &kept[at..end], timed, have > 0).await?;
            have += end - at;
            at = end;
        }
        n += kept.len() as i32;
    }
    q.execute(
        "update curve set n = $3, seen = $4, vlast = $5, vmin = $6, vmax = $7, pn = $8, \
         px = $9, py = $10, plo = $11, phi = $12, pt = $13, timed = $14 \
         where run = $1 and key = $2",
        &[
            &run,
            &key,
            &n,
            &seen,
            &last,
            &lo,
            &hi,
            &pending.n,
            &pending.sum_x,
            &pending.sum_y,
            &pending.lo,
            &pending.hi,
            &pending.sum_t,
            &timed,
        ],
    )
    .await?;
    Ok(true)
}

/// Writes stretches that stand for the same number of points into one chunk: added to it, or
/// as a new one. Points kept one by one store no lowest and highest, since each is its own.
async fn put(
    q: &mut Tx<'_, '_>,
    run: &str,
    key: &str,
    no: i32,
    slots: &[Slot],
    timed: bool,
    add: bool,
) -> Result<(), Error> {
    let every = slots[0].n;
    let ranged = every > 1;
    let xs: Vec<f64> = slots.iter().map(|s| s.x).collect();
    let ys: Vec<f64> = slots.iter().map(|s| s.y).collect();
    let lo: Option<Vec<f64>> = ranged.then(|| slots.iter().map(|s| s.lo).collect());
    let hi: Option<Vec<f64>> = ranged.then(|| slots.iter().map(|s| s.hi).collect());
    let ts: Option<Vec<f32>> = timed.then(|| slots.iter().map(|s| s.t as f32).collect());
    if add {
        // A chunk from before stretches had a range counts each point as its own.
        q.execute(
            "update chunk set \
             lo = case when $6::float8[] is null then lo else coalesce(lo, ys) || $6 end, \
             hi = case when $7::float8[] is null then hi else coalesce(hi, ys) || $7 end, \
             ts = ts || $8::real[], xs = xs || $4, ys = ys || $5 \
             where run = $1 and key = $2 and no = $3",
            &[&run, &key, &no, &xs, &ys, &lo, &hi, &ts],
        )
        .await?;
    } else {
        q.execute(
            "insert into chunk (run, key, no, xs, ys, lo, hi, ts, every) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[&run, &key, &no, &xs, &ys, &lo, &hi, &ts, &every],
        )
        .await?;
    }
    Ok(())
}

/// Spreads the counts of equal bins between `lo` and `hi` over `into` equal bins between
/// `from` and `to`: each count goes to the new bins its old bin overlaps, by how much.
pub fn rebin(bins: &[f64], lo: f64, hi: f64, from: f64, to: f64, into: usize) -> Vec<f64> {
    let into = into.max(1);
    let mut out = vec![0.0; into];
    let last = into - 1;
    let place = |v: f64| {
        if to > from {
            (v - from) / (to - from) * into as f64
        } else {
            0.0
        }
    };
    let width = (hi - lo) / bins.len().max(1) as f64;
    for (i, count) in bins.iter().enumerate() {
        if *count <= 0.0 {
            continue;
        }
        let (a, b) = (
            place(lo + width * i as f64),
            place(lo + width * (i + 1) as f64),
        );
        if b - a <= f64::EPSILON {
            // All of it sits at one value.
            out[(a.floor().max(0.0) as usize).min(last)] += count;
            continue;
        }
        let (first, end) = (a.floor().max(0.0) as usize, (b.ceil() as usize).min(into));
        for (j, slot) in out.iter_mut().enumerate().take(end).skip(first.min(last)) {
            let overlap = (b.min((j + 1) as f64) - a.max(j as f64)).max(0.0);
            *slot += count * overlap / (b - a);
        }
    }
    out
}

/// Takes one snapshot of a distribution. Returns false when it cannot be read as one, or the
/// run already has too many distributions.
///
/// A long series is kept as curves are: one row stands for as many snapshots as `stride_at`
/// says where it lies. Joined snapshots are put on common bins and summed, so a shape that
/// came and went is thinned, never dropped.
async fn distribution(
    q: &mut Tx<'_, '_>,
    run: &str,
    st: &mut St,
    s: Snapshot,
) -> Result<bool, Error> {
    let sound = s.lo.is_finite()
        && s.hi.is_finite()
        && s.lo <= s.hi
        && !s.bins.is_empty()
        && s.bins.len() <= L::BINS_SENT
        && s.bins.iter().all(|c| c.is_finite() && *c >= 0.0);
    let count: f64 = s.bins.iter().sum();
    if !sound || count <= 0.0 {
        return Ok(false);
    }
    let key = cut(&s.key, L::KEY);
    let bins = if s.bins.len() > L::BINS {
        rebin(&s.bins, s.lo, s.hi, s.lo, s.hi, L::BINS)
    } else {
        s.bins
    };
    let mean = s
        .mean
        .filter(|m| m.is_finite())
        .unwrap_or((s.lo + s.hi) / 2.0)
        .clamp(s.lo, s.hi);
    let row = q
        .query_opt(
            "select seen, n from dist where run = $1 and key = $2 for update",
            &[&run, &key],
        )
        .await?;
    let (seen, mut n): (i64, i32) = match row {
        Some(r) => (r.get(0), r.get(1)),
        None => {
            let have: i64 = q
                .query_one("select count(*) from dist where run = $1", &[&run])
                .await?
                .get(0);
            if have >= L::DISTS {
                return Ok(false);
            }
            ensure(q, st, &key, "dist").await?;
            q.execute("insert into dist (run, key) values ($1, $2)", &[&run, &key])
                .await?;
            (0, 0)
        }
    };
    let x = s.x.filter(|x| x.is_finite()).unwrap_or(seen as f64);
    let at = since(s.at);
    let at = at.is_finite().then_some(at as f32);
    let stride = i64::from(stride_at(seen, (detail() / 8).max(8)));
    // A snapshot that does not open a stretch joins the last one kept.
    let open = if seen % stride != 0 {
        q.query_opt(
            "select no, every, x, at, count, lo, hi, mean, bins from snapshot \
             where run = $1 and key = $2 order by no desc limit 1",
            &[&run, &key],
        )
        .await?
    } else {
        None
    };
    match open {
        Some(o) => {
            let (no, every): (i32, i32) = (o.get(0), o.get(1));
            let (ox, oat, ocount): (f64, Option<f32>, f64) = (o.get(2), o.get(3), o.get(4));
            let (olo, ohi, omean): (f64, f64, f64) = (o.get(5), o.get(6), o.get(7));
            let obins: Vec<f64> = o.get::<_, Vec<f32>>(8).into_iter().map(f64::from).collect();
            let (lo, hi) = (olo.min(s.lo), ohi.max(s.hi));
            let mut joined = rebin(&obins, olo, ohi, lo, hi, L::BINS);
            for (slot, more) in joined
                .iter_mut()
                .zip(rebin(&bins, s.lo, s.hi, lo, hi, L::BINS))
            {
                *slot += more;
            }
            let joined: Vec<f32> = joined.into_iter().map(|c| c as f32).collect();
            let w = f64::from(every);
            let x = (ox * w + x) / (w + 1.0);
            let at = match (oat, at) {
                (Some(a), Some(b)) => Some(((f64::from(a) * w + f64::from(b)) / (w + 1.0)) as f32),
                _ => None,
            };
            let mean = (omean * ocount + mean * count) / (ocount + count);
            q.execute(
                "update snapshot set every = $4, x = $5, at = $6, count = $7, lo = $8, hi = $9, \
                 mean = $10, bins = $11 where run = $1 and key = $2 and no = $3",
                &[
                    &run,
                    &key,
                    &no,
                    &(every + 1),
                    &x,
                    &at,
                    &(ocount + count),
                    &lo,
                    &hi,
                    &mean,
                    &joined,
                ],
            )
            .await?;
        }
        None => {
            let bins: Vec<f32> = bins.into_iter().map(|c| c as f32).collect();
            q.execute(
                "insert into snapshot (run, key, no, x, at, count, lo, hi, mean, bins) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
                &[&run, &key, &n, &x, &at, &count, &s.lo, &s.hi, &mean, &bins],
            )
            .await?;
            n += 1;
        }
    }
    q.execute(
        "update dist set seen = $3, n = $4 where run = $1 and key = $2",
        &[&run, &key, &(seen + 1), &n],
    )
    .await?;
    Ok(true)
}

/// Cuts text at a number of characters. Postgres text cannot hold a zero byte, so those go.
fn cut(text: &str, max: usize) -> String {
    text.chars().filter(|c| *c != '\0').take(max).collect()
}

/// A client time in unix seconds, if it is a believable one.
fn time(t: Option<f64>) -> Option<f64> {
    t.filter(|t| (0.0..=L::TIME_MAX).contains(t))
}

/// True when a JSON value is small enough and Postgres can store it.
fn fits(value: &Value, max: usize) -> bool {
    let text = value.to_string();
    text.len() <= max && !text.contains("\\u0000")
}

/// A project or experiment name: letters, digits, dot, dash and underscore only.
fn name(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .take(L::NAME)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "unnamed".into()
    } else {
        cleaned
    }
}

/// FNV-1a, as 16 hex characters. Only used to tell two configs apart.
fn hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned() {
        assert_eq!(name("lookahead sweep!"), "lookahead-sweep-");
        assert_eq!(name(""), "unnamed");
        assert_eq!(name(&"a".repeat(100)).len(), 64);
    }

    #[test]
    fn text_is_cut_by_characters() {
        assert_eq!(cut("héllo", 2), "hé");
        assert_eq!(cut("a\0b", 9), "ab");
    }

    #[test]
    fn what_postgres_cannot_store_is_turned_away() {
        assert!(!fits(&serde_json::json!({"a": "x\u{0}y"}), 1024));
        assert!(fits(&serde_json::json!({"a": "xy"}), 1024));
        assert_eq!(time(Some(1e18)), None);
        assert_eq!(time(Some(1_765_400_000.0)), Some(1_765_400_000.0));
    }

    #[test]
    fn a_stretch_stands_for_twice_as_many_points_each_time_the_curve_doubles() {
        let at = |i| stride_at(i, 1024);
        assert_eq!(
            (at(0), at(2047), at(2048), at(4095), at(4096)),
            (1, 1, 2, 2, 4)
        );
        assert_eq!((at(8191), at(8192), at(1_000_000)), (4, 8, 512));
        // 1,024 stretches a doubling: a million points keep about eleven thousand.
        let kept: i64 = (0..1_000_000)
            .filter(|i| i % i64::from(at(*i)) == 0)
            .count() as i64;
        assert_eq!(kept, 2048 + 8 * 1024 + (1_000_000 - 524_288) / 512 + 1);
        assert_eq!(stride_at(i64::MAX, 1), 1 << 30);
    }

    #[test]
    fn rebinning_moves_counts_to_where_their_bins_lie() {
        // The same bins: nothing moves.
        assert_eq!(rebin(&[1.0, 2.0], 0.0, 2.0, 0.0, 2.0, 2), [1.0, 2.0]);
        // Twice the range: each old bin is half a new one.
        assert_eq!(rebin(&[1.0, 2.0], 0.0, 2.0, 0.0, 4.0, 2), [3.0, 0.0]);
        // Finer bins share a count by how much of it they cover.
        assert_eq!(rebin(&[4.0], 0.0, 1.0, 0.0, 1.0, 4), [1.0, 1.0, 1.0, 1.0]);
        // Everything at one value lands in the bin that holds it, the last one included.
        assert_eq!(rebin(&[5.0], 2.0, 2.0, 0.0, 4.0, 4), [0.0, 0.0, 5.0, 0.0]);
        assert_eq!(rebin(&[5.0], 4.0, 4.0, 0.0, 4.0, 4), [0.0, 0.0, 0.0, 5.0]);
        let total: f64 = rebin(&[1.0, 2.0, 3.0], -1.0, 1.0, -3.0, 2.5, 64)
            .iter()
            .sum();
        assert!((total - 6.0).abs() < 1e-9);
    }

    #[test]
    fn same_config_same_hash() {
        assert_eq!(hash("{\"a\":1}"), hash("{\"a\":1}"));
        assert_ne!(hash("{\"a\":1}"), hash("{\"a\":2}"));
    }
}
