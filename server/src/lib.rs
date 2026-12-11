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
pub mod board;
pub mod chart;
pub mod db;
pub mod edit;
pub mod limits;
pub mod lines;
pub mod model;
pub mod page;
pub mod read;
pub mod stats;
pub mod view;

use axum::extract::{DefaultBodyLimit, Form, Path, Query, RawQuery, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use db::Db;
use edit::Outcome;
use lines::Error;
use model::Ask;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use view::{Field, Frame};

/// What the service runs with.
pub struct App {
    pub db: Arc<Db>,
    /// The time zone the screens write times in, as Postgres names it: "Europe/Amsterdam".
    pub zone: String,
}

type Shared = State<Arc<App>>;
type FormBody = Form<HashMap<String, String>>;

pub fn app(app: Arc<App>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/lines", post(post_lines))
        .route("/api/p/{project}", patch(patch_project))
        .route("/api/p/{project}/{experiment}", patch(patch_experiment))
        .route("/api/runs/{id}", patch(patch_run))
        .route("/api/kit.css", get(assets::kit))
        .route("/", get(board))
        .route("/.json", get(board_json))
        .route("/p/{project}", get(project))
        .route("/p/{project}/{experiment}", get(experiment))
        .route("/r/{file}", get(run))
        .route("/edit/p/{project}", get(edit_project).post(save_project))
        .route(
            "/edit/p/{project}/{experiment}",
            get(edit_experiment).post(save_experiment),
        )
        .route(
            "/edit/p/{project}/{experiment}/baseline",
            post(save_baseline),
        )
        .route("/edit/r/{id}", get(edit_run).post(save_run))
        .route("/edit/r/{id}/aside", post(save_aside))
        .route("/a/{file}", get(assets::asset))
        .route("/favicon.svg", get(assets::favicon))
        .fallback(|| async { missing() })
        .layer(middleware::from_fn(own_origin))
        .layer(DefaultBodyLimit::max(limits::BATCH_BYTES))
        .with_state(app)
}

/// A browser says where a request comes from. A change is taken only when that is alsoran
/// itself, so no other site a browser has open can write here. Clients that are not browsers
/// send no origin and pass.
async fn own_origin(request: Request, next: Next) -> Response {
    let foreign = {
        let header = |name| {
            request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        foreign(
            request.method(),
            header(header::ORIGIN),
            header(header::HOST),
        )
    };
    if foreign {
        return (
            StatusCode::FORBIDDEN,
            "refused: this request comes from another site\n",
        )
            .into_response();
    }
    next.run(request).await
}

/// True for a request that changes something and says it comes from somewhere else.
pub fn foreign(method: &Method, origin: Option<&str>, host: Option<&str>) -> bool {
    let changes = !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
    let origin = origin.map(|origin| origin.split_once("://").map_or(origin, |(_, host)| host));
    changes && origin.is_some() && origin != host
}

async fn post_lines(State(app): Shared, body: String) -> Response {
    match lines::apply_batch(&app.db, &body).await {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => unavailable(&*error),
    }
}

// ---- changes over the API

fn answered(outcome: Result<Outcome, Error>) -> Response {
    match outcome {
        Ok(Outcome::Done) => Json(json!({"ok": true})).into_response(),
        Ok(Outcome::Missing) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "nothing by that name"})),
        )
            .into_response(),
        Ok(Outcome::Refused(words)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": words})),
        )
            .into_response(),
        Err(error) => unavailable(&*error),
    }
}

fn fields(body: Value) -> Result<serde_json::Map<String, Value>, Response> {
    match body {
        Value::Object(fields) => Ok(fields),
        _ => Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": "send a JSON object of fields"})),
        )
            .into_response()),
    }
}

async fn patch_project(
    State(app): Shared,
    Path(project): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    match fields(body) {
        Ok(body) => answered(edit::project(&app.db, &project, &body).await),
        Err(refusal) => refusal,
    }
}

