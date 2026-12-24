//! Today's tasks from the tasks app, against a stand-in for it: whose they are,
//! which ones, and what a failure looks like.

mod common;
mod test_config;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use http_body_util::BodyExt;
use life::config::{Config, TasksFeed};
use life::session::{COOKIE_NAME, UserSession, create_session};
use life::state::AppState;
use life::{db, routes};
use serde_json::{Value, json};
use tower::ServiceExt;

const OWNER: &str = "assigned-test-owner";
const KEY: &str = "reader-key";

/// The tasks app's answer to its key, and a refusal without it.
async fn stand_in(rows: Value) -> String {
    let answer = move |headers: HeaderMap| async move {
        let offered = headers.get(header::AUTHORIZATION);
        if offered.is_some_and(|v| v == "Bearer reader-key") {
            axum::Json(rows).into_response()
        } else {
            StatusCode::UNAUTHORIZED.into_response()
        }
    };
    let app = Router::new().route("/api/person/tasks", get(answer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn feed(url: &str, token: &str) -> Option<TasksFeed> {
    Some(TasksFeed {
        url: url.into(),
        public_url: "https://tasks.example".into(),
        token: token.into(),
        owner: OWNER.into(),
    })
}

async fn ask(user: Option<&str>, tasks: Option<TasksFeed>) -> (StatusCode, Value) {
    let cfg = Config {
        database_url: common::test_db_url(),
        tasks,
        ..test_config::config()
    };
    let pool = db::connect(&cfg.database_url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let mut req = Request::get("/api/assigned-tasks");
    if let Some(user) = user {
        let session = UserSession {
            user_id: user.into(),
            display_name: "Test".into(),
        };
        let cookie = create_session(&pool, &cfg.session_secret, &session)
            .await
            .expect("session");
        req = req.header(header::COOKIE, format!("{COOKIE_NAME}={cookie}"));
    }
    let res = routes::router(AppState::new(pool, cfg, reqwest::Client::new()))
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).expect("JSON"))
}

/// Unset fields are absent, as the tasks app sends them.
fn rows() -> Value {
    json!([
        { "id": 1, "subject": "urgent", "priority": "P0", "overdue": false, "blocked": false },
        { "id": 2, "subject": "raised by its deadline", "priority": "P3", "escalated_to": "P0",
          "due": "2026-12-26", "overdue": false, "blocked": false },
        { "id": 3, "subject": "overdue", "priority": "P4", "due": "2026-01-01",
          "overdue": true, "blocked": false },
        { "id": 4, "subject": "ordinary", "priority": "P2", "overdue": false, "blocked": false },
        { "id": 5, "subject": "unranked", "overdue": false, "blocked": false },
        { "id": 6, "subject": "blocked", "priority": "P0", "overdue": true, "blocked": true },
    ])
}

#[tokio::test]
async fn the_owner_gets_what_is_pressing_with_a_link_to_each() {
    let url = stand_in(rows()).await;
    let (status, tasks) = ask(Some(OWNER), feed(&url, KEY)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        tasks,
        json!([
            { "id": 1, "subject": "urgent", "due": null, "url": "https://tasks.example/t/1" },
            { "id": 2, "subject": "raised by its deadline", "due": "2026-12-26",
              "url": "https://tasks.example/t/2" },
            { "id": 3, "subject": "overdue", "due": "2026-01-01",
              "url": "https://tasks.example/t/3" },
        ])
    );
}

#[tokio::test]
async fn nobody_else_sees_them() {
    let url = stand_in(rows()).await;
    let (status, tasks) = ask(Some("assigned-test-other"), feed(&url, KEY)).await;
    assert_eq!((status, tasks), (StatusCode::OK, json!([])));

    let (status, _) = ask(None, feed(&url, KEY)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_failure_is_an_error_not_an_empty_list() {
    let url = stand_in(rows()).await;
    let (status, _) = ask(Some(OWNER), feed(&url, "a-stale-key")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "refused");

    // Port 9 (discard) has no listener.
    let (status, _) = ask(Some(OWNER), feed("http://127.0.0.1:9", KEY)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "unreachable");
}

#[tokio::test]
async fn without_a_key_there_are_none() {
    let (status, tasks) = ask(Some(OWNER), None).await;
    assert_eq!((status, tasks), (StatusCode::OK, json!([])));
}
