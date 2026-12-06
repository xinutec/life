//! The Nextcloud app password a calendar request signs in with: linked, rejected
//! once, relinked. These are the only queries the calendar uses, and no other
//! test reaches them, since the calendar routes need a live Nextcloud.

mod common;

use life::db;
use life::nextcloud::credentials::{self, LinkStatus, Usable};
use life::nextcloud::login_flow::AppPassword;
use life::user_id::UserId;

async fn pool_for(users: &[UserId<'_>]) -> sqlx::MySqlPool {
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    for u in users {
        sqlx::query("DELETE FROM nc_credentials WHERE user_id = ?")
            .bind(*u)
            .execute(&pool)
            .await
            .expect("clean");
    }
    pool
}

fn password(login: &str, secret: &str) -> AppPassword {
    AppPassword {
        login_name: login.into(),
        app_password: secret.into(),
    }
}

/// What a calendar request would sign in with, or why it can't.
async fn usable(
    pool: &sqlx::MySqlPool,
    user: UserId<'_>,
) -> Result<(String, String), &'static str> {
    match credentials::for_dav(pool, user).await.expect("for_dav") {
        Usable::NotLinked => Err("not linked"),
        Usable::NeedsReauth => Err("needs reauth"),
        Usable::Ready(c) => Ok((c.login_name, c.app_password)),
    }
}

#[tokio::test]
async fn a_rejected_password_asks_for_a_relink_and_a_relink_works_again() {
    let me = UserId::new("test-user-nc-creds");
    let pool = pool_for(&[me]).await;

    assert_eq!(usable(&pool, me).await, Err("not linked"));
    assert_eq!(
        credentials::status(&pool, me).await.unwrap(),
        LinkStatus::NotLinked
    );

    credentials::store(&pool, me, &password("pip", "first"))
        .await
        .unwrap();
    assert_eq!(usable(&pool, me).await, Ok(("pip".into(), "first".into())));
    assert_eq!(
        credentials::status(&pool, me).await.unwrap(),
        LinkStatus::Active
    );

    // One rejection keeps the row: "relink" is not "you never connected".
    credentials::mark_needs_reauth(&pool, me).await.unwrap();
    assert_eq!(usable(&pool, me).await, Err("needs reauth"));
    assert_eq!(
        credentials::status(&pool, me).await.unwrap(),
        LinkStatus::NeedsReauth
    );

    credentials::store(&pool, me, &password("pip", "second"))
        .await
        .unwrap();
    assert_eq!(usable(&pool, me).await, Ok(("pip".into(), "second".into())));
    assert_eq!(
        credentials::status(&pool, me).await.unwrap(),
        LinkStatus::Active
    );
}

#[tokio::test]
async fn one_users_password_is_never_anothers() {
    let (mine, theirs) = (
        UserId::new("test-user-nc-mine"),
        UserId::new("test-user-nc-theirs"),
    );
    let pool = pool_for(&[mine, theirs]).await;

    credentials::store(&pool, theirs, &password("them", "theirs"))
        .await
        .unwrap();
    assert_eq!(usable(&pool, mine).await, Err("not linked"));

    // Marking mine touches nothing of theirs.
    credentials::mark_needs_reauth(&pool, mine).await.unwrap();
    assert_eq!(
        usable(&pool, theirs).await,
        Ok(("them".into(), "theirs".into()))
    );
}
