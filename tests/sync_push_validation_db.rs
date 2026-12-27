//! Push-boundary validation against a real MariaDB: a doc the typed REST
//! boundary could not read back is rejected with a 400-class error and nothing
//! is stored — accepted-then-500-on-read is the inverse of fail-loudly.
//!
//! An unknown enum string cannot reach this far: the docs are typed, so it is
//! refused when the push is decoded (`signed_in_http_db.rs`). What the types
//! cannot rule out is checked here: a reading's range and step, and a text its
//! column cannot hold.

mod common;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use chrono::{TimeZone, Utc};
use life::db;
use life::error::AppError;
use life::inventory::types::ItemCategory;
use life::sync::repo::{self as sync_repo, PushError};
use life::sync::types::{PushEntry, ShoppingDoc, TodoDoc, WellbeingDoc};
use life::todo::types::{TodoStatus, TodoType};
use life::user_id::UserId;

/// Both readings are in tenths (10..50, half-points): 20 is a 2, 35 a 3.5.
fn wellbeing(ulid: &str, score_tenths: u8, energy_tenths: Option<u8>) -> WellbeingDoc {
    WellbeingDoc {
        ulid: ulid.into(),
        id: None,
        recorded_at: Utc.with_ymd_and_hms(2026, 7, 9, 9, 0, 0).unwrap(),
        score_tenths,
        energy_tenths,
        emotions: vec![],
        note: None,
        deleted: false,
        rev: 0,
    }
}

fn entry<D>(doc: D) -> PushEntry<D> {
    PushEntry {
        new_document_state: doc,
        assumed_master_state: None,
    }
}

fn assert_invalid<T: std::fmt::Debug>(res: Result<T, PushError>, what: &str) {
    match res {
        Err(PushError::Invalid(_)) => {}
        other => panic!("{what}: expected PushError::Invalid, got {other:?}"),
    }
}

#[tokio::test]
async fn invalid_readings_are_rejected_and_nothing_is_stored() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let user = UserId::new("test-user-push-validation");
    sqlx::query("DELETE FROM wellbeing WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();

    // Documented 10..=50 tenths (1.0..=5.0) — reject, not clamp. One half-step
    // past each end, so only the range can refuse them.
    for (ulid, score, energy, what) in [
        (
            "01VAL0000000000000000WELLA",
            5,
            None,
            "score 0.5, one half-step under",
        ),
        (
            "01VAL0000000000000000WELLB",
            55,
            None,
            "score 5.5, one half-step over",
        ),
        ("01VAL0000000000000000WELLC", 30, Some(90), "energy 9.0"),
        // The scale holds tenths but the app only records HALF-points, and a
        // reading off that grid is a bug somewhere — a client sending 3.7 gets
        // told so, rather than having it quietly rounded into a reading never given.
        (
            "01VAL0000000000000000WELLD",
            37,
            None,
            "score 3.7, not a half-step",
        ),
        (
            "01VAL0000000000000000WELLE",
            30,
            Some(43),
            "energy 4.3, not a half-step",
        ),
    ] {
        assert_invalid(
            sync_repo::push_wellbeing(&pool, user, vec![entry(wellbeing(ulid, score, energy))])
                .await,
            what,
        );
    }
    // (That half-steps and both ends are ACCEPTED is asserted in wellbeing_db.rs.)

    // A batch with one invalid doc must reject the whole request BEFORE any
    // write — each entry commits its own transaction, so a mid-loop rejection
    // would otherwise partially apply the push.
    assert_invalid(
        sync_repo::push_wellbeing(
            &pool,
            user,
            vec![
                entry(wellbeing("01VAL0000000000000000GOODA", 30, None)),
                entry(wellbeing("01VAL0000000000000000BADDA", 37, None)),
            ],
        )
        .await,
        "mixed batch",
    );

    let stored = sync_repo::pull_wellbeing(&pool, user, 0, 100)
        .await
        .unwrap();
    assert!(
        stored.documents.is_empty(),
        "nothing stored: {:?}",
        stored.documents
    );

    // A valid reading still lands (the gate rejects bad input, not all input).
    sync_repo::push_wellbeing(
        &pool,
        user,
        vec![entry(wellbeing("01VAL0000000000000000GOODB", 35, Some(20)))],
    )
    .await
    .unwrap();
    let stored = sync_repo::pull_wellbeing(&pool, user, 0, 100)
        .await
        .unwrap();
    assert_eq!(stored.documents.len(), 1);
}

