//! The account's seat for an external program (`program = "external"`): the token-seat
//! routes of Arena's own games (`/api/seat`, `/api/games/{id}/view`,
//! `/api/games/{id}/answer`) under `/online/<id>`, the base URL the runner gives such a
//! program. The bearer token is the account's job's, as on `/mcp/online/<id>`.

use super::{Web, seat_view};
use crate::mcp::play::PlaySeat;
use crate::online::mcp::Session;
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use dominion_protocol::api::{AnswerRequest, ApiError, SeatInfo, SeatView};

pub(super) fn routes(web: Web) -> Router {
    Router::new()
        .route("/api/seat", get(seat))
        .route("/api/games/{id}/view", get(view))
        .route("/api/games/{id}/answer", post(answer))
        .with_state(web)
}

/// Whether `path` is one of these routes of account `id`, which check their own token.
pub(super) fn is_program_path(path: &str, id: &str) -> bool {
    path.strip_prefix("/online/")
        .and_then(|rest| rest.strip_prefix(id))
        .is_some_and(|rest| rest.starts_with("/api/"))
}

/// A request refused, with its status.
struct Refused(StatusCode, String);

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        (self.0, axum::Json(ApiError { error: self.1 })).into_response()
    }
}

fn reply(result: Result<impl serde::Serialize, Refused>) -> Response {
    match result {
        Ok(body) => axum::Json(body).into_response(),
        Err(refused) => refused.into_response(),
    }
}

/// The job whose token the request carries, playing game `game` if given.
fn job(web: &Web, headers: &HeaderMap, game: Option<&str>) -> Result<crate::house::Job, Refused> {
    let token = crate::http::bearer(headers)
        .ok_or_else(|| Refused(StatusCode::UNAUTHORIZED, "missing seat token".into()))?;
    let job = (web.job())
        .filter(|j| !j.token.is_empty() && j.token == token)
        .ok_or_else(|| Refused(StatusCode::UNAUTHORIZED, "unknown seat token".into()))?;
    match game {
        Some(game) if game != job.game_id => Err(Refused(
            StatusCode::NOT_FOUND,
            format!("this seat plays game {}, not {game}", job.game_id),
        )),
        _ => Ok(job),
    }
}

/// The seat as the program sees it. While a person holds it, it is theirs to decide.
fn current(web: &Web) -> Result<SeatView, Refused> {
    let update = web.hosted.client.current();
    let levels = web.hosted.levels(&update);
    let mut seat = seat_view(&update, levels)
        .ok_or_else(|| Refused(StatusCode::NOT_FOUND, "NO_GAME: no official game".into()))?;
    if web.hosted.advising(&seat.view).is_some() {
        seat.view.decision = None;
        seat.deciding = None;
    }
    Ok(seat)
}

async fn seat(State(web): State<Web>, headers: HeaderMap) -> Response {
    reply(job(&web, &headers, None).map(|job| SeatInfo {
        game_id: job.game_id,
        seat: job.seat,
        name: job.name,
    }))
}

async fn view(State(web): State<Web>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    reply(job(&web, &headers, Some(&id)).and_then(|_| current(&web)))
}

async fn answer(
    State(web): State<Web>,
    Path(id): Path<String>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<AnswerRequest>,
) -> Response {
    if let Err(refused) = job(&web, &headers, Some(&id)) {
        return refused.into_response();
    }
    if req.way.is_some() || req.torturer_discard.is_some() {
        return Refused(
            StatusCode::BAD_REQUEST,
            "a dominion.games seat answers one decision at a time".into(),
        )
        .into_response();
    }
    let answered = Session::managed(web.hosted.clone())
        .answer(&req.answer, None)
        .await;
    if let Err(e) = answered {
        let status = if e.starts_with("NO_GAME") {
            StatusCode::NOT_FOUND
        } else if e.starts_with("REJECTED") {
            StatusCode::UNPROCESSABLE_ENTITY
        } else {
            StatusCode::CONFLICT
        };
        return Refused(status, e).into_response();
    }
    reply(current(&web))
}
