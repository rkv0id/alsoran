//! Changing what people write: titles, notes, conclusions, pages, the baseline, setting a run
//! aside, and fixing names. One set of rules for the API and for the browser's forms.
//! What a run sent as fact (config, numbers, curves, times, state) cannot be changed here.

use crate::db::{Db, Tx, Q};
use crate::limits as L;
use crate::lines::Error;
use serde_json::{Map, Value};
use tokio_postgres::error::SqlState;

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// No such project, experiment or run.
    Missing,
    /// The change breaks a rule; the words say which.
    Refused(String),
}

type Body = Map<String, Value>;
/// None: leave as it is. Some(None): clear it. Some(Some(text)): set it.
type Field = Option<Option<String>>;

fn only(body: &Body, allowed: &[&str]) -> Result<(), String> {
    match body.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "\"{key}\" cannot be set here; these can: {}",
            allowed.join(", ")
        )),
        None => Ok(()),
    }
}

/// A text field: trimmed, counted in characters, empty means cleared.
fn text(body: &Body, key: &str, limit: usize) -> Result<Field, String> {
    match body.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) => {
            let text = text.replace("\r\n", "\n").replace('\0', "");
            let text = text.trim();
            let count = text.chars().count();
            if count > limit {
                return Err(format!("{key} is {count} characters; the limit is {limit}"));
            }
            Ok(Some((!text.is_empty()).then(|| text.to_string())))
        }
        Some(_) => Err(format!("{key} must be text")),
    }
}

/// A new name for a project or an experiment: the characters an address can carry.
fn name(body: &Body) -> Result<Option<String>, String> {
    match body.get("name") {
        None => Ok(None),
        Some(Value::String(name)) => {
            let fits = !name.is_empty()
                && name.len() <= L::NAME
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
            if fits {
                Ok(Some(name.clone()))
            } else {
                Err(format!(
                    "a name is 1 to {} of: letters, digits, dot, dash, underscore",
                    L::NAME
                ))
            }
        }
        Some(_) => Err("name must be text".into()),
    }
}

/// The chart each named curve is drawn in: `{"loss": "losses", "step size": null}`.
fn charts(body: &Body) -> Result<Vec<(String, Option<String>)>, String> {
    let Some(value) = body.get("charts") else {
        return Ok(Vec::new());
    };
    let Value::Object(named) = value else {
        return Err("charts is a set of curve names, each with a chart's name or null".into());
    };
    named
        .iter()
        .map(|(key, chart)| match chart {
            Value::Null => Ok((key.clone(), None)),
            Value::String(name) => {
                let name = name.trim();
                let count = name.chars().count();
                if count > L::KEY {
                    return Err(format!(
                        "a chart's name is {count} characters; the limit is {}",
                        L::KEY
                    ));
                }
                Ok((key.clone(), (!name.is_empty()).then(|| name.to_string())))
            }
            _ => Err(format!("the chart of \"{key}\" must be a name or null")),
        })
        .collect()
}

/// The curves of an experiment and the chart each is drawn in, in the order they came.
pub async fn charted(
    db: &Db,
    project: &str,
    experiment: &str,
) -> Result<Vec<(String, Option<String>)>, Error> {
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let rows = Q::new(&conn.client, &mut conn.cache)
        .query(
            "select m.key, m.chart from metric m join experiment e on e.id = m.experiment \
             join project p on p.id = e.project where p.name = $1 and e.name = $2 \
             and e.deleted is null and p.deleted is null and m.kind = 'curve' order by m.seq",
            &[&project, &experiment],
        )
        .await?;
    Ok(rows.iter().map(|row| (row.get(0), row.get(1))).collect())
}

fn set(field: &Field) -> (bool, Option<&str>) {
    (
        field.is_some(),
        field.as_ref().and_then(|value| value.as_deref()),
    )
}

fn taken(error: &tokio_postgres::Error) -> bool {
    error.code() == Some(&SqlState::UNIQUE_VIOLATION)
}

macro_rules! check {
    ($result:expr) => {
        match $result {
            Ok(value) => value,
            Err(words) => return Ok(Outcome::Refused(words)),
        }
    };
}