fn todo(ulid: &str, title: &str, notes: Option<String>) -> TodoDoc {
    TodoDoc {
        ulid: ulid.into(),
        id: None,
        title: title.into(),
        todo_type: TodoType::Task,
        status: TodoStatus::Open,
        priority: None,
        notes,
        not_before: None,
        due: None,
        shared: false,
        deleted: false,
        rev: 0,
    }
}

fn to_buy(ulid: &str, name: &str, unit: Option<String>) -> ShoppingDoc {
    ShoppingDoc {
        ulid: ulid.into(),
        id: None,
        name: name.into(),
        quantity: None,
        unit,
        barcode: None,
        category: ItemCategory::Food,
        product_id: None,
        done: false,
        deleted: false,
        rev: 0,
    }
}

/// What the client shows for a refused push.
fn refusal<T: std::fmt::Debug>(res: Result<T, PushError>) -> String {
    match res.map_err(AppError::from) {
        Err(AppError::BadRequest(why)) => why,
        other => panic!("expected a 400, got {other:?}"),
    }
}

/// The database would refuse these too, without saying which entry of the batch it was.
#[tokio::test]
async fn a_text_too_long_for_its_column_is_refused_by_name_and_one_that_just_fits_is_kept() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-push-lengths");
    for table in ["todos", "shopping_items"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE user_id = ?"
        )))
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Characters, not bytes: "é" is two of them, and 255 fill the column.
    let widest = "é".repeat(255);
    let notes = Some("n".repeat(65_535));
    let fits = todo("01LEN0000000000000000FITSA", &widest, notes);
    sync_repo::push_todo(&pool, user, vec![entry(fits)])
        .await
        .expect("a title and notes that fill their columns");
    let stored = sync_repo::pull_todo(&pool, user, 0, 10).await.unwrap();
    assert_eq!(stored.documents[0].title, widest);

    let over = todo(
        "01LEN0000000000000000OVERA",
        &format!("Call the {widest}"),
        None,
    );
    let why = refusal(sync_repo::push_todo(&pool, user, vec![entry(over)]).await);
    assert!(
        why.starts_with("“Call the éééééééééééééééééééé")
            && why.ends_with("…”: title over 255 characters"),
        "{why}"
    );
    let over = todo(
        "01LEN0000000000000000OVERB",
        "Plan",
        Some("é".repeat(32_768)),
    );
    let why = refusal(sync_repo::push_todo(&pool, user, vec![entry(over)]).await);
    assert_eq!(why, "“Plan”: notes over 64 KB");
    let over = to_buy("01LEN0000000000000000OVERC", "Milk", Some("x".repeat(33)));
    let why = refusal(sync_repo::push_shopping(&pool, user, vec![entry(over)]).await);
    assert_eq!(why, "“Milk”: unit over 32 characters");
}

/// What nobody thought to check, the database still refuses: that is about the entry too.
#[tokio::test]
async fn an_entry_the_database_refuses_is_a_bad_request_not_a_server_error() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    // One ulid, two people: the row it names is not theirs to see, and not theirs to take.
    let taken = || vec![entry(todo("01LEN0000000000000000TAKEN", "Mine", None))];
    for user in ["test-user-push-taken", "test-user-push-other"] {
        sqlx::query("DELETE FROM todos WHERE user_id = ?")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
    }
    let first = sync_repo::push_todo(&pool, UserId::new("test-user-push-taken"), taken()).await;
    first.expect("a new to-do");
    let second = sync_repo::push_todo(&pool, UserId::new("test-user-push-other"), taken()).await;
    let answer = AppError::from(second.unwrap_err()).into_response();
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
}