async fn patch_experiment(
    State(app): Shared,
    Path((project, experiment)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Response {
    match fields(body) {
        Ok(body) => answered(edit::experiment(&app.db, &project, &experiment, &body).await),
        Err(refusal) => refusal,
    }
}

async fn patch_run(
    State(app): Shared,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    match fields(body) {
        Ok(body) => answered(edit::run(&app.db, &id, &body).await),
        Err(refusal) => refusal,
    }
}

// ---- screens

async fn frame(
    app: &App,
    title: &str,
    path: Vec<(String, String)>,
    refresh: bool,
    hover: bool,
) -> Result<Frame, Error> {
    Ok(Frame {
        title: title.to_string(),
        path,
        live: model::live(&app.db).await?,
        refresh,
        hover,
    })
}

async fn board(State(app): Shared) -> Response {
    let found = async {
        let board = board::board(&app.db).await?;
        let frame = frame(&app, "Board", Vec::new(), !board.live.is_empty(), false).await?;
        Ok(view::page(&frame, view::board(&board)).into_response())
    };
    shown(found.await)
}

async fn board_json(State(app): Shared) -> Response {
    shown(
        board::board(&app.db)
            .await
            .map(|board| Json(board).into_response()),
    )
}

async fn project(State(app): Shared, Path(file): Path<String>) -> Response {
    let (name, json) = file
        .strip_suffix(".json")
        .map_or((file.as_str(), false), |n| (n, true));
    let found = async {
        let Some(found) = board::project(&app.db, name).await? else {
            return Ok(missing());
        };
        if json {
            return Ok(Json(found).into_response());
        }
        let running = found.experiments.iter().any(|e| e.running > 0);
        let frame = frame(
            &app,
            name,
            vec![(name.to_string(), format!("/p/{name}"))],
            running,
            false,
        )
        .await?;
        Ok(view::page(&frame, view::project(&found)).into_response())
    };
    shown(found.await)
}

async fn experiment(
    State(app): Shared,
    Path((project, file)): Path<(String, String)>,
    Query(ask): Query<Ask>,
) -> Response {
    let (name, kind) = match (file.strip_suffix(".json"), file.strip_suffix(".md")) {
        (Some(name), _) => (name, "json"),
        (_, Some(name)) => (name, "md"),
        _ => (file.as_str(), "html"),
    };
    let found = async {
        let Some(found) = model::experiment(&app.db, &app.zone, &project, name, &ask).await? else {
            return Ok(missing());
        };
        match kind {
            "json" => return Ok(Json(found).into_response()),
            "md" => {
                let headers = [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")];
                return Ok((headers, view::markdown(&found)).into_response());
            }
            _ => {}
        }
        let title = found
            .title
            .clone()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| found.name.clone());
        let path = vec![
            (project.clone(), format!("/p/{project}")),
            (found.name.clone(), format!("/p/{project}/{name}")),
        ];
        let frame = frame(
            &app,
            &title,
            path,
            found.counts.running > 0,
            found.chart.is_some(),
        )
        .await?;
        Ok(view::page(&frame, view::experiment(&found, &ask)).into_response())
    };
    shown(found.await)
}

/// A run's place in the top bar: its project, its experiment, then its own words.
fn run_path(found: &Value, id: &str) -> (String, Vec<(String, String)>) {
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
    let path = vec![
        (project.clone(), format!("/p/{project}")),
        (experiment.clone(), format!("/p/{project}/{experiment}")),
        (label.clone(), format!("/r/{id}")),
    ];
    (label, path)
}

async fn run(State(app): Shared, Path(file): Path<String>, RawQuery(query): RawQuery) -> Response {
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
        let (label, path) = run_path(&found, id);
        let frame = frame(&app, &label, path, found["status"] == "running", true).await?;
        Ok(view::page(&frame, view::run(&found, &around)).into_response())
    };
    shown(found.await)
}

// ---- the editor: one form for the words of a project, an experiment or a run

const PROJECT_FIELDS: [(&str, &str, usize); 3] = [
    ("title", "Title", limits::TITLE),
    ("note", "Note", limits::NOTE),
    ("page", "Page", limits::PAGE),
];
const EXPERIMENT_FIELDS: [(&str, &str, usize); 4] = [
    ("title", "Title", limits::TITLE),
    ("note", "Note", limits::NOTE),
    ("conclusion", "Conclusion", limits::NOTE),
    ("page", "Page", limits::PAGE),
];
const RUN_FIELDS: [(&str, &str, usize); 1] = [("note", "Note", limits::RUN_NOTE)];

/// The editor's fields, holding what the form sent if there is one, else what is stored.
fn filled(
    spec: &[(&'static str, &'static str, usize)],
    stored: &Value,
    form: Option<&HashMap<String, String>>,
) -> Vec<Field> {
    spec.iter()
        .map(|(name, label, limit)| Field {
            name,
            label,
            limit: *limit,
            value: match form {
                Some(form) => form.get(*name).cloned().unwrap_or_default(),
                None => stored[*name].as_str().unwrap_or_default().to_string(),
            },
        })
        .collect()
}

async fn editor(
    app: &App,
    what: &str,
    back: &str,
    path: Vec<(String, String)>,
    fields: Vec<Field>,
    refused: Option<String>,
) -> Result<Response, Error> {
    let mut path = path;
    path.push(("edit".into(), String::new()));
    let frame = frame(app, &format!("Edit {what}"), path, false, false).await?;
    let status = if refused.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    let body = view::editor(what, back, &fields, refused.as_deref());
    Ok((status, view::page(&frame, body)).into_response())
}

/// After a form: back to the screen, or the editor again with what was typed and why not.
fn saved(outcome: Outcome, back: &str) -> Result<Option<String>, Response> {
    match outcome {
        Outcome::Done => Err(Redirect::to(back).into_response()),
        Outcome::Missing => Err(missing()),
        Outcome::Refused(words) => Ok(Some(words)),
    }
}

async fn project_editor(
    app: &App,
    project: &str,
    form: Option<&HashMap<String, String>>,
    refused: Option<String>,
) -> Result<Response, Error> {
    let Some(found) = board::project(&app.db, project).await? else {
        return Ok(missing());
    };
    let stored = json!({"title": found.title, "note": found.note, "page": found.page});
    let back = format!("/p/{project}");
    let path = vec![(project.to_string(), back.clone())];
    editor(
        app,
        project,
        &back,
        path,
        filled(&PROJECT_FIELDS, &stored, form),
        refused,
    )
    .await
}

async fn edit_project(State(app): Shared, Path(project): Path<String>) -> Response {
    shown(project_editor(&app, &project, None, None).await)
}

async fn save_project(
    State(app): Shared,
    Path(project): Path<String>,
    Form(form): FormBody,
) -> Response {
    let work = async {
        let body = edit::from_form(&form, &["title", "note", "page"]);
        match saved(
            edit::project(&app.db, &project, &body).await?,
            &format!("/p/{project}"),
        ) {
            Ok(refused) => project_editor(&app, &project, Some(&form), refused).await,
            Err(response) => Ok(response),
        }
    };
    shown(work.await)
}

async fn experiment_editor(
    app: &App,
    project: &str,
    name: &str,
    form: Option<&HashMap<String, String>>,
    refused: Option<String>,
) -> Result<Response, Error> {
    let Some(found) = model::experiment(&app.db, &app.zone, project, name, &Ask::default()).await?
    else {
        return Ok(missing());
    };
    let stored = json!({"title": found.title, "note": found.note, "conclusion": found.conclusion, "page": found.page});
    let back = format!("/p/{project}/{name}");
    let path = vec![
        (project.to_string(), format!("/p/{project}")),
        (name.to_string(), back.clone()),
    ];
    editor(
        app,
        name,
        &back,
        path,
        filled(&EXPERIMENT_FIELDS, &stored, form),
        refused,
    )
    .await
}

async fn edit_experiment(
    State(app): Shared,
    Path((project, name)): Path<(String, String)>,
) -> Response {
    shown(experiment_editor(&app, &project, &name, None, None).await)
}

async fn save_experiment(
    State(app): Shared,
    Path((project, name)): Path<(String, String)>,
    Form(form): FormBody,
) -> Response {
    let work = async {
        let body = edit::from_form(&form, &["title", "note", "conclusion", "page"]);
        let outcome = edit::experiment(&app.db, &project, &name, &body).await?;
        match saved(outcome, &format!("/p/{project}/{name}")) {
            Ok(refused) => experiment_editor(&app, &project, &name, Some(&form), refused).await,
            Err(response) => Ok(response),
        }
    };
    shown(work.await)
}

/// One click on a variant row: it becomes the baseline, or the baseline is dropped.
async fn save_baseline(
    State(app): Shared,
    Path((project, name)): Path<(String, String)>,
    Form(form): FormBody,
) -> Response {
    let work = async {
        let baseline = form
            .get("baseline")
            .filter(|b| !b.is_empty())
            .map_or(Value::Null, |b| json!(b));
        let body = json!({ "baseline": baseline });
        let outcome =
            edit::experiment(&app.db, &project, &name, body.as_object().expect("object")).await?;
        // Back to where the click was, sort and all, but never to another site.
        let here = format!("/p/{project}/{name}");
        let back = form
            .get("back")
            .filter(|b| b.starts_with(&here))
            .unwrap_or(&here);
        Ok(match outcome {
            Outcome::Missing => missing(),
            _ => Redirect::to(back).into_response(),
        })
    };
    shown(work.await)
}

async fn run_editor(
    app: &App,
    id: &str,
    form: Option<&HashMap<String, String>>,
    refused: Option<String>,
) -> Result<Response, Error> {
    let Some(found) = read::run_json(&app.db, id, false).await? else {
        return Ok(missing());
    };
    let (label, path) = run_path(&found, id);
    editor(
        app,
        &label,
        &format!("/r/{id}"),
        path,
        filled(&RUN_FIELDS, &found, form),
        refused,
    )
    .await
}

async fn edit_run(State(app): Shared, Path(id): Path<String>) -> Response {
    shown(run_editor(&app, &id, None, None).await)
}

async fn save_run(State(app): Shared, Path(id): Path<String>, Form(form): FormBody) -> Response {
    let work = async {
        let body = edit::from_form(&form, &["note"]);
        match saved(edit::run(&app.db, &id, &body).await?, &format!("/r/{id}")) {
            Ok(refused) => run_editor(&app, &id, Some(&form), refused).await,
            Err(response) => Ok(response),
        }
    };
    shown(work.await)
}

async fn save_aside(State(app): Shared, Path(id): Path<String>, Form(form): FormBody) -> Response {
    let work = async {
        let body = json!({ "set_aside": form.get("aside").is_some_and(|a| a == "1") });
        Ok(
            match edit::run(&app.db, &id, body.as_object().expect("object")).await? {
                Outcome::Missing => missing(),
                _ => Redirect::to(&format!("/r/{id}")).into_response(),
            },
        )
    };
    shown(work.await)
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
