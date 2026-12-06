//! Which name an item shows, and why. Real MariaDB.
//!
//! The rule under test is provenance, not precedence: a plain
//! `COALESCE(p.name, i.name, '')` lets an Open Food Facts marketing sentence
//! replace a typed "Oregano" with no way to overrule it.

mod common;

use life::db;
use life::inventory::repo;
use life::inventory::types::{ItemCategory, ItemNameSource, NewItem};
use life::products::ids::ProductId;
use life::user_id::UserId;

async fn product(pool: &sqlx::MySqlPool, barcode: &str, name: &str) -> ProductId {
    sqlx::query("INSERT INTO products (barcode, name) VALUES (?, ?) ON DUPLICATE KEY UPDATE name = VALUES(name)")
        .bind(barcode)
        .bind(name)
        .execute(pool)
        .await
        .expect("insert product");
    let (id,): (u64,) = sqlx::query_as("SELECT id FROM products WHERE barcode = ?")
        .bind(barcode)
        .fetch_one(pool)
        .await
        .expect("product id");
    ProductId::from(id)
}

fn item(name: &str, product_id: Option<ProductId>) -> NewItem {
    NewItem {
        name: name.into(),
        product_id,
        category: ItemCategory::Other,
        quantity: None,
        unit: None,
        expiry: None,
        expiry_precision: None,
        location_id: None,
        barcode: None,
        name_source: None,
    }
}

/// The item form's save when somebody has edited the name field: the client that
/// owns the form is the only place that knows the field was touched.
fn renamed(name: &str, product_id: Option<ProductId>) -> NewItem {
    NewItem {
        name_source: Some(ItemNameSource::User),
        ..item(name, product_id)
    }
}

