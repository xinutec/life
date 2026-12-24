//! Reconciling the product picture. The canonical image is bytes we hold and a
//! listing offers a URL, so the divergence is by *provenance* (which source our
//! picture came from), not by value. The rule is pure; the settle round-trip runs
//! against a real MariaDB. Adopting re-fetches through the SSRF gate: its
//! refusals are tested in signed_in_http_db.rs and the gate in products_off.rs;
//! here the fetched bytes are given.

mod common;
#[path = "common/listing.rs"]
mod listing;

use std::collections::HashMap;

use life::db;
use life::products::ids::{Barcode, ExternalId, ProductId};
use life::products::packsize;
use life::products::repo::{self, Listing};
use life::products::source::Source;
use life::products::types::{Product, ReconcileField};
use listing::upsert_external;

fn product(image_source: Option<Source>, has_image: bool) -> Product {
    Product {
        id: ProductId(1),
        barcode: Some("5000000000789".parse().unwrap()),
        name: Some("Name".into()),
        brand: Some("Brand".into()),
        quantity_label: Some("500g".into()),
        pack: packsize::parse("500g"),
        source: Some(Source::Off),
        external_id: None,
        name_source: Some(Source::Off),
        image_source,
        has_image,
    }
}

fn listing(source: Source, image_url: Option<&str>) -> Listing {
    Listing {
        source,
        external_id: format!("{source}-cin").parse().unwrap(),
        url: None,
        raw_name: Some("Name".into()),
        brand: Some("Brand".into()),
        quantity_label: Some("500g".into()),
        image_url: image_url.map(str::to_string),
    }
}

/// Recompute the live picture divergence from the DB rows (as the detail endpoint
/// does), for the round-trip test.
async fn picture_divergence(
    pool: &sqlx::MySqlPool,
    id: ProductId,
) -> Option<life::products::types::FieldDivergence> {
    let listings = repo::listings_for(pool, id).await.unwrap();
    let decisions = repo::field_decisions(pool, id).await.unwrap();
    let product = repo::get_by_id(pool, id).await.unwrap().unwrap();
    repo::picture_divergence(&product, &listings, &decisions)
}

#[test]
fn a_picture_from_another_source_surfaces() {
    // We hold OFF's picture; Asda offers its own → a candidate to adopt.
    let p = product(Some(Source::Off), true);
    let asda = listing(Source::Asda, Some("https://asda.example/x.jpg"));
    let off = listing(Source::Off, Some("https://off.example/y.jpg"));
    let d = repo::picture_divergence(&p, &[off, asda], &HashMap::new())
        .expect("a differing-source picture surfaces");
    assert_eq!(d.field, ReconcileField::Picture);
    // Only the OTHER source is a candidate; the one we already hold is not.
    assert_eq!(d.candidates.len(), 1);
    assert_eq!(d.candidates[0].source, Source::Asda);
    assert_eq!(d.candidates[0].value, "https://asda.example/x.jpg");
    assert_eq!(
        d.current.as_deref(),
        Some("off"),
        "provenance of what we hold"
    );
}

#[test]
fn the_source_we_already_hold_is_not_a_candidate() {
    // Only the source our picture came from offers one → nothing to adopt.
    let p = product(Some(Source::Asda), true);
    let asda = listing(Source::Asda, Some("https://asda.example/x.jpg"));
    assert!(
        repo::picture_divergence(&p, &[asda], &HashMap::new()).is_none(),
        "same-source picture raises no divergence"
    );
}

#[test]
fn a_hand_uploaded_picture_is_never_nagged() {
    // Our own upload outranks every source and is never asked to be replaced.
    let p = product(Some(Source::User), true);
    let asda = listing(Source::Asda, Some("https://asda.example/x.jpg"));
    assert!(
        repo::picture_divergence(&p, &[asda], &HashMap::new()).is_none(),
        "a user picture is ours — no source can nag it"
    );
}

#[test]
fn with_no_picture_any_source_is_a_candidate() {
    // Nothing held yet: a source picture is an offer to fill, current is None.
    let p = product(None, false);
    let asda = listing(Source::Asda, Some("https://asda.example/x.jpg"));
    let d = repo::picture_divergence(&p, &[asda], &HashMap::new())
        .expect("a source picture surfaces when we have none");
    assert_eq!(d.candidates.len(), 1);
    assert_eq!(d.current, None, "no picture held → no current provenance");
}

