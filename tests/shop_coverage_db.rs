//! The coverage queries against a real MariaDB — the only check on their SQL.

mod common;
#[path = "common/listing.rs"]
mod listing;

use life::db;
use life::products::ids::{Barcode, ExternalId, ListingId, ProductId};
use life::products::prices::{Currency, PriceInput};
use life::products::repo;
use life::products::shop_cache::{self, CachedListing};
use life::products::source::Source;
use listing::upsert_external;
use sqlx::MySqlPool;

fn barcode() -> Barcode {
    "5000000000901".parse().unwrap()
}

fn ext(id: &str) -> ExternalId {
    id.parse().unwrap()
}

/// Every test rebuilds the same product, deleting the last one first, so they
/// take turns: run beside each other, one test's setup deleted the product
/// another was asserting on. The guard is held for the whole test.
static FIXTURE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn fixture() -> (MySqlPool, ProductId, tokio::sync::MutexGuard<'static, ()>) {
    let held = FIXTURE.lock().await;
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    // A product listed at Asda and at Open Food Facts, plus a Waitrose sighting
    // of the same barcode that we have never attached.
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(barcode())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM shop_listings WHERE external_id LIKE 'cov-%'")
        .execute(&pool)
        .await
        .unwrap();
    let id = upsert_external(
        &pool,
        Source::Asda,
        &ext("cov-asda-1"),
        Some(&barcode()),
        &repo::ListingFields {
            raw_name: Some("Coverage Test Product"),
            ..Default::default()
        },
    )
    .await
    .expect("seed product")
    .id;
    shop_cache::remember(
        &pool,
        &[CachedListing {
            source: Source::Waitrose,
            external_id: ext("cov-wtr-1"),
            barcode: Some(barcode()),
            name: Some("Coverage Test Product".to_string()),
            brand: None,
            quantity_label: None,
            image_url: None,
        }],
    )
    .await
    .expect("seed sighting");
    (pool, id, held)
}

/// The row a price is recorded against.
async fn listing_id(pool: &MySqlPool, source: Source, external_id: &ExternalId) -> ListingId {
    sqlx::query_scalar("SELECT id FROM product_listings WHERE source = ? AND external_id = ?")
        .bind(source)
        .bind(external_id)
        .fetch_one(pool)
        .await
        .expect("the listing is there")
}

#[tokio::test]
async fn a_held_listing_is_found_and_off_is_not_a_shop() {
    let (pool, id, _turn) = fixture().await;
    let held = repo::shops_holding(&pool, &[id]).await.unwrap();
    let sources: Vec<Source> = held.iter().map(|l| l.source).collect();
    assert!(sources.contains(&Source::Asda), "{sources:?}");
    // The catalogue row also has an 'off' listing (barcode-keyed) — Open Food
    // Facts is not a shop you can walk into, so it must not appear here.
    assert!(!sources.contains(&Source::Off), "{sources:?}");
    assert!(held.iter().all(|l| l.product_id == id));
}

#[tokio::test]
async fn a_sighting_is_found_by_barcode_without_any_listing_of_ours() {
    let (pool, _, _turn) = fixture().await;
    let seen = repo::shops_seen_carrying(&pool, &[barcode()])
        .await
        .unwrap();
    assert!(
        seen.iter()
            .any(|s| s.barcode == barcode() && s.source == Source::Waitrose),
        "{seen:?}"
    );
}

#[tokio::test]
async fn asking_about_nothing_queries_nothing() {
    let (pool, _, _turn) = fixture().await;
    // Guarded in the repo rather than the caller: an empty IN () is a SQL syntax
    // error, so the empty case has to be a real answer, not a crash.
    assert!(repo::shops_holding(&pool, &[]).await.unwrap().is_empty());
    assert!(
        repo::shops_seen_carrying(&pool, &[])
            .await
            .unwrap()
            .is_empty()
    );
}

fn price(pence: i64) -> PriceInput {
    PriceInput {
        amount_minor: pence,
        currency: Currency::gbp(),
        unit_price: None,
    }
}

#[tokio::test]
async fn a_shops_price_is_its_cheapest_listings_newest_observation() {
    let (pool, id, _turn) = fixture().await;
    // A second Asda listing for the same product (a relisted CIN), so the shop
    // has two prices and must answer with one.
    upsert_external(
        &pool,
        Source::Asda,
        &ext("cov-asda-2"),
        Some(&barcode()),
        &repo::ListingFields::default(),
    )
    .await
    .expect("second listing");
    let first = listing_id(&pool, Source::Asda, &ext("cov-asda-1")).await;
    let second = listing_id(&pool, Source::Asda, &ext("cov-asda-2")).await;
    // The first listing was dearer and has since dropped: its NEWEST price counts.
    repo::record_price(&pool, first, &price(300)).await.unwrap();
    repo::record_price(&pool, first, &price(250)).await.unwrap();
    repo::record_price(&pool, second, &price(280))
        .await
        .unwrap();

    let prices = repo::latest_prices_for(&pool, &[id]).await.unwrap();
    assert_eq!(prices.len(), 1, "one price per shop: {prices:?}");
    assert_eq!(prices[0].product_id, id);
    assert_eq!(prices[0].price.source, Source::Asda);
    assert_eq!(prices[0].price.amount_minor, 250);
    assert!(
        repo::latest_prices_for(&pool, &[])
            .await
            .unwrap()
            .is_empty()
    );
}
