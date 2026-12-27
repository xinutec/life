use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sqlx::error::DatabaseError;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("not authenticated")]
    Unauthorized,

    #[error("not found")]
    NotFound,

    #[error("{0}")]
    BadRequest(String),

    #[error("nextcloud not linked")]
    NcNotLinked,

    #[error("nextcloud app password no longer valid — relink required")]
    NcReauthRequired,

    /// Outside life, so 502, and the text is shown: it is the user's to act on.
    #[error("{0}")]
    Upstream(String),

    /// 500 with a generic body; the detail is logged. Data the database refused is a 400,
    /// said in words: `refused`.
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError::Other(e.into())
    }
}

impl From<reqwest::Error> for AppError {
    fn from(e: reqwest::Error) -> Self {
        AppError::Other(e.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, msg) = match &self {
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, self.to_string()),
            AppError::NotFound => (StatusCode::NOT_FOUND, self.to_string()),
            AppError::BadRequest(_) => (StatusCode::BAD_REQUEST, self.to_string()),
            AppError::NcNotLinked => (StatusCode::CONFLICT, self.to_string()),
            AppError::NcReauthRequired => (StatusCode::CONFLICT, self.to_string()),
            AppError::Upstream(_) => (StatusCode::BAD_GATEWAY, self.to_string()),
            AppError::Other(e) => match refused(e) {
                Some(why) => {
                    tracing::warn!("refused by the database: {e:#}");
                    (StatusCode::BAD_REQUEST, why.to_string())
                }
                None => {
                    tracing::error!("internal error: {e:#}");
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal error".to_string(),
                    )
                }
            },
        };
        (status, Json(json!({ "error": msg }))).into_response()
    }
}

/// What to tell whoever sent data the database will not hold, by the class of its SQLSTATE;
/// `None` where the data is not to blame. Not a 5xx: sent again, it is refused again.
fn refused(e: &anyhow::Error) -> Option<&'static str> {
    let mut causes = e.chain();
    let db = causes.find_map(|e| e.downcast_ref::<Box<dyn DatabaseError>>())?;
    let state = db.code()?;
    match state.get(..2)? {
        "22" if state == "22001" => Some("A text is too long for its field"),
        "01" | "22" => Some("A value does not fit its field"),
        "23" => Some("That conflicts with what is already stored"),
        _ => None,
    }
}

/// 204 when the row existed to act on, else 404.
pub fn found_or_404(found: bool) -> Result<StatusCode, AppError> {
    if found {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::NotFound)
    }
}
