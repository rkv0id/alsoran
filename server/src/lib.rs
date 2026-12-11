//! alsoran: a very light experiment tracker for a homelab.

/// A run's state as a screen shows it. A running run that has said nothing for its window
/// (five minutes unless it set its own, never if it turned beats off) reads as silent.
macro_rules! status_sql {
    () => {
        "case when r.status = 'running' and r.beats and now() - r.last_seen > \
         make_interval(secs => coalesce(r.silent_after, 300)::float8) then 'silent' else r.status end"
    };
}

pub mod assets;
pub mod chart;
pub mod db;
pub mod limits;
pub mod lines;
pub mod model;
pub mod read;
pub mod stats;
pub mod view;

use axum::extract::{DefaultBodyLimit, Path, Query, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use db::Db;
use lines::Error;
use model::Ask;
use std::sync::Arc;
use view::Frame;

/// What the service runs with.
pub struct App {
    pub db: Arc<Db>,
    /// The time zone the screens write times in, as Postgres names it: "Europe/Amsterdam".
    pub zone: String,
}

pub fn app(app: Arc<App>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/lines", post(post_lines))
        .route("/", get(board))
        .route("/p/{project}", get(project))
        .route("/p/{project}/{experiment}", get(experiment))
        .route("/r/{file}", get(run))
        .route("/a/{file}", get(assets::asset))
        .route("/favicon.svg", get(assets::favicon))
        .fallback(|| async { (StatusCode::NOT_FOUND, view::missing_page()) })
        .layer(DefaultBodyLimit::max(limits::BATCH_BYTES))
        .with_state(app)
}

async fn post_lines(State(app): State<Arc<App>>, body: String) -> Response {
    match lines::apply_batch(&app.db, &body).await {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => unavailable(&*error),
    }
}

/// Every experiment, the latest first. The board proper comes with step 4.
async fn board(State(app): State<Arc<App>>) -> Response {
    shown(listing(&app, None).await)
}

async fn project(State(app): State<Arc<App>>, Path(file): Path<String>) -> Response {
    shown(listing(&app, Some(&file)).await)
}

async fn listing(app: &App, file: Option<&str>) -> Result<Response, Error> {
    let (project, json) =
        match file.map(|f| f.strip_suffix(".json").map_or((f, false), |p| (p, true))) {
            Some((project, json)) => (Some(project), json),
            None => (None, false),
        };
    let rows = model::list(&app.db, project).await?;
    if json {
        return Ok(Json(rows).into_response());
    }
    let frame = Frame {
        title: project.unwrap_or("Experiments").to_string(),
        path: project
            .map(|p| (p.to_string(), format!("/p/{p}")))
            .into_iter()
            .collect(),
        live: model::live(&app.db).await?,
        refresh: rows.iter().any(|row| row.running > 0),
    };
    let status = if project.is_some() && rows.is_empty() {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::OK
    };
    let body = view::list(project.unwrap_or("Experiments"), &rows, project.is_none());
    Ok((status, view::page(&frame, body)).into_response())
}

async fn experiment(
    State(app): State<Arc<App>>,
    Path((project, file)): Path<(String, String)>,
    Query(ask): Query<Ask>,
) -> Response {
    let (name, json) = file
        .strip_suffix(".json")
        .map_or((file.as_str(), false), |n| (n, true));
    let found = async {
        let Some(found) = model::experiment(&app.db, &app.zone, &project, name, &ask).await? else {
            return Ok(missing());
        };
        if json {
            return Ok(Json(found).into_response());
        }
        let frame = Frame {
            title: found
                .title
                .clone()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| found.name.clone()),
            path: vec![
                (project.clone(), format!("/p/{project}")),
                (found.name.clone(), format!("/p/{project}/{name}")),
            ],
            live: model::live(&app.db).await?,
            refresh: found.counts.running > 0,
        };
        Ok(view::page(&frame, view::experiment(&found, &ask)).into_response())
    };
    shown(found.await)
}

async fn run(
    State(app): State<Arc<App>>,
    Path(file): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let (id, json) = file
        .strip_suffix(".json")
        .map_or((file.as_str(), false), |id| (id, true));
    let with_points = !json || query.is_some_and(|q| q.split('&').any(|part| part == "points=1"));
    let found = async {
        let Some(found) = read::run_json(&app.db, id, with_points).await? else {
            return Ok(missing());
        };
        if json {
            return Ok(Json(found).into_response());
        }
        let Some(around) = model::around(&app.db, &app.zone, id).await? else {
            return Ok(missing());
        };
        let text = |key: &str| found[key].as_str().unwrap_or_default().to_string();
        let (project, experiment) = (text("project"), text("experiment"));
        let label = [
            text("variant"),
            model::words(Some(&found["repeat"]).filter(|r| !r.is_null())),
        ];
        let label = label
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let frame = Frame {
            title: label.clone(),
            path: vec![
                (project.clone(), format!("/p/{project}")),
                (experiment.clone(), format!("/p/{project}/{experiment}")),
                (label, format!("/r/{id}")),
            ],
            live: model::live(&app.db).await?,
            refresh: found["status"] == "running",
        };
        Ok(view::page(&frame, view::run(&found, &around)).into_response())
    };
    shown(found.await)
}

fn missing() -> Response {
    (StatusCode::NOT_FOUND, view::missing_page()).into_response()
}

fn shown(result: Result<Response, Error>) -> Response {
    result.unwrap_or_else(|error| unavailable(&*error))
}

/// The database is away or refused the work. The client keeps its lines and tries again.
fn unavailable(error: &(dyn std::error::Error + Send + Sync)) -> Response {
    eprintln!("alsoran: {error}");
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}
