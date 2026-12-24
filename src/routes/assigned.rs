//! The signed-in person's pressing tasks in the tasks app.

use axum::Json;
use axum::extract::State;

use crate::assigned::{self, AssignedTask};
use crate::error::AppError;
use crate::session::AuthUser;
use crate::state::AppState;

/// GET /api/assigned-tasks → the feed is one person's, and anyone with a Nextcloud
/// account can sign in here, so everybody else gets an empty list. A failed fetch
/// is an error: an empty list would say nothing is pressing.
pub async fn list(
    State(app): State<AppState>,
    AuthUser(user): AuthUser,
) -> Result<Json<Vec<AssignedTask>>, AppError> {
    let Some(feed) = app.cfg.tasks.as_ref().filter(|f| f.owner() == user.id()) else {
        return Ok(Json(Vec::new()));
    };
    let tasks = assigned::fetch(&app.http, feed).await.map_err(|e| {
        tracing::error!("assigned tasks: {e:#}");
        AppError::Upstream("the tasks app did not answer".into())
    })?;
    Ok(Json(tasks))
}
