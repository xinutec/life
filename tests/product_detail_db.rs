//! Deep links derived from listing identity (pure), and the canonical-name
//! preference across sources against a real MariaDB.

mod common;
#[path = "common/listing.rs"]
mod listing;

use life::db;
use life::products::ids::{Barcode, ExternalId};
use life::products::repo;
use life::products::source::Source;
use listing::upsert_external;

#[test]
fn deep_links_derive_from_listing_identity() {
    assert_eq!(
        Source::Off
            .listing_url(&"5000328042732".parse::<ExternalId>().unwrap())
            .as_deref(),
        Some("https://world.openfoodfacts.org/product/5000328042732")
    );
    assert_eq!(
        Source::Asda
            .listing_url(&"9346702".parse::<ExternalId>().unwrap())
            .as_deref(),
        Some("https://www.asda.com/groceries/product/9346702")
    );
    // Waitrose PDP URLs carry a slug, but any slug redirects to the canonical
    // one — the trailing lineNumber is the key.
    assert_eq!(
        Source::Waitrose
            .listing_url(&"271105".parse::<ExternalId>().unwrap())
            .as_deref(),
        Some("https://www.waitrose.com/ecom/products/x/271105")
    );
    // Sources without a public product page yield no link.
    assert_eq!(
        Source::User.listing_url(&"anything".parse::<ExternalId>().unwrap()),
        None
    );
}

#[tokio::test]
async fn canonical_name_is_sticky_a_new_source_does_not_silently_switch_it() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000789".parse().unwrap();
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    for ext in ["dettest-asda-1", "dettest-wr-1"] {
        sqlx::query("DELETE FROM product_listings WHERE external_id = ?")
            .bind(ext)
            .execute(&pool)
            .await
            .unwrap();
    }

    // Open Food Facts sees the barcode first: its crowd name seeds the empty
    // canonical name (fill-if-empty).
    let p = upsert_external(
        &pool,
        Source::Off,
        &ExternalId::from(&barcode),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("quaker oats porridge oats 500 g value pack"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        p.name.as_deref(),
        Some("quaker oats porridge oats 500 g value pack")
    );
    assert_eq!(p.name_source, Some(Source::Off));

    // A retailer listing arrives with a cleaner title. It does NOT take over the
    // canonical name behind your back: it is captured on its own listing as a
    // candidate to approve, and the canonical name stays as it was.
    let p = upsert_external(
        &pool,
        Source::Asda,
        &"dettest-asda-1".parse::<ExternalId>().unwrap(),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Quaker Porridge Oats 500g"),
            brand: Some("Quaker"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        p.name.as_deref(),
        Some("quaker oats porridge oats 500 g value pack"),
        "a new source must not silently replace the canonical name"
    );
    assert_eq!(p.name_source, Some(Source::Off));

    // Both the crowd title and the retailer's cleaner title are on record, each
    // on its own line — the raw material a diff-and-approve reconciliation needs.
    let listings = repo::listings_for(&pool, p.id).await.unwrap();
    let by_source = |s: Source| {
        listings
            .iter()
            .find(|l| l.source == s)
            .and_then(|l| l.raw_name.clone())
    };
    assert_eq!(
        by_source(Source::Off).as_deref(),
        Some("quaker oats porridge oats 500 g value pack")
    );
    assert_eq!(
        by_source(Source::Asda).as_deref(),
        Some("Quaker Porridge Oats 500g")
    );

    // A genuinely empty canonical name IS seeded, on the next import, from the
    // best-ranked source present (Asda over Open Food Facts), whichever source
    // that import came from — fill-if-empty still fills.
    sqlx::query("UPDATE products SET name = NULL, name_source = NULL WHERE id = ?")
        .bind(p.id)
        .execute(&pool)
        .await
        .unwrap();
    let seeded = upsert_external(
        &pool,
        Source::Off,
        &ExternalId::from(&barcode),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("quaker oats porridge oats 500 g value pack"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        (seeded.name.as_deref(), seeded.name_source),
        (Some("Quaker Porridge Oats 500g"), Some(Source::Asda)),
        "an empty canonical name is filled from the best-ranked listing"
    );
}

#[tokio::test]
async fn unranked_sources_keep_their_own_name() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let ext: ExternalId = "dettest-unranked-1".parse().unwrap();
    sqlx::query("DELETE FROM products WHERE external_id = ?")
        .bind(&ext)
        .execute(&pool)
        .await
        .unwrap();

    // A source outside the name-preference order still names its own product —
    // the refresh leaves rows alone when no ranked candidate exists. `user` is
    // that source: our own hand-entry never competes for the canonical name,
    // it simply holds it (see Source::name_rank).
    let p = upsert_external(
        &pool,
        Source::User,
        &ext,
        None,
        &repo::ListingFields {
            raw_name: Some("Future Thing"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(p.name.as_deref(), Some("Future Thing"));
    assert_eq!(p.name_source, Some(Source::User));
}
