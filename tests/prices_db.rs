//! Price observations against a real MariaDB: append-only history hanging off a
//! product_listing, and the latest-price-per-shop query that feeds the
//! "cheapest shop" view.

mod common;
#[path = "common/listing.rs"]
mod listing;

use life::db;
use life::products::ids::{Barcode, ExternalId, ListingId};
use life::products::prices::{Currency, PriceInput, UnitMeasure, UnitPrice};
use life::products::repo;
use life::products::source::Source;
use listing::upsert_external;
use sqlx::MySqlPool;

fn gbp(amount_minor: i64, unit: Option<(i64, &str)>) -> PriceInput {
    PriceInput {
        amount_minor,
        currency: Currency::gbp(),
        unit_price: unit.map(|(amount_minor, m)| UnitPrice {
            amount_minor,
            measure: UnitMeasure::from_shop(m).expect("known measure"),
        }),
    }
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
async fn latest_price_per_shop_cheapest_first_with_history() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000123".parse().unwrap();
    let asda_id: ExternalId = "pricetest-asda-1".parse().unwrap();
    let wr_id: ExternalId = "pricetest-wr-1".parse().unwrap();
    // Deleting the product cascades listings and their price observations.
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    for ext in [&asda_id, &wr_id] {
        sqlx::query("DELETE FROM product_listings WHERE external_id = ?")
            .bind(ext)
            .execute(&pool)
            .await
            .unwrap();
    }

    // Both shops list the same product (reconciled by barcode → one product).
    let product = upsert_external(
        &pool,
        Source::Asda,
        &asda_id,
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Milk"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    upsert_external(
        &pool,
        Source::Waitrose,
        &wr_id,
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Milk"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let asda_listing = listing_id(&pool, Source::Asda, &asda_id).await;
    let wr_listing = listing_id(&pool, Source::Waitrose, &wr_id).await;

    // No prices yet.
    assert!(
        repo::latest_prices(&pool, product.id)
            .await
            .unwrap()
            .is_empty()
    );

    // Record one price per shop: Asda cheaper.
    repo::record_price(&pool, asda_listing, &gbp(357, Some((892, "KG"))))
        .await
        .unwrap();
    repo::record_price(&pool, wr_listing, &gbp(380, None))
        .await
        .unwrap();

    let prices = repo::latest_prices(&pool, product.id).await.unwrap();
    assert_eq!(prices.len(), 2, "one latest price per shop");
    assert_eq!(prices[0].source, Source::Asda); // cheapest first
    assert_eq!(prices[0].amount_minor, 357);
    assert_eq!(
        prices[0].unit_price,
        Some(UnitPrice {
            amount_minor: 892,
            measure: UnitMeasure::Kg
        })
    );
    assert_eq!(prices[1].source, Source::Waitrose);
    assert_eq!(prices[1].amount_minor, 380);

    // A newer Asda observation is history, not a duplicate — latest reflects it.
    repo::record_price(&pool, asda_listing, &gbp(340, Some((850, "KG"))))
        .await
        .unwrap();
    let prices = repo::latest_prices(&pool, product.id).await.unwrap();
    assert_eq!(prices.len(), 2, "still one latest per shop");
    assert_eq!(prices[0].amount_minor, 340, "newest Asda price wins");

    // The full history is retained (two Asda rows + one Waitrose row).
    let (count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM price_observations po JOIN product_listings l ON l.id = po.listing_id \
         WHERE l.product_id = ?",
    )
    .bind(product.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 3, "observations are append-only");
}

#[tokio::test]
async fn a_shop_listing_a_product_twice_collapses_to_its_cheapest() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    // Asda can carry two CINs for one EAN (a relist), so one product ends up with
    // two 'asda' listings. "Where to buy" wants ONE answer per shop — its best
    // price — and the link must point at the listing that quoted it.
    let barcode: Barcode = "5000000000987".parse().unwrap();
    let (cin_a, cin_b): (ExternalId, ExternalId) = (
        "pricetest-asda-dup-a".parse().unwrap(),
        "pricetest-asda-dup-b".parse().unwrap(),
    );
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    for ext in [&cin_a, &cin_b] {
        sqlx::query("DELETE FROM product_listings WHERE external_id = ?")
            .bind(ext)
            .execute(&pool)
            .await
            .unwrap();
    }

    let product = upsert_external(
        &pool,
        Source::Asda,
        &cin_a,
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Butter"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    upsert_external(
        &pool,
        Source::Asda,
        &cin_b,
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Butter"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let listing_a = listing_id(&pool, Source::Asda, &cin_a).await;
    let listing_b = listing_id(&pool, Source::Asda, &cin_b).await;

    repo::record_price(&pool, listing_a, &gbp(420, None))
        .await
        .unwrap();
    repo::record_price(&pool, listing_b, &gbp(395, None))
        .await
        .unwrap();

    let prices = repo::latest_prices(&pool, product.id).await.unwrap();
    assert_eq!(prices.len(), 1, "one row per shop, not one per listing");
    assert_eq!(prices[0].source, Source::Asda);
    assert_eq!(
        prices[0].amount_minor, 395,
        "the shop's cheapest listing wins"
    );
    assert_eq!(
        prices[0].external_id, cin_b,
        "the row names the listing that quoted the winning price"
    );
}
