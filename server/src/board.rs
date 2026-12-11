//! The board and a project: what is running, what needs a look, what was learned.

use crate::db::{Db, Q};
use crate::lines::Error;
use crate::model::{self, Listed};
use serde::Serialize;
use serde_json::Value;

/// An experiment with runs still running.
#[derive(Debug, Serialize)]
pub struct Live {
    pub project: String,
    pub name: String,
    pub title: Option<String>,
    pub note: Option<String>,
    /// One per run, oldest first: finished, running, silent or failed.
    pub marks: Vec<String>,
    pub hosts: Vec<String>,
    /// How long the oldest running run has been going.
    pub seconds: f64,
    /// Seconds since a running run last said anything.
    pub beat: f64,
    /// Seconds since the quietest silent run was last heard, if one is silent.
    pub quiet: Option<f64>,
}

/// A silent or failed run nobody has dealt with yet.
#[derive(Debug, Serialize)]
pub struct Look {
    pub id: String,
    pub status: String,
    pub variant: String,
    pub label: String,
    pub project: String,
    pub experiment: String,
    pub host: Option<String>,
    pub reason: Option<String>,
    pub since: f64,
}

#[derive(Debug, Serialize)]
pub struct ProjectRow {
    pub name: String,
    pub title: Option<String>,
    pub note: Option<String>,
    pub experiments: i64,
    pub runs: i64,
    pub quiet: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct Board {
    pub live: Vec<Live>,
    pub looks: Vec<Look>,
    pub experiments: Vec<Listed>,
    pub projects: Vec<ProjectRow>,
    /// Postgres and files together. Filled in for the screen; the storage answer has the detail.
    pub stored_bytes: i64,
}

pub async fn board(db: &Db) -> Result<Board, Error> {
    let experiments = model::list(db, None).await?;
    let mut guard = db.reader().await?;
    let conn = guard.as_mut().expect("connected");
    let mut q = Q::new(&conn.client, &mut conn.cache);

    let mut live: Vec<(i64, Live)> = Vec::new();
    for r in q
        .query(
            concat!(
                "select e.id, p.name, e.name, e.title, e.note, ",
                status_sql!(),
                ", r.host, extract(epoch from now() - r.started)::float8, \
                 extract(epoch from now() - r.last_seen)::float8 \
                 from run r join experiment e on e.id = r.experiment join project p on p.id = e.project \
                 where r.deleted is null and e.deleted is null and p.deleted is null and not r.set_aside \
                 and r.experiment in (select experiment from run where deleted is null and status = 'running') \
                 order by e.id, r.started, r.id"
            ),
            &[],
        )
        .await?
    {
        let id: i64 = r.get(0);
        if live.last().is_none_or(|(last, _)| *last != id) {
            let fresh = Live {
                project: r.get(1),
                name: r.get(2),
                title: r.get(3),
                note: r.get(4),
                marks: Vec::new(),
                hosts: Vec::new(),
                seconds: 0.0,
                beat: f64::INFINITY,
                quiet: None,
            };
            live.push((id, fresh));
        }
        let entry = &mut live.last_mut().expect("just pushed").1;
        let status: String = r.get(5);
        let (age, heard): (Option<f64>, Option<f64>) = (r.get(7), r.get(8));
        match status.as_str() {
            "running" => {
                entry.seconds = entry.seconds.max(age.unwrap_or(0.0));
                entry.beat = entry.beat.min(heard.unwrap_or(0.0));
                if let Some(host) = r.get::<_, Option<String>>(6).filter(|h| !entry.hosts.contains(h)) {
                    entry.hosts.push(host);
                }
            }
            "silent" => entry.quiet = Some(entry.quiet.unwrap_or(0.0).max(heard.unwrap_or(0.0))),
            _ => {}
        }
        entry.marks.push(status);
    }
    let mut live: Vec<Live> = live
        .into_iter()
        .map(|(_, l)| l)
        .filter(|l| l.beat.is_finite())
        .collect();
    live.sort_by(|a, b| a.beat.total_cmp(&b.beat));

    let looks = q
        .query(
            concat!(
                "select r.id, s.status, r.variant, r.repeat, p.name, e.name, r.host, r.reason, \
                 extract(epoch from now() - coalesce(r.ended, r.last_seen))::float8 \
                 from run r join experiment e on e.id = r.experiment join project p on p.id = e.project \
                 cross join lateral (select ",
                status_sql!(),
                " as status) s \
                 where r.deleted is null and e.deleted is null and p.deleted is null and not r.set_aside \
                 and s.status in ('failed', 'silent') and coalesce(r.ended, r.last_seen) > now() - interval '7 days' \
                 and not exists (select 1 from run f where f.experiment = r.experiment and f.variant = r.variant \
                 and f.repeat = r.repeat and f.status = 'finished' and not f.set_aside and f.deleted is null \
                 and f.started >= r.started and f.id <> r.id) \
                 order by coalesce(r.ended, r.last_seen) desc limit 12"
            ),
            &[],
        )
        .await?
        .iter()
        .map(|r| Look {
            id: r.get(0),
            status: r.get(1),
            variant: r.get(2),
            label: model::words(r.get::<_, Option<Value>>(3).as_ref()),
            project: r.get(4),
            experiment: r.get(5),
            host: r.get(6),
            reason: r.get(7),
            since: r.get::<_, Option<f64>>(8).unwrap_or(0.0),
        })
        .collect();

    let projects = q
        .query(
            "select p.name, p.title, p.note, count(distinct e.id), count(r.id), \
             extract(epoch from now() - max(r.last_seen))::float8 \
             from project p left join experiment e on e.project = p.id and e.deleted is null \
             left join run r on r.experiment = e.id and r.deleted is null \
             where p.deleted is null group by p.id order by max(r.last_seen) desc nulls last, p.name",
            &[],
        )
        .await?
        .iter()
        .map(|r| ProjectRow {
            name: r.get(0),
            title: r.get(1),
            note: r.get(2),
            experiments: r.get(3),
            runs: r.get(4),
            quiet: r.get(5),
        })
        .collect();

    Ok(Board {
        live,
        looks,
        experiments,
        projects,
        stored_bytes: 0,
    })
}

#[derive(Debug, Serialize)]
pub struct Project {
    pub name: String,
    pub title: Option<String>,
    pub note: Option<String>,
    pub page: Option<String>,
    pub runs: i64,
    pub experiments: Vec<Listed>,
}

pub async fn project(db: &Db, name: &str) -> Result<Option<Project>, Error> {
    let row = {
        let mut guard = db.reader().await?;
        let conn = guard.as_mut().expect("connected");
        Q::new(&conn.client, &mut conn.cache)
            .query_opt(
                "select title, note, page from project where name = $1 and deleted is null",
                &[&name],
            )
            .await?
    };
    let Some(row) = row else {
        return Ok(None);
    };
    let experiments = model::list(db, Some(name)).await?;
    Ok(Some(Project {
        name: name.to_string(),
        title: row.get(0),
        note: row.get(1),
        page: row.get(2),
        runs: experiments.iter().map(|e| e.runs).sum(),
        experiments,
    }))
}
