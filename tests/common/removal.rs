//! A Buy row taken off the list as the app does it.

use life::sync::repo::{pull_shopping, push_shopping};
use life::sync::types::{PushEntry, ShoppingDoc};
use life::user_id::UserId;
use sqlx::MySqlPool;

/// Push the row's own document back, deleted. False when no such row is on the list,
/// or another write came between.
pub(crate) async fn remove(pool: &MySqlPool, user: UserId<'_>, ulid: &str) -> anyhow::Result<bool> {
    let pulled = pull_shopping(pool, user, 0, 1000).await?.documents;
    let Some(held) = pulled.into_iter().find(|d| d.ulid == ulid && !d.deleted) else {
        return Ok(false);
    };
    let entry = PushEntry {
        new_document_state: ShoppingDoc {
            deleted: true,
            ..held.clone()
        },
        assumed_master_state: Some(held),
    };
    Ok(push_shopping(pool, user, vec![entry]).await?.is_empty())
}
