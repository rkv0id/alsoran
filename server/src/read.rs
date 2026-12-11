//! JSON out: one run with its numbers and curves.

use crate::db::{Db, Q};
use crate::lines::Error;
use serde_json::{json, Map, Value};

/// A stored time, to the millisecond: it is kept in four bytes, which is that fine for the
/// first few hours of a run and fine enough after.
fn milli(t: f32) -> f64 {
    (f64::from(t) * 1000.0).round() / 1000.0
}

/// One run without its points: what it is, its numbers, and what each curve and each
/// distribution holds.
pub async fn run_json(db: &Db, id: &str) -> Result<Option<Value>, Error> {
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

    let mut curves = Map::new();
    for row in client
        .query(
            "select key, n, vlast, vmin, vmax, pn, seen from curve where run = $1 order by key",
            &[&id],
        )
        .await?
    {
        curves.insert(
            row.get(0),
            json!({
                "points": row.get::<_, i32>(1) + i32::from(row.get::<_, i32>(5) > 0),
                "sent": row.get::<_, i64>(6),
                "last": row.get::<_, Option<f64>>(2),
                "min": row.get::<_, Option<f64>>(3),
                "max": row.get::<_, Option<f64>>(4),
            }),
        );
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

/// The points of one curve as they are kept. A long curve is kept as stretches: `xs` and `ys`
/// are then each stretch's middle and mean, `lo` and `hi` its lowest and highest, `counts`
/// how many points it stands for. A curve that is whole has none of the three. `ts` is each
/// one's time since the run started, when every point came with one.
#[derive(Default, serde::Serialize)]
pub struct Curve {
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lo: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hi: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub counts: Vec<i32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ts: Vec<f64>,
}

impl Curve {
    /// How many points the place at `i` stands for.
    pub fn count(&self, i: usize) -> f64 {
        self.counts.get(i).map_or(1.0, |n| f64::from(*n))
    }
}

/// The kept snapshots of one distribution. `every` says how many snapshots sent each one
/// stands for; its bins are equal, between its `lo` and its `hi`.
#[derive(Default, serde::Serialize)]
pub struct Dist {
    pub xs: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ts: Vec<f64>,
    pub every: Vec<i32>,
    pub count: Vec<f64>,
    pub lo: Vec<f64>,
    pub hi: Vec<f64>,
    pub mean: Vec<f64>,
    pub bins: Vec<Vec<f32>>,
}

/// Every point of a run, by curve and by distribution. Plain numbers in plain lists: a long
/// run costs what its numbers weigh and no more.
#[derive(Default)]
pub struct Points {
    pub curves: std::collections::BTreeMap<String, Curve>,
    pub dists: std::collections::BTreeMap<String, Dist>,
}

pub async fn points(db: &Db, id: &str) -> Result<Points, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut client = Q::new(&conn.client, &mut conn.cache);
    let mut out = Points::default();

    // What each curve says of itself: the stride of chunks kept before 0.2, whether it has
    // times, and the stretch that is not full yet.
    struct Own {
        old: i32,
        timed: bool,
        thinned: bool,
        waiting: Option<[f64; 6]>,
    }
    let mut own = std::collections::BTreeMap::new();
    for row in client
        .query(
            "select key, stride, timed, pn, px, py, plo, phi, pt from curve \
             where run = $1 order by key",
            &[&id],
        )
        .await?
    {
        let pending: i32 = row.get(3);
        let n = f64::from(pending);
        own.insert(
            row.get::<_, String>(0),
            Own {
                old: row.get(1),
                timed: row.get(2),
                thinned: false,
                waiting: (pending > 0).then(|| {
                    [
                        row.get::<_, f64>(4) / n,
                        row.get::<_, f64>(5) / n,
                        row.get::<_, Option<f64>>(6).unwrap_or(0.0),
                        row.get::<_, Option<f64>>(7).unwrap_or(0.0),
                        row.get::<_, f64>(8) / n,
                        n,
                    ]
                }),
            },
        );
        out.curves.insert(row.get(0), Curve::default());
    }
    for row in client
        .query(
            "select key, xs, ys, lo, hi, ts, every from chunk where run = $1 order by key, no",
            &[&id],
        )
        .await?
    {
        let key: String = row.get(0);
        let (Some(curve), Some(own)) = (out.curves.get_mut(&key), own.get_mut(&key)) else {
            continue;
        };
        let (xs, ys): (Vec<f64>, Vec<f64>) = (row.get(1), row.get(2));
        let len = xs.len().min(ys.len());
        // A chunk from before 0.2 says nothing of its own: the curve's stride counts, and
        // without a range each point is its own lowest and highest.
        let every = row.get::<_, Option<i32>>(6).unwrap_or(own.old);
        let lo: Option<Vec<f64>> = row.get(3);
        let hi: Option<Vec<f64>> = row.get(4);
        let ts: Option<Vec<f32>> = row.get(5);
        own.thinned |= every > 1;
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
                None => own.timed = false,
            }
        }
        curve.counts.extend(std::iter::repeat_n(every, len));
        curve.xs.extend_from_slice(&xs[..len]);
        curve.ys.extend_from_slice(&ys[..len]);
    }
    for (key, own) in own {
        let Some(curve) = out.curves.get_mut(&key) else {
            continue;
        };
        // The stretch that is not full yet closes the curve.
        let mut thinned = own.thinned;
        if let Some([x, y, lo, hi, t, n]) = own.waiting {
            curve.xs.push(x);
            curve.ys.push(y);
            curve.lo.push(lo);
            curve.hi.push(hi);
            curve.ts.push(t);
            curve.counts.push(n as i32);
            thinned |= n > 1.0;
        }
        if !thinned {
            (curve.lo, curve.hi, curve.counts) = (Vec::new(), Vec::new(), Vec::new());
        }
        if !own.timed || curve.ts.len() != curve.xs.len() {
            curve.ts = Vec::new();
        }
    }

    for row in client
        .query(
            "select key, x, at, every, count, lo, hi, mean, bins from snapshot \
             where run = $1 order by key, no",
            &[&id],
        )
        .await?
    {
        let dist = out.dists.entry(row.get(0)).or_default();
        // One snapshot without its time, and the distribution has no time axis.
        match row.get::<_, Option<f32>>(2) {
            Some(t) if dist.ts.len() == dist.xs.len() => dist.ts.push(milli(t)),
            _ => dist.ts = Vec::new(),
        }
        dist.xs.push(row.get(1));
        dist.every.push(row.get(3));
        dist.count.push(row.get(4));
        dist.lo.push(row.get(5));
        dist.hi.push(row.get(6));
        dist.mean.push(row.get(7));
        dist.bins.push(row.get(8));
    }
    for dist in out.dists.values_mut() {
        if dist.ts.len() != dist.xs.len() {
            dist.ts = Vec::new();
        }
    }
    Ok(out)
}

