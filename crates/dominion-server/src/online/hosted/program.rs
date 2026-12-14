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

enum SeatJob {
    Active(crate::house::Job),
    Finished {
        job: crate::house::Job,
        final_view: Option<Box<SeatView>>,
    },
}

impl SeatJob {
    fn info(self) -> SeatInfo {
        let job = match self {
            SeatJob::Active(job) | SeatJob::Finished { job, .. } => job,
        };
        SeatInfo {
            game_id: job.game_id,
            seat: job.seat,
            name: job.name,
        }
    }
}

/// The job whose token the request carries (active, or recently finished so an external
/// program can read its final `running: false` view), playing game `game` if given.
fn seat_job(web: &Web, headers: &HeaderMap, game: Option<&str>) -> Result<SeatJob, Refused> {
    let token = crate::http::bearer(headers)
        .ok_or_else(|| Refused(StatusCode::UNAUTHORIZED, "missing seat token".into()))?;
    let found = if let Some(job) = web
        .job()
        .filter(|j| !j.token.is_empty() && j.token == token)
    {
        SeatJob::Active(job)
    } else if let Some((job, final_view)) = web.closing_job(token) {
        SeatJob::Finished {
            job,
            final_view: final_view.map(Box::new),
        }
    } else {
        return Err(Refused(
            StatusCode::UNAUTHORIZED,
            "unknown seat token".into(),
        ));
    };
    let job_game = match &found {
        SeatJob::Active(j) | SeatJob::Finished { job: j, .. } => j.game_id.as_str(),
    };
    match game {
        Some(game) if game != job_game => Err(Refused(
            StatusCode::NOT_FOUND,
            format!("this seat plays game {job_game}, not {game}"),
        )),
        _ => Ok(found),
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
    reply(seat_job(&web, &headers, None).map(SeatJob::info))
}

async fn view(State(web): State<Web>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    reply(
        seat_job(&web, &headers, Some(&id)).and_then(|found| match found {
            SeatJob::Active(_) => current(&web),
            SeatJob::Finished { job, final_view } => {
                if let Ok(live) = current(&web)
                    && !live.view.game.running
                    && live.view.game.id.as_deref() == Some(job.game_id.as_str())
                {
                    return Ok(live);
                }
                final_view.map(|v| *v).ok_or_else(|| {
                    Refused(StatusCode::NOT_FOUND, "NO_GAME: no official game".into())
                })
            }
        }),
    )
}

async fn answer(
    State(web): State<Web>,
    Path(id): Path<String>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<AnswerRequest>,
) -> Response {
    match seat_job(&web, &headers, Some(&id)) {
        Ok(SeatJob::Active(_)) => {}
        Ok(SeatJob::Finished { .. }) => {
            return Refused(StatusCode::CONFLICT, "the game is over".into()).into_response();
        }
        Err(refused) => return refused.into_response(),
    }
    if req.way.is_some() || req.torturer_discard.is_some() {
        return Refused(
            StatusCode::BAD_REQUEST,
            "a dominion.games seat answers one decision at a time".into(),
        )
        .into_response();
    }
    let answered = Session::managed(web.hosted.clone())
        .answer(&req.answer, None, None)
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
