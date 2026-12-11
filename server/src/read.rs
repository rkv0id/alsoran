//! JSON out: one run with its numbers and curves.

use crate::db::{Db, Q};
use crate::lines::Error;
use serde_json::{json, Map, Value};

/// A stored time, to the millisecond: it is kept in four bytes, which is that fine for the
/// first few hours of a run and fine enough after.
fn milli(t: f32) -> f64 {
    (f64::from(t) * 1000.0).round() / 1000.0
}

pub async fn run_json(db: &Db, id: &str, with_points: bool) -> Result<Option<Value>, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut client = Q::new(&conn.client, &mut conn.cache);
    let Some(r) = client
        .query_opt(
            concat!(
                "select r.id, p.name, e.name, r.variant, r.repeat, ",
                status_sql!(),
                ", r.reason, \
             extract(epoch from r.started)::float8, extract(epoch from r.ended)::float8, \
             extract(epoch from r.last_seen)::float8, r.next_line, r.host, r.env, r.commit_id, \
             r.dirty, r.command, r.data_version, r.config, r.config_hash, r.note, r.set_aside, \
             r.refused \
             from run r join experiment e on e.id = r.experiment join project p on p.id = e.project \
             where r.id = $1 and r.deleted is null"
            ),
            &[&id],
        )
        .await?
    else {
        return Ok(None);
    };

    let mut numbers = Map::new();
    for row in client
        .query(
            "select key, value from number where run = $1 order by key",
            &[&id],
        )
        .await?
    {
        numbers.insert(row.get(0), json!(row.get::<_, f64>(1)));
    }

    // A long curve is kept as stretches: xs and ys are then each stretch's middle and mean,
    // lo and hi its lowest and highest, counts how many points it stands for. A curve that
    // is whole has none of the three. ts is each one's time since the run started.
    struct Curve {
        old: i32,
        timed: bool,
        thinned: bool,
        xs: Vec<f64>,
        ys: Vec<f64>,
        lo: Vec<f64>,
        hi: Vec<f64>,
        ts: Vec<f64>,
        counts: Vec<i32>,
    }
    let mut curves = Map::new();
    let mut kept: Vec<(String, Curve, Option<[f64; 6]>)> = Vec::new();
    for row in client
        .query(
            "select key, n, vlast, vmin, vmax, stride, pn, px, py, plo, phi, pt, timed, seen \
             from curve where run = $1 order by key",
            &[&id],
        )
        .await?
    {
        let pending: i32 = row.get(6);
        curves.insert(
            row.get(0),
            json!({
                "points": row.get::<_, i32>(1) + i32::from(pending > 0),
                "sent": row.get::<_, i64>(13),
                "last": row.get::<_, Option<f64>>(2),
                "min": row.get::<_, Option<f64>>(3),
                "max": row.get::<_, Option<f64>>(4),
            }),
        );
        // The stretch that is not full yet closes the curve.
        let n = f64::from(pending);
        let waiting = (pending > 0).then(|| {
            [
                row.get::<_, f64>(7) / n,
                row.get::<_, f64>(8) / n,
                row.get::<_, Option<f64>>(9).unwrap_or(0.0),
                row.get::<_, Option<f64>>(10).unwrap_or(0.0),
                row.get::<_, f64>(11) / n,
                n,
            ]
        });
        kept.push((
            row.get(0),
            Curve {
                old: row.get(5),
                timed: row.get(12),
                thinned: false,
                xs: Vec::new(),
                ys: Vec::new(),
                lo: Vec::new(),
                hi: Vec::new(),
                ts: Vec::new(),
                counts: Vec::new(),
            },
            waiting,
        ));
    }

    let mut dists = Map::new();
    for row in client
        .query(
            "select key, n, seen from dist where run = $1 order by key",
            &[&id],
        )
        .await?
    {
        dists.insert(
            row.get(0),
            json!({"snapshots": row.get::<_, i32>(1), "sent": row.get::<_, i64>(2)}),
        );
    }

    if with_points {
        for row in client
            .query(
                "select key, xs, ys, lo, hi, ts, every from chunk where run = $1 order by key, no",
                &[&id],
            )
            .await?
        {
            let key: String = row.get(0);
            let Ok(at) = kept.binary_search_by(|(k, _, _)| k.as_str().cmp(&key)) else {
                continue;
            };
            let curve = &mut kept[at].1;
            let (xs, ys): (Vec<f64>, Vec<f64>) = (row.get(1), row.get(2));
            let len = xs.len().min(ys.len());
            // A chunk from before 0.2 says nothing of its own: the curve's stride counts,
            // and without a range each point is its own lowest and highest.
            let every = row.get::<_, Option<i32>>(6).unwrap_or(curve.old);
            let lo: Option<Vec<f64>> = row.get(3);
            let hi: Option<Vec<f64>> = row.get(4);
            let ts: Option<Vec<f32>> = row.get(5);
            curve.thinned |= every > 1;
            for (i, y) in ys.iter().enumerate().take(len) {
                let (lo, hi) = (lo.as_ref(), hi.as_ref());
                curve
                    .lo
                    .push(lo.and_then(|v| v.get(i)).copied().unwrap_or(*y));
                curve
                    .hi
                    .push(hi.and_then(|v| v.get(i)).copied().unwrap_or(*y));
                match ts.as_ref().and_then(|v| v.get(i)) {
                    Some(t) => curve.ts.push(milli(*t)),
                    None => curve.timed = false,
                }
            }
            curve.counts.extend(std::iter::repeat_n(every, len));
            curve.xs.extend_from_slice(&xs[..len]);
            curve.ys.extend_from_slice(&ys[..len]);
        }
        for (key, mut curve, waiting) in kept {
            if let Some([x, y, lo, hi, t, n]) = waiting {
                curve.xs.push(x);
                curve.ys.push(y);
                curve.lo.push(lo);
                curve.hi.push(hi);
                curve.ts.push(t);
                curve.counts.push(n as i32);
                curve.thinned |= n > 1.0;
            }
            let Some(Value::Object(out)) = curves.get_mut(&key) else {
                continue;
            };
            out.insert("xs".into(), json!(curve.xs));
            out.insert("ys".into(), json!(curve.ys));
            if curve.thinned {
                out.insert("lo".into(), json!(curve.lo));
                out.insert("hi".into(), json!(curve.hi));
                out.insert("counts".into(), json!(curve.counts));
            }
            if curve.timed && curve.ts.len() == curve.xs.len() {
                out.insert("ts".into(), json!(curve.ts));
            }
        }

        // A distribution: one entry a kept snapshot. `every` says how many snapshots sent
        // each one stands for; its bins are equal, between its lo and its hi.
        let mut rows: std::collections::BTreeMap<String, Vec<tokio_postgres::Row>> =
            std::collections::BTreeMap::new();
        for row in client
            .query(
                "select key, x, at, every, count, lo, hi, mean, bins from snapshot \
                 where run = $1 order by key, no",
                &[&id],
            )
            .await?
        {
            rows.entry(row.get(0)).or_default().push(row);
        }
        for (key, rows) in rows {
            let Some(Value::Object(out)) = dists.get_mut(&key) else {
                continue;
            };
            let column = |i: usize| -> Vec<f64> { rows.iter().map(|r| r.get(i)).collect() };
            let ts: Vec<Option<f32>> = rows.iter().map(|r| r.get(2)).collect();
            out.insert("xs".into(), json!(column(1)));
            if ts.iter().all(Option::is_some) {
                let ts: Vec<f64> = ts.into_iter().flatten().map(milli).collect();
                out.insert("ts".into(), json!(ts));
            }
            let every: Vec<i32> = rows.iter().map(|r| r.get(3)).collect();
            out.insert("every".into(), json!(every));
            out.insert("count".into(), json!(column(4)));
            out.insert("lo".into(), json!(column(5)));
            out.insert("hi".into(), json!(column(6)));
            out.insert("mean".into(), json!(column(7)));
            let bins: Vec<Vec<f32>> = rows.iter().map(|r| r.get(8)).collect();
            out.insert("bins".into(), json!(bins));
        }
    }

    Ok(Some(json!({
        "id": r.get::<_, String>(0),
        "project": r.get::<_, String>(1),
        "experiment": r.get::<_, String>(2),
        "variant": r.get::<_, String>(3),
        "repeat": r.get::<_, Option<Value>>(4),
        "status": r.get::<_, String>(5),
        "reason": r.get::<_, Option<String>>(6),
        "started": r.get::<_, Option<f64>>(7),
        "ended": r.get::<_, Option<f64>>(8),
        "last_seen": r.get::<_, Option<f64>>(9),
        "lines": r.get::<_, i64>(10),
        "host": r.get::<_, Option<String>>(11),
        "env": r.get::<_, Option<Value>>(12),
        "commit": r.get::<_, Option<String>>(13),
        "dirty": r.get::<_, Option<bool>>(14),
        "command": r.get::<_, Option<String>>(15),
        "data": r.get::<_, Option<String>>(16),
        "config": r.get::<_, Option<Value>>(17),
        "config_hash": r.get::<_, Option<String>>(18),
        "note": r.get::<_, Option<String>>(19),
        "set_aside": r.get::<_, bool>(20),
        "refused": r.get::<_, i32>(21),
        "numbers": numbers,
        "curves": curves,
        "dists": dists,
    })))
}