pub async fn project(db: &Db, project: &str, body: &Body) -> Result<Outcome, Error> {
    check!(only(body, &["title", "note", "page", "name"]));
    let title = check!(text(body, "title", L::TITLE));
    let note = check!(text(body, "note", L::NOTE));
    let page = check!(text(body, "page", L::PAGE));
    let new_name = check!(name(body));
    let (t, n, p) = (set(&title), set(&note), set(&page));
    let mut guard = db.writer().await?;
    let conn = guard.as_mut().expect("connected");
    let done = Q::new(&conn.client, &mut conn.cache)
        .execute(
            "update project set title = case when $2 then $3 else title end, \
             note = case when $4 then $5 else note end, page = case when $6 then $7 else page end, \
             name = coalesce($8, name) where name = $1 and deleted is null",
            &[&project, &t.0, &t.1, &n.0, &n.1, &p.0, &p.1, &new_name],
        )
        .await;
    match done {
        Ok(0) => Ok(Outcome::Missing),
        Ok(_) => Ok(Outcome::Done),
        Err(error) if taken(&error) => {
            Ok(Outcome::Refused("a project already has that name".into()))
        }
        Err(error) => Err(error.into()),
    }
}

pub async fn experiment(
    db: &Db,
    project: &str,
    experiment: &str,
    body: &Body,
) -> Result<Outcome, Error> {
    check!(only(
        body,
        &[
            "title",
            "note",
            "conclusion",
            "page",
            "baseline",
            "name",
            "charts"
        ]
    ));
    let charts = check!(charts(body));
    let title = check!(text(body, "title", L::TITLE));
    let note = check!(text(body, "note", L::NOTE));
    let conclusion = check!(text(body, "conclusion", L::NOTE));
    let page = check!(text(body, "page", L::PAGE));
    let baseline = check!(text(body, "baseline", L::VARIANT));
    let new_name = check!(name(body));
    let (t, n, c, p, b) = (
        set(&title),
        set(&note),
        set(&conclusion),
        set(&page),
        set(&baseline),
    );

    let mut guard = db.writer().await?;
    let conn = guard.as_mut().expect("connected");
    let tx = conn.client.transaction().await?;
    let mut q = Q::new(&tx, &mut conn.cache);
    let Some(row) = q
        .query_opt(
            "select e.id from experiment e join project p on p.id = e.project \
             where p.name = $1 and e.name = $2 and e.deleted is null and p.deleted is null for update of e",
            &[&project, &experiment],
        )
        .await?
    else {
        return Ok(Outcome::Missing);
    };
    let id: i64 = row.get(0);
    if let Some(variant) = b.1 {
        // The baseline is one of the experiment's own variants.
        let known = q
            .query_opt(
                "select 1 from run where experiment = $1 and variant = $2 and deleted is null limit 1",
                &[&id, &variant],
            )
            .await?;
        if known.is_none() {
            return Ok(Outcome::Refused(format!(
                "no run of this experiment has the variant \"{variant}\""
            )));
        }
    }
    let done = q
        .execute(
            "update experiment set title = case when $2 then $3 else title end, \
             note = case when $4 then $5 else note end, conclusion = case when $6 then $7 else conclusion end, \
             page = case when $8 then $9 else page end, baseline = case when $10 then $11 else baseline end, \
             name = coalesce($12, name) where id = $1",
            &[&id, &t.0, &t.1, &n.0, &n.1, &c.0, &c.1, &p.0, &p.1, &b.0, &b.1, &new_name],
        )
        .await;
    match done {
        Ok(_) => {
            // A chart named here stays, whatever later runs declare. Cleared, the runs decide.
            for (key, chart) in &charts {
                let found = q
                    .execute(
                        "update metric set chart = $3::text, chart_set = $3::text is not null \
                         where experiment = $1 and key = $2 and kind in ('curve', 'declared')",
                        &[&id, key, chart],
                    )
                    .await?;
                if found == 0 {
                    return Ok(Outcome::Refused(format!(
                        "no curve of this experiment is called \"{key}\""
                    )));
                }
            }
            tx.commit().await?;
            Ok(Outcome::Done)
        }
        Err(error) if taken(&error) => Ok(Outcome::Refused(
            "an experiment of this project already has that name".into(),
        )),
        Err(error) => Err(error.into()),
    }
}

