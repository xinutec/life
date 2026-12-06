//! The emotion-suggestion cache and job queue against a real MariaDB.
//!
//! What's worth pinning down here is the behaviour a person actually feels:
//! reopening the picker doesn't restart the clock, editing the note does, and an
//! answer that arrives after the note moved on is discarded rather than shown as
//! if it described the new text.

mod test_config;

mod common;

use life::db;
use life::user_id::UserId;
use life::wellbeing::suggest;
use life::wellbeing::suggest::EmotionCandidate;
use life::wellbeing::suggest_store;
use life::wellbeing::suggest_store as store;

fn prompt(note: &str) -> serde_json::Value {
    serde_json::json!({ "system": "…", "user": note })
}

const VOCAB: [&str; 3] = ["Sad/Low", "Sad/Empty", "Happy/Calm"];

fn vocab() -> Vec<String> {
    VOCAB.iter().map(|s| s.to_string()).collect()
}

/// The job queue is global: `claim_next` hands out any user's job, and the shutdown
/// test empties it. Every test that queues or claims holds this, so parallel
/// tests cannot take or delete each other's jobs.
static QUEUE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Both tables are pure derived data, so a test owns its user's rows outright.
async fn wipe(pool: &sqlx::MySqlPool, user: UserId<'_>) {
    sqlx::query("DELETE FROM emotion_jobs WHERE user_id = ?")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM emotion_suggestions WHERE user_id = ?")
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn suggestion_cache_and_queue_against_real_db() {
    let _queue = QUEUE.lock().await;
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let user = UserId::new("test-user-emotion-suggest");
    let ulid = "01J0000000000000000000TEST";
    wipe(&pool, user).await;

    // Nothing known about a check-in nobody has asked about.
    assert!(store::cached(&pool, user, ulid).await.unwrap().is_none());

    // First ask queues the work.
    let first = store::enqueue(&pool, user, ulid, "hash-a", &prompt("a"), &vocab())
        .await
        .unwrap();
    // Tolerant of straddling a second boundary between the insert and the read.
    assert!(
        first.thinking_secs <= 1,
        "just queued: {}",
        first.thinking_secs
    );

    // Asking again for the SAME wording (reopening the picker) must not queue a
    // second job, and must not restart the clock.
    sqlx::query(
        "UPDATE emotion_jobs SET created_at = NOW() - INTERVAL 12 SECOND WHERE user_id = ?",
    )
    .bind(user)
    .execute(&pool)
    .await
    .unwrap();
    let again = store::enqueue(&pool, user, ulid, "hash-a", &prompt("a"), &vocab())
        .await
        .unwrap();
    assert!(
        (12..=13).contains(&again.thinking_secs),
        "the same wording keeps its original clock, got {}",
        again.thinking_secs
    );
    let (jobs,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM emotion_jobs WHERE user_id = ?")
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(jobs, 1, "one job per check-in, replaced in place");

    // The worker takes it and answers.
    let job = store::claim_next(&pool).await.unwrap().expect("a job");
    let done = store::job_for_completion(&pool, job.id)
        .await
        .unwrap()
        .expect("job row");
    store::complete(&pool, job.id, &done, &["Sad/Low".into()])
        .await
        .unwrap();

    let hit = store::cached(&pool, user, ulid)
        .await
        .unwrap()
        .expect("cached");
    assert_eq!(hit.note_hash, "hash-a");
    assert_eq!(hit.tokens, vec!["Sad/Low"]);
    let (left,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM emotion_jobs WHERE user_id = ?")
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "an answered job is retired");

    // Editing the note queues fresh work with a fresh clock — and the previous
    // answer stays put, since it is what the picker shows while this one runs.
    let edited = store::enqueue(&pool, user, ulid, "hash-b", &prompt("b"), &vocab())
        .await
        .unwrap();
    assert!(
        edited.thinking_secs <= 1,
        "a new wording restarts the clock, got {}",
        edited.thinking_secs
    );
    let still = store::cached(&pool, user, ulid)
        .await
        .unwrap()
        .expect("cached");
    assert_eq!(
        still.note_hash, "hash-a",
        "the earlier answer survives to be shown while the new one is computed"
    );

    // An answer that arrives after the note moved on again is dropped: it
    // describes text that no longer exists.
    let stale_job = store::claim_next(&pool).await.unwrap().expect("a job");
    let stale = store::job_for_completion(&pool, stale_job.id)
        .await
        .unwrap()
        .expect("job row");
    store::enqueue(&pool, user, ulid, "hash-c", &prompt("c"), &vocab())
        .await
        .unwrap();
    store::complete(&pool, stale_job.id, &stale, &["Happy/Calm".into()])
        .await
        .unwrap();
    let unchanged = store::cached(&pool, user, ulid)
        .await
        .unwrap()
        .expect("cached");
    assert_eq!(
        unchanged.note_hash, "hash-a",
        "a late answer must not overwrite the cache with the wrong wording"
    );
    let (pending,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM emotion_jobs WHERE user_id = ?")
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(pending, 1, "the newest wording is still queued");

    // A job the model could not answer is recorded as an empty answer, not
    // dropped: dropping it would leave the note uncached and the picker would
    // queue the same failing work again on its next poll.
    let doomed = store::claim_next(&pool).await.unwrap().expect("a job");
    let failed = store::job_for_completion(&pool, doomed.id)
        .await
        .unwrap()
        .expect("job row");
    store::complete(&pool, doomed.id, &failed, &[])
        .await
        .unwrap();
    let (none,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM emotion_jobs WHERE user_id = ?")
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(none, 0);
    let gave_up = store::cached(&pool, user, ulid)
        .await
        .unwrap()
        .expect("cached");
    assert_eq!(
        gave_up.note_hash, "hash-c",
        "the failure is remembered per wording"
    );
    assert!(gave_up.tokens.is_empty());

    wipe(&pool, user).await;
}

/// The few-shot must exclude TODAY's taggings, so the system prompt stays
/// byte-identical for the day and the worker's disk KV cache keeps hitting. A
/// yesterday tagging is in; a today tagging is out until tomorrow.
#[tokio::test]
async fn fetch_examples_excludes_today_to_keep_the_prefix_stable() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let user = UserId::new("test-user-emotion-cutoff");
    sqlx::query("DELETE FROM wellbeing WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();

    // Yesterday noon (UTC): a labelled check-in that SHOULD few-shot.
    sqlx::query(
        "INSERT INTO wellbeing (user_id, recorded_at, score_tenths, note, emotions) \
         VALUES (?, UTC_DATE() - INTERVAL 12 HOUR, 30, ?, ?)",
    )
    .bind(user)
    .bind("felt calm yesterday")
    .bind(r#"["Calm/Flat"]"#)
    .execute(&pool)
    .await
    .unwrap();

    // Today: recorded after this UTC midnight — must NOT be in the few-shot yet.
    sqlx::query(
        "INSERT INTO wellbeing (user_id, recorded_at, score_tenths, note, emotions) \
         VALUES (?, UTC_DATE() + INTERVAL 6 HOUR, 30, ?, ?)",
    )
    .bind(user)
    .bind("angry today")
    .bind(r#"["Angry/Frustrated"]"#)
    .execute(&pool)
    .await
    .unwrap();

    let examples = suggest::fetch_examples(&pool, user, 80).await.unwrap();
    let notes: Vec<&str> = examples.iter().map(|e| e.note.as_str()).collect();
    assert_eq!(
        notes,
        vec!["felt calm yesterday"],
        "today's tagging must be excluded from the few-shot until tomorrow"
    );

    sqlx::query("DELETE FROM wellbeing WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
}

/// The picker must keep waiting through a long generation. A worker blocked on the
/// model for ~100-145s cannot poll, so the "seen recently" clock goes stale — but
/// the claim it holds proves it is alive and working. `being_worked` is that
/// proof, and it is what keeps `pending` true past the poll-liveness window.
#[tokio::test]
async fn a_claimed_job_reads_as_being_worked_until_the_claim_goes_stale() {
    let _queue = QUEUE.lock().await;
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let user = UserId::new("test-user-emotion-beingworked");
    let ulid = "01J0000000000000000000WORK";
    wipe(&pool, user).await;

    // Queued but unclaimed: no worker is on it yet, so nothing is "being worked".
    store::enqueue(&pool, user, ulid, "hash-a", &prompt("a"), &vocab())
        .await
        .unwrap();
    let unclaimed = store::pending_for(&pool, user, ulid, "hash-a")
        .await
        .unwrap()
        .expect("queued");
    assert!(
        !unclaimed.being_worked,
        "a job no worker has claimed is not being worked"
    );

    // A worker claims it (taken_at set) — now it is being worked, and stays so a
    // hundred seconds in, well past the 90s poll-liveness window, because the
    // claim itself is the liveness signal that survives a blocked generation.
    for ago in [0_i64, 100] {
        sqlx::query(
            "UPDATE emotion_jobs SET taken_at = NOW() - INTERVAL ? SECOND WHERE user_id = ?",
        )
        .bind(ago)
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
        let working = store::pending_for(&pool, user, ulid, "hash-a")
            .await
            .unwrap()
            .expect("queued");
        assert!(
            working.being_worked,
            "a claim {ago}s old is still a live worker on the job"
        );
    }

    // A claim older than the stale window: the worker is presumed dead, the job is
    // free to be reclaimed, and the picker must stop promising an answer.
    sqlx::query("UPDATE emotion_jobs SET taken_at = NOW() - INTERVAL 200 SECOND WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    let abandoned = store::pending_for(&pool, user, ulid, "hash-a")
        .await
        .unwrap()
        .expect("queued");
    assert!(
        !abandoned.being_worked,
        "a claim past the stale window no longer counts as being worked"
    );

    wipe(&pool, user).await;
}

/// The vocabulary survives the request that carried it, so the rollover timer
/// can rebuild the day's prompt with nobody waiting (0038).
#[tokio::test]
async fn the_picker_vocabulary_is_remembered_and_replaced_in_place() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let user = UserId::new("test-user-vocabulary");
    sqlx::query("DELETE FROM emotion_vocabulary WHERE user_id LIKE 'test-user-vocab%'")
        .execute(&pool)
        .await
        .unwrap();

    let vocab = |tokens: &[&str]| -> Vec<EmotionCandidate> {
        tokens
            .iter()
            .map(|t| EmotionCandidate {
                token: (*t).to_string(),
                desc: format!("what {t} means"),
            })
            .collect()
    };

    suggest_store::remember_vocabulary(&pool, user, &vocab(&["Calm/Flat", "Sad/Low"]))
        .await
        .unwrap();
    let (who, got) = suggest_store::latest_vocabulary(&pool)
        .await
        .unwrap()
        .expect("a vocabulary");
    assert_eq!(UserId::new(&who), user);
    // Order is part of the value: the prompt is built from it verbatim, and a
    // different order is a different cache key.
    assert_eq!(
        got.iter().map(|c| c.token.as_str()).collect::<Vec<_>>(),
        ["Calm/Flat", "Sad/Low"]
    );
    assert_eq!(got[0].desc, "what Calm/Flat means");

    // A later send REPLACES rather than accumulates — the wheel is the authority,
    // and a stale token left behind here would be offered to the model forever.
    suggest_store::remember_vocabulary(&pool, user, &vocab(&["Glad/Warm"]))
        .await
        .unwrap();
    let (_, replaced) = suggest_store::latest_vocabulary(&pool)
        .await
        .unwrap()
        .expect("a vocabulary");
    assert_eq!(
        replaced
            .iter()
            .map(|c| c.token.as_str())
            .collect::<Vec<_>>(),
        ["Glad/Warm"]
    );
}

/// A poll already held open is released the moment shutdown begins, rather
/// than running out its 25s window against the pod's grace period.
#[tokio::test]
async fn a_held_poll_is_released_by_shutdown() {
    use axum::extract::State;
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
    use axum::response::IntoResponse;
    use std::time::{Duration, Instant};

    let _queue = QUEUE.lock().await;
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    // The queue is global; an unclaimed job from elsewhere would be handed out.
    sqlx::query("DELETE FROM emotion_jobs")
        .execute(&pool)
        .await
        .unwrap();
    let cfg = life::config::Config {
        database_url: url,
        emotion_worker_token: Some("t".into()),
        ..test_config::config()
    };
    let app = life::state::AppState::new(pool, cfg, reqwest::Client::new());
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer t"));

    let started = Instant::now();
    let poll = tokio::spawn(life::routes::emotion_worker::next(
        State(app.clone()),
        headers,
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.begin_shutdown();
    let res = tokio::time::timeout(Duration::from_secs(5), poll)
        .await
        .expect("released well inside the poll window")
        .unwrap()
        .map(IntoResponse::into_response)
        .expect("a response");
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// The picker asks every couple of seconds, and two of its polls can both be the
/// first for a new wording. Every one must succeed, and they share one job.
#[tokio::test]
async fn simultaneous_first_asks_share_one_job() {
    let _queue = QUEUE.lock().await;
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-emotion-race");
    let ulid = "01J0000000000000000000RACE";
    wipe(&pool, user).await;

    let asks = (0..16).map(|_| {
        let pool = pool.clone();
        tokio::spawn(async move {
            store::enqueue(&pool, user, ulid, "hash-a", &prompt("a"), &vocab()).await
        })
    });
    for ask in asks.collect::<Vec<_>>() {
        ask.await.unwrap().expect("every first ask succeeds");
    }
    let (jobs,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM emotion_jobs WHERE user_id = ?")
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(jobs, 1);
    wipe(&pool, user).await;
}

/// A rewording that commits while an answer is being stored keeps its new job.
/// The rewording is held uncommitted while `complete` runs, so `complete` meets
/// it at the point the race needs: having read the old wording, about to delete.
#[tokio::test]
async fn a_rewording_mid_completion_keeps_its_new_job() {
    let _queue = QUEUE.lock().await;
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let user = UserId::new("test-user-emotion-reword-race");
    let ulid = "01J0000000000000000000RACE";
    wipe(&pool, user).await;
    store::enqueue(&pool, user, ulid, "hash-old", &prompt("old"), &vocab())
        .await
        .unwrap();
    let job = store::claim_next(&pool).await.unwrap().expect("a job");
    let answering = store::job_for_completion(&pool, job.id)
        .await
        .unwrap()
        .expect("job row");

    let mut reword = pool.begin().await.unwrap();
    sqlx::query("UPDATE emotion_jobs SET note_hash = 'hash-new' WHERE id = ?")
        .bind(job.id)
        .execute(&mut *reword)
        .await
        .unwrap();
    let completing = {
        let pool = pool.clone();
        tokio::spawn(async move {
            store::complete(&pool, job.id, &answering, &["Sad/Low".into()]).await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    reword.commit().await.unwrap();
    completing.await.unwrap().unwrap();

    let left: Option<(String,)> = sqlx::query_as("SELECT note_hash FROM emotion_jobs WHERE id = ?")
        .bind(job.id)
        .fetch_optional(&pool)
        .await
        .unwrap();
    assert_eq!(
        left.map(|(h,)| h).as_deref(),
        Some("hash-new"),
        "the reworded note's job must survive the old answer"
    );
    wipe(&pool, user).await;
}
