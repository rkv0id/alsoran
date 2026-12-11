//! JSON out: one run with its numbers and curves.

use crate::db::{Db, Q};
use crate::lines::Error;
use serde_json::{json, Map, Value};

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

    let mut curves = Map::new();
    for row in client
        .query(
            "select key, n, vlast, vmin, vmax from curve where run = $1 order by key",
            &[&id],
        )
        .await?
    {
        curves.insert(
            row.get(0),
            json!({
                "points": row.get::<_, i32>(1),
                "last": row.get::<_, Option<f64>>(2),
                "min": row.get::<_, Option<f64>>(3),
                "max": row.get::<_, Option<f64>>(4),
            }),
        );
    }
    if with_points {
        for row in client
            .query(
                "select key, xs, ys from chunk where run = $1 order by key, no",
                &[&id],
            )
            .await?
        {
            let key: String = row.get(0);
            let Some(Value::Object(curve)) = curves.get_mut(&key) else {
                continue;
            };
            for (field, column) in [("xs", 1), ("ys", 2)] {
                let part: Vec<f64> = row.get(column);
                match curve.entry(field).or_insert_with(|| json!([])) {
                    Value::Array(all) => all.extend(part.into_iter().map(|v| json!(v))),
                    _ => unreachable!(),
                }
            }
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
    })))
}
