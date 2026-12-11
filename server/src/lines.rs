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
}

#[derive(Deserialize)]
struct Point {
    key: String,
    x: Option<f64>,
    y: Option<f64>,
    xs: Option<Vec<f64>>,
    ys: Option<Vec<f64>>,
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

type Curves = BTreeMap<String, (Vec<f64>, Vec<f64>)>;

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
    for (key, (xs, ys)) in curves {
        if !append(q, run, &mut st, &key, &xs, &ys).await? {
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
    q.execute(
        "update metric set unit = coalesce($3, unit), x_label = coalesce($4, x_label), \
         summary = coalesce($5, summary), read_at = coalesce($6, read_at) \
         where experiment = $1 and key = $2",
        &[&st.exp, &key, &unit, &x_label, &summary, &m.read_at],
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
    }
    if let (Some(xs), Some(ys)) = (p.xs, p.ys) {
        let n = xs.len().min(ys.len());
        entry.0.extend_from_slice(&xs[..n]);
        entry.1.extend_from_slice(&ys[..n]);
    }
    entry.0.len() > before
}

/// One kept stretch of a curve: where it is, its mean, its lowest and its highest value.
#[derive(Clone, Copy)]
struct Slot {
    x: f64,
    y: f64,
    lo: f64,
    hi: f64,
}

/// The points of a stretch that is not full yet. It waits in the curve's own row.
#[derive(Clone, Copy, Default)]
struct Pending {
    n: i32,
    sum_x: f64,
    sum_y: f64,
    lo: f64,
    hi: f64,
}

impl Pending {
    fn add(&mut self, n: i32, sum_x: f64, sum_y: f64, lo: f64, hi: f64) {
        if self.n == 0 {
            (self.lo, self.hi) = (lo, hi);
        } else {
            (self.lo, self.hi) = (self.lo.min(lo), self.hi.max(hi));
        }
        self.n += n;
        self.sum_x += sum_x;
        self.sum_y += sum_y;
    }

    fn take(&mut self) -> Slot {
        let n = f64::from(self.n.max(1));
        let slot = Slot {
            x: self.sum_x / n,
            y: self.sum_y / n,
            lo: self.lo,
            hi: self.hi,
        };
        *self = Pending::default();
        slot
    }
}

/// How many stretches a curve may hold before neighbours are joined. A curve kept whole holds
/// two numbers a point; a thinned one holds four a stretch, so it gets half as many.
fn most(stride: i32) -> usize {
    if stride == 1 {
        L::CURVE_POINTS
    } else {
        L::CURVE_POINTS / 2
    }
}

/// Adds points to a curve. Returns false when the run already has too many curves.
///
/// A short curve is kept whole. Past the limit, neighbours are joined two by two, again and
/// again as it grows: each kept stretch then stands for `stride` points and holds their mean,
/// their lowest and their highest, so a spike never leaves the curve.
async fn append(
    q: &mut Tx<'_, '_>,
    run: &str,
    st: &mut St,
    key: &str,
    xs: &[f64],
    ys: &[f64],
) -> Result<bool, Error> {
    if xs.is_empty() {
        return Ok(true);
    }
    let row = q
        .query_opt(
            "select n, stride, seen, vmin, vmax, pn, px, py, plo, phi from curve \
             where run = $1 and key = $2 for update",
            &[&run, &key],
        )
        .await?;
    let (mut n, mut stride, mut seen, mut lo, mut hi): (i32, i32, i64, Option<f64>, Option<f64>);
    let mut pending = Pending::default();
    match row {
        Some(r) => {
            (n, stride, seen, lo, hi) = (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4));
            pending = Pending {
                n: r.get(5),
                sum_x: r.get(6),
                sum_y: r.get(7),
                lo: r.get::<_, Option<f64>>(8).unwrap_or(0.0),
                hi: r.get::<_, Option<f64>>(9).unwrap_or(0.0),
            };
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
            (n, stride, seen, lo, hi) = (0, 1, 0, None, None);
        }
    }

    // Last, min and max follow every point sent, whatever is kept.
    let mut kept = Vec::new();
    for (x, y) in xs.iter().zip(ys) {
        lo = Some(lo.map_or(*y, |v| v.min(*y)));
        hi = Some(hi.map_or(*y, |v| v.max(*y)));
        if stride == 1 {
            kept.push(Slot {
                x: *x,
                y: *y,
                lo: *y,
                hi: *y,
            });
        } else {
            pending.add(1, *x, *y, *y, *y);
            if pending.n >= stride {
                kept.push(pending.take());
            }
        }
    }
    seen += xs.len() as i64;
    let last = ys[ys.len() - 1];

    if !kept.is_empty() {
        let tail = q
            .query_opt(
                "select no, cardinality(xs) from chunk where run = $1 and key = $2 \
                 order by no desc limit 1",
                &[&run, &key],
            )
            .await?;
        let mut no: i32 = -1;
        let mut off = 0;
        if let Some(tail) = tail {
            no = tail.get(0);
            let have = tail.get::<_, i32>(1) as usize;
            if have < L::CHUNK {
                off = (L::CHUNK - have).min(kept.len());
                put(q, run, key, no, &kept[..off], stride > 1, true).await?;
            }
        }
        while off < kept.len() {
            let end = (off + L::CHUNK).min(kept.len());
            no += 1;
            put(q, run, key, no, &kept[off..end], stride > 1, false).await?;
            off = end;
        }
        n += kept.len() as i32;
    }
    while n as usize >= most(stride) {
        n = thin(q, run, key, stride, &mut pending).await?;
        stride *= 2;
    }
    q.execute(
        "update curve set n = $3, stride = $4, seen = $5, vlast = $6, vmin = $7, vmax = $8, \
         pn = $9, px = $10, py = $11, plo = $12, phi = $13 where run = $1 and key = $2",
        &[
            &run,
            &key,
            &n,
            &stride,
            &seen,
            &last,
            &lo,
            &hi,
            &pending.n,
            &pending.sum_x,
            &pending.sum_y,
            &pending.lo,
            &pending.hi,
        ],
    )
    .await?;
    Ok(true)
}

/// Writes stretches into one chunk: added to it, or as a new one. A curve kept whole stores
/// no lowest and highest, since each point is its own.
async fn put(
    q: &mut Tx<'_, '_>,
    run: &str,
    key: &str,
    no: i32,
    slots: &[Slot],
    ranged: bool,
    add: bool,
) -> Result<(), Error> {
    let xs: Vec<f64> = slots.iter().map(|s| s.x).collect();
    let ys: Vec<f64> = slots.iter().map(|s| s.y).collect();
    let lo: Option<Vec<f64>> = ranged.then(|| slots.iter().map(|s| s.lo).collect());
    let hi: Option<Vec<f64>> = ranged.then(|| slots.iter().map(|s| s.hi).collect());
    if add && !ranged {
        q.execute(
            "update chunk set xs = xs || $4, ys = ys || $5 where run = $1 and key = $2 and no = $3",
            &[&run, &key, &no, &xs, &ys],
        )
        .await?;
        return Ok(());
    }
    let statement = if add {
        // A chunk from before stretches had a range counts each point as its own.
        "update chunk set lo = coalesce(lo, ys) || $6, hi = coalesce(hi, ys) || $7, \
         xs = xs || $4, ys = ys || $5 where run = $1 and key = $2 and no = $3"
    } else {
        "insert into chunk (run, key, no, xs, ys, lo, hi) values ($1, $2, $3, $4, $5, $6, $7)"
    };
    q.execute(statement, &[&run, &key, &no, &xs, &ys, &lo, &hi])
        .await?;
    Ok(())
}

/// Joins a curve's stretches two by two. Returns how many are left. An odd one out goes back
/// to wait with the points that have no full stretch yet, so every kept stretch stands for
/// the same number of points.
async fn thin(
    q: &mut Tx<'_, '_>,
    run: &str,
    key: &str,
    stride: i32,
    pending: &mut Pending,
) -> Result<i32, Error> {
    let rows = q
        .query(
            "select xs, ys, coalesce(lo, ys), coalesce(hi, ys) from chunk \
             where run = $1 and key = $2 order by no",
            &[&run, &key],
        )
        .await?;
    let mut slots: Vec<Slot> = Vec::new();
    for row in rows {
        let (xs, ys): (Vec<f64>, Vec<f64>) = (row.get(0), row.get(1));
        let (lo, hi): (Vec<f64>, Vec<f64>) = (row.get(2), row.get(3));
        slots.extend((0..xs.len().min(ys.len())).map(|i| Slot {
            x: xs[i],
            y: ys[i],
            lo: lo.get(i).copied().unwrap_or(ys[i]),
            hi: hi.get(i).copied().unwrap_or(ys[i]),
        }));
    }
    let joined: Vec<Slot> = slots
        .chunks_exact(2)
        .map(|pair| Slot {
            x: (pair[0].x + pair[1].x) / 2.0,
            y: (pair[0].y + pair[1].y) / 2.0,
            lo: pair[0].lo.min(pair[1].lo),
            hi: pair[0].hi.max(pair[1].hi),
        })
        .collect();
    if let [.., odd] = slots.as_slice() {
        if slots.len() % 2 == 1 {
            // It came before whatever is waiting: its points go in first.
            let later = std::mem::take(pending);
            let weight = f64::from(stride);
            pending.add(stride, odd.x * weight, odd.y * weight, odd.lo, odd.hi);
            if later.n > 0 {
                pending.add(later.n, later.sum_x, later.sum_y, later.lo, later.hi);
            }
        }
    }
    q.execute(
        "delete from chunk where run = $1 and key = $2",
        &[&run, &key],
    )
    .await?;
    for (no, part) in joined.chunks(L::CHUNK).enumerate() {
        put(q, run, key, no as i32, part, true, false).await?;
    }
    Ok(joined.len() as i32)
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
    fn same_config_same_hash() {
        assert_eq!(hash("{\"a\":1}"), hash("{\"a\":1}"));
        assert_ne!(hash("{\"a\":1}"), hash("{\"a\":2}"));
    }
}