#[test]
fn a_listing_without_a_picture_offers_nothing() {
    let p = product(Some(Source::Off), true);
    let asda = listing(Source::Asda, None);
    assert!(
        repo::picture_divergence(&p, &[asda], &HashMap::new()).is_none(),
        "a source with no image_url is not a picture candidate"
    );
}

#[tokio::test]
async fn a_picture_is_kept_or_adopted_but_never_over_an_upload() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000790".parse().unwrap();
    let (off_ext, asda_ext): (ExternalId, ExternalId) = (
        "pictest-off".parse().unwrap(),
        "pictest-asda".parse().unwrap(),
    );
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    for ext in [&off_ext, &asda_ext] {
        sqlx::query("DELETE FROM product_listings WHERE external_id = ?")
            .bind(ext)
            .execute(&pool)
            .await
            .unwrap();
    }

    // OFF seeds the product and lists a picture; Asda lists a different one.
    let p = upsert_external(
        &pool,
        Source::Off,
        &off_ext,
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("name"),
            image_url: Some("https://off.example/y.jpg"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    upsert_external(
        &pool,
        Source::Asda,
        &asda_ext,
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Name"),
            image_url: Some("https://asda.example/x.jpg"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // Pretend we hold OFF's picture (bypassing the SSRF fetch): 1 byte + provenance.
    sqlx::query("UPDATE products SET image = x'42', image_source = 'off' WHERE id = ?")
        .bind(p.id)
        .execute(&pool)
        .await
        .unwrap();

    // Asda's picture is a candidate against the OFF one we hold.
    let d = picture_divergence(&pool, p.id)
        .await
        .expect("picture divergence before settle");
    assert_eq!(d.candidates[0].source, Source::Asda);

    // Keep OFF's: settling records the current set → the divergence goes quiet.
    repo::reconcile(&pool, p.id, Some(repo::PictureChoice::Keep), &[])
        .await
        .unwrap();
    assert!(
        picture_divergence(&pool, p.id).await.is_none(),
        "a settled picture stays quiet while nothing changes"
    );

    // Asda changes its picture URL → the set changes → it resurfaces.
    upsert_external(
        &pool,
        Source::Asda,
        &asda_ext,
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Name"),
            image_url: Some("https://asda.example/x2.jpg"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let d = picture_divergence(&pool, p.id)
        .await
        .expect("a changed source picture re-surfaces the divergence");
    assert_eq!(d.candidates[0].value, "https://asda.example/x2.jpg");

    // Adopt Asda's: its bytes and provenance land, and the choice is settled.
    let adopt = || repo::PictureChoice::Adopt {
        source: Source::Asda,
        bytes: vec![0x07],
        mime: "image/png".into(),
    };
    repo::reconcile(&pool, p.id, Some(adopt()), &[])
        .await
        .unwrap();
    let held = repo::get_by_id(&pool, p.id).await.unwrap().unwrap();
    assert_eq!(held.image_source, Some(Source::Asda));
    assert_eq!(
        repo::get_image_by_id(&pool, p.id).await.unwrap(),
        Some((vec![0x07], "image/png".into()))
    );
    assert!(picture_divergence(&pool, p.id).await.is_none());

    // A hand upload since is not replaced by a source's picture.
    repo::set_image(&pool, &barcode, &[0x09], "image/jpeg")
        .await
        .unwrap();
    let refused = repo::reconcile(&pool, p.id, Some(adopt()), &[]).await;
    assert!(
        matches!(refused, Err(repo::ReconcileError::Refused(_))),
        "{refused:?}"
    );
    let (bytes, _) = repo::get_image_by_id(&pool, p.id).await.unwrap().unwrap();
    assert_eq!(bytes, vec![0x09]);
}

#[tokio::test]
async fn a_picture_cannot_be_stored_without_its_source() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000833".parse().unwrap();
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    let p = upsert_external(
        &pool,
        Source::Off,
        &ExternalId::from(&barcode),
        Some(&barcode),
        &repo::ListingFields::default(),
    )
    .await
    .unwrap();

    for (sql, what) in [
        (
            "UPDATE products SET image = x'42' WHERE id = ?",
            "bytes without a source",
        ),
        (
            "UPDATE products SET image_source = 'off' WHERE id = ?",
            "a source without bytes",
        ),
    ] {
        let refused = sqlx::query(sql).bind(p.id).execute(&pool).await;
        assert!(refused.is_err(), "{what} must be refused");
    }
}
