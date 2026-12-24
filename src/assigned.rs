//! The pressing tasks one person holds in the tasks app, read for Today. Nothing
//! is stored here: a kept copy could show a task that is already done.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::config::TasksFeed;

/// Today waits on this, so well under the client's own limit.
const TIMEOUT: Duration = Duration::from_secs(5);

crate::row_id! {
    /// A task's number in the tasks app.
    TaskId
}

/// A row of its `GET /api/person/tasks`.
#[derive(Debug, Clone, Deserialize)]
pub struct TaskRow {
    id: TaskId,
    subject: String,
    priority: Option<String>,
    /// What a near deadline raised the priority to.
    escalated_to: Option<String>,
    due: Option<NaiveDate>,
    overdue: bool,
    blocked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct AssignedTask {
    pub id: TaskId,
    pub subject: String,
    pub due: Option<NaiveDate>,
    /// Its page in the tasks app.
    pub url: String,
}

/// P0 or overdue, in the order given. A deadline under a week away is already P0
/// there. Never blocked, as with Today's own to-dos.
pub fn pressing(rows: Vec<TaskRow>, public_url: &str) -> Vec<AssignedTask> {
    rows.into_iter()
        .filter(|r| !r.blocked)
        .filter(|r| {
            let rank = r.escalated_to.as_deref().or(r.priority.as_deref());
            r.overdue || rank == Some("P0")
        })
        .map(|r| AssignedTask {
            url: format!("{public_url}/t/{}", r.id),
            id: r.id,
            subject: r.subject,
            due: r.due,
        })
        .collect()
}

pub async fn fetch(http: &reqwest::Client, feed: &TasksFeed) -> Result<Vec<AssignedTask>> {
    let res = http
        .get(format!("{}/api/person/tasks", feed.url))
        .bearer_auth(&feed.token)
        .timeout(TIMEOUT)
        .send()
        .await
        .context("reaching the tasks app")?;
    let status = res.status();
    if !status.is_success() {
        bail!("the tasks app answered HTTP {status}");
    }
    let rows = res.json().await.context("reading the tasks app's answer")?;
    Ok(pressing(rows, &feed.public_url))
}