#[tokio::test]
async fn a_typed_name_outranks_the_catalogue_but_a_left_alone_one_follows_it() {
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-item-names");
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");

    // The shape that motivated this: a catalogue name nobody would choose.
    let shouty = product(
        &pool,
        "9994400000001",
        "GENTLY DRIED TO HELP PRESERVE THE FLAVOUR",
    )
    .await;
    // And the shape where the catalogue is plainly better.
    let proper = product(
        &pool,
        "9994400000002",
        "Cooks' Ingredients Black Peppercorns",
    )
    .await;

    let typed = repo::create_item(&pool, user, item("Oregano", Some(shouty)))
        .await
        .expect("create typed");
    // A name supplied while ADDING is a scribble — you type a word and then
    // scan. catalog_db.rs has always required the catalogue to win here.
    assert_eq!(
        repo::get_item(&pool, user, typed.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "GENTLY DRIED TO HELP PRESERVE THE FLAVOUR",
        "a name typed while adding must NOT override the catalogue"
    );
    // Renaming it is the act of naming, and only the form knows it happened.
    repo::update_item(&pool, user, typed.id, renamed("Oregano", Some(shouty)))
        .await
        .expect("rename");
    let left = repo::create_item(
        &pool,
        user,
        item("Cooks' Ingredients Black Peppercorns", Some(proper)),
    )
    .await
    .expect("create left-alone");

    let got = repo::get_item(&pool, user, typed.id)
        .await
        .expect("read")
        .expect("present");
    assert_eq!(
        got.name, "Oregano",
        "a deliberately typed name must survive the catalogue"
    );

    let got = repo::get_item(&pool, user, left.id)
        .await
        .expect("read")
        .expect("present");
    assert_eq!(got.name, "Cooks' Ingredients Black Peppercorns");

    // Must hold: correcting a product reaches items already in the cupboard,
    // with no refresh step.
    sqlx::query("UPDATE products SET name = ? WHERE id = ?")
        .bind("Cooks' Ingredients Black Peppercorns 100g")
        .bind(proper)
        .execute(&pool)
        .await
        .expect("correct the product");
    let got = repo::get_item(&pool, user, left.id)
        .await
        .expect("read")
        .expect("present");
    assert_eq!(
        got.name, "Cooks' Ingredients Black Peppercorns 100g",
        "a correction must still reach an item that never had an opinion"
    );

    // ...and must NOT reach one that does.
    sqlx::query("UPDATE products SET name = ? WHERE id = ?")
        .bind("SOMETHING ELSE ENTIRELY")
        .bind(shouty)
        .execute(&pool)
        .await
        .expect("change the shouty product");
    let got = repo::get_item(&pool, user, typed.id)
        .await
        .expect("read")
        .expect("present");
    assert_eq!(
        got.name, "Oregano",
        "a correction must leave an authored name alone"
    );

    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
}

#[tokio::test]
async fn an_override_survives_a_save_that_says_nothing_and_is_cleared_by_one_that_does() {
    // Absent `name_source` means no statement: sync, scripts and the Android app
    // never send it, and reading it as 'product' would strip a chosen name on
    // any re-save. Clearing an override is therefore its own explicit act.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-item-names-unoverride");
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");

    let pid = product(&pool, "9994400000003", "Table Salt 750g").await;
    let it = repo::create_item(&pool, user, item("My salt", Some(pid)))
        .await
        .expect("create");
    repo::update_item(&pool, user, it.id, renamed("My salt", Some(pid)))
        .await
        .expect("rename");
    assert_eq!(
        repo::get_item(&pool, user, it.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "My salt"
    );

    // A save that states nothing must not disturb the choice.
    repo::update_item(&pool, user, it.id, item("My salt", Some(pid)))
        .await
        .expect("silent save");
    assert_eq!(
        repo::get_item(&pool, user, it.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "My salt",
        "a caller that says nothing about the name must not clear the override"
    );

    // Saying so explicitly hands the name back to the catalogue, and a later
    // correction reaches it again.
    let back = NewItem {
        name_source: Some(ItemNameSource::Product),
        ..item("My salt", Some(pid))
    };
    repo::update_item(&pool, user, it.id, back)
        .await
        .expect("clear");
    sqlx::query("UPDATE products SET name = ? WHERE id = ?")
        .bind("Table Salt 1kg")
        .bind(pid)
        .execute(&pool)
        .await
        .expect("correct");
    assert_eq!(
        repo::get_item(&pool, user, it.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "Table Salt 1kg",
        "after handing the name back, corrections reach the item again"
    );

    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
}

#[tokio::test]
async fn the_trash_shows_an_item_under_the_name_it_was_last_seen_under() {
    // The cupboard and the trash resolve the name in two separate queries, and
    // they must agree: you look for a deleted thing by the name you last saw it
    // under, so a row that renames itself on the way into the trash is a row you
    // cannot find.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-item-names-trash");
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");

    let pid = product(
        &pool,
        "9994400000004",
        "GENTLY DRIED TO HELP PRESERVE THE FLAVOUR",
    )
    .await;
    let it = repo::create_item(&pool, user, item("Oregano", Some(pid)))
        .await
        .expect("create");
    repo::update_item(&pool, user, it.id, renamed("Oregano", Some(pid)))
        .await
        .expect("rename");
    let seen_as = repo::get_item(&pool, user, it.id)
        .await
        .unwrap()
        .unwrap()
        .name;
    assert_eq!(seen_as, "Oregano");

    repo::delete_item(&pool, user, it.id).await.expect("delete");

    let trash = life::trash::repo::list(&pool, user).await.expect("trash");
    let entry = trash
        .iter()
        .find(|e| e.ref_ == it.id.to_string())
        .expect("the deleted item is in the trash");
    assert_eq!(
        entry.name, seen_as,
        "the trash must name it exactly as the cupboard did"
    );

    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
}

/// A save that says nothing about the name must not restore a provenance it read
/// before a concurrent write landed. A second transaction holds the row, so a
/// read outside the update's own lock deterministically sees the old value.
#[tokio::test]
async fn a_save_does_not_revert_a_concurrent_rename() {
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    const USER: UserId<'static> = UserId::new("test-user-item-race");
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(USER)
        .execute(&pool)
        .await
        .unwrap();
    let it = repo::create_item(&pool, USER, item("Oregano", None))
        .await
        .unwrap();

    // Another device is mid-way through making the name the person's own.
    let mut writer = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM items WHERE id = ? FOR UPDATE")
        .bind(it.id)
        .fetch_one(&mut *writer)
        .await
        .unwrap();
    let saving = tokio::spawn({
        let pool = pool.clone();
        async move { repo::update_item(&pool, USER, it.id, item("Oregano", None)).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    sqlx::query("UPDATE items SET name_source = 'user' WHERE id = ?")
        .bind(it.id)
        .execute(&mut *writer)
        .await
        .unwrap();
    writer.commit().await.unwrap();
    saving.await.unwrap().unwrap().expect("exists");

    let (source,): (String,) = sqlx::query_as("SELECT name_source FROM items WHERE id = ?")
        .bind(it.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        source, "user",
        "the save wrote back a provenance read before the lock"
    );
}