pub async fn run(db: &Db, id: &str, body: &Body) -> Result<Outcome, Error> {
    check!(only(
        body,
        &["note", "set_aside", "variant", "repeat", "experiment"]
    ));
    let note = check!(text(body, "note", L::RUN_NOTE));
    let variant = check!(text(body, "variant", L::VARIANT));
    let aside = match body.get("set_aside") {
        None => None,
        Some(Value::Bool(aside)) => Some(*aside),
        Some(_) => return Ok(Outcome::Refused("set_aside must be true or false".into())),
    };
    let repeat = match body.get("repeat") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value @ Value::Object(keys))
            if keys.len() <= L::REPEAT_KEYS && value.to_string().len() <= L::REPEAT_BYTES =>
        {
            Some(Some(value.clone()))
        }
        Some(_) => {
            let words = format!(
                "repeat is a set of at most {} keys and {} bytes, or null",
                L::REPEAT_KEYS,
                L::REPEAT_BYTES
            );
            return Ok(Outcome::Refused(words));
        }
    };
    let target = match body.get("experiment") {
        None => None,
        Some(Value::String(_)) => {
            let mut as_name = Body::new();
            as_name.insert("name".into(), body["experiment"].clone());
            check!(name(&as_name))
        }
        Some(_) => {
            return Ok(Outcome::Refused(
                "experiment must be the name of one in the same project".into(),
            ))
        }
    };
    if variant == Some(None) {
        return Ok(Outcome::Refused("a run always has a variant".into()));
    }
    let (n, v) = (set(&note), set(&variant));
    let (r, repeat) = (repeat.is_some(), repeat.flatten());

    let mut guard = db.writer().await?;
    let conn = guard.as_mut().expect("connected");
    let tx = conn.client.transaction().await?;
    let mut q = Q::new(&tx, &mut conn.cache);
    let Some(row) = q
        .query_opt(
            "select experiment from run where id = $1 and deleted is null for update",
            &[&id],
        )
        .await?
    else {
        return Ok(Outcome::Missing);
    };
    if let Some(target) = &target {
        moved(&mut q, id, row.get(0), target).await?;
    }
    q.execute(
        "update run set note = case when $2 then $3 else note end, set_aside = coalesce($4, set_aside), \
         variant = coalesce($5, variant), repeat = case when $6 then $7 else repeat end where id = $1",
        &[&id, &n.0, &n.1, &aside, &v.1, &r, &repeat],
    )
    .await?;
    tx.commit().await?;
    Ok(Outcome::Done)
}

/// Moves a run to another experiment of its project, made if new. Its metrics go with it.
async fn moved(q: &mut Tx<'_, '_>, id: &str, from: i64, target: &str) -> Result<(), Error> {
    let to: i64 = q
        .query_one(
            "insert into experiment (project, name) select project, $2 from experiment where id = $1 \
             on conflict (project, name) do update set name = excluded.name returning id",
            &[&from, &target],
        )
        .await?
        .get(0);
    if to == from {
        return Ok(());
    }
    q.execute(
        "insert into metric (experiment, key, kind, seq, unit, x_label, summary, read_at, chart, chart_set) \
         select $2, m.key, m.kind, (select count(*)::int from metric where experiment = $2) + \
         row_number() over (order by m.seq)::int - 1, m.unit, m.x_label, m.summary, m.read_at, \
         m.chart, m.chart_set \
         from metric m where m.experiment = $1 and (exists (select 1 from number n where n.run = $3 and n.key = m.key) \
         or exists (select 1 from curve c where c.run = $3 and c.key = m.key)) \
         on conflict (experiment, key) do nothing",
        &[&from, &to, &id],
    )
    .await?;
    q.execute("update run set experiment = $2 where id = $1", &[&id, &to])
        .await?;
    Ok(())
}

/// What an editor form holds: every field as text, empty for none.
pub fn from_form(form: &std::collections::HashMap<String, String>, fields: &[&str]) -> Body {
    fields
        .iter()
        .filter_map(|field| {
            form.get(*field)
                .map(|value| ((*field).to_string(), Value::String(value.clone())))
        })
        .collect()
}