/// A run and its points as one JSON text: each curve and each distribution with its lists
/// beside what the run says of it. The lists are written straight out, never built as a tree.
pub fn whole(run: &Value, points: &Points) -> Result<String, Error> {
    use serde::ser::{SerializeMap, Serializer};
    struct With<'a, T>(&'a Value, Option<&'a T>);
    impl<T: serde::Serialize> serde::Serialize for With<'_, T> {
        fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
            #[derive(serde::Serialize)]
            struct Both<'a, T> {
                #[serde(flatten)]
                said: &'a Value,
                #[serde(flatten)]
                lists: Option<&'a T>,
            }
            Both {
                said: self.0,
                lists: self.1,
            }
            .serialize(to)
        }
    }
    struct Run<'a>(&'a Value, &'a Points);
    impl serde::Serialize for Run<'_> {
        fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
            let mut map = to.serialize_map(None)?;
            for (name, value) in self.0.as_object().into_iter().flatten() {
                match (name.as_str(), value.as_object()) {
                    ("curves", Some(curves)) => map.serialize_entry(
                        name,
                        &curves
                            .iter()
                            .map(|(key, said)| (key, With(said, self.1.curves.get(key))))
                            .collect::<std::collections::BTreeMap<_, _>>(),
                    )?,
                    ("dists", Some(dists)) => map.serialize_entry(
                        name,
                        &dists
                            .iter()
                            .map(|(key, said)| (key, With(said, self.1.dists.get(key))))
                            .collect::<std::collections::BTreeMap<_, _>>(),
                    )?,
                    _ => map.serialize_entry(name, value)?,
                }
            }
            map.end()
        }
    }
    Ok(serde_json::to_string(&Run(run, points))?)
}
