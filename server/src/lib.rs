//! alsoran: a very light experiment tracker for a homelab.

pub mod db;
pub mod limits;
pub mod lines;
pub mod read;

use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use db::Db;
use std::sync::Arc;

pub fn app(db: Arc<Db>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/lines", post(post_lines))
        .route("/r/{file}", get(get_run))
        .layer(DefaultBodyLimit::max(limits::BATCH_BYTES))
        .with_state(db)
}

async fn post_lines(State(db): State<Arc<Db>>, body: String) -> Response {
    match lines::apply_batch(&db, &body).await {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => unavailable(&*error),
    }
}

async fn get_run(
    State(db): State<Arc<Db>>,
    Path(file): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let Some(id) = file.strip_suffix(".json") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let with_points = query.is_some_and(|q| q.split('&').any(|part| part == "points=1"));
    match read::run_json(&db, id, with_points).await {
        Ok(Some(run)) => Json(run).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => unavailable(&*error),
    }
}

/// The database is away or refused the work. The client keeps its lines and tries again.
fn unavailable(error: &(dyn std::error::Error + Send + Sync)) -> Response {
    eprintln!("alsoran: {error}");
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}
