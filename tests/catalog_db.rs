//! The catalog/holding split against a real MariaDB: an item linked to a
//! catalog product resolves its display name/brand/image from the product; a
//! barcode-less item stands alone on its own name.

mod catalogue;
mod common;
#[path = "common/listing.rs"]
mod listing;

use life::db;
use life::inventory::repo as inv;
use life::inventory::types::{ItemCategory, NewItem};
use life::products::ids::{Barcode, ExternalId};
use life::products::repo as prod;
use life::products::source::Source;
use life::user_id::UserId;
use listing::upsert_external;

fn new_item(name: &str, barcode: Option<&str>) -> NewItem {
    NewItem {
        name: name.to_string(),
        category: ItemCategory::Food,
        quantity: Some(1.0),
        unit: None,
        expiry: None,
        expiry_precision: None,
        location_id: None,
        barcode: barcode.map(Into::into),
        product_id: None,
        name_source: None,
    }
}

#[tokio::test]
async fn item_resolves_through_catalog_product() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let user = UserId::new("catalog-test-user");
    // A catalogue key has to be EAN-shaped; the item side still carries whatever
    // was scanned, which is why `new_item` takes a `&str`.
    let barcode: Barcode = "9990000009999".parse().unwrap();
    // Clean any prior run.
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();

    // A catalog product (as the OFF lookup would cache it), with an image.
    catalogue::looked_up(
        &pool,
        &barcode,
        Some("Catalog Yoghurt"),
        Some("BrandY"),
        Some("950g"),
        Some((vec![1, 2, 3], "image/png".into())),
    )
    .await;

    // An item scanned to that barcode — its own name is a scribble that the
    // product name should override on read.
    let linked = inv::create_item(&pool, user, new_item("scribble", Some(barcode.as_str())))
        .await
        .unwrap();
    assert!(
        linked.product_id.is_some(),
        "barcoded item links to the catalog product"
    );
    assert_eq!(
        linked.name, "Catalog Yoghurt",
        "display name comes from the product"
    );
    assert_eq!(linked.brand.as_deref(), Some("BrandY"));
    assert_eq!(linked.barcode.as_deref(), Some(barcode.as_str()));
    assert!(linked.has_image, "product image surfaces on the item");

    // A barcode-less one-off stands alone on its own name.
    let loose = inv::create_item(&pool, user, new_item("Loose soup", None))
        .await
        .unwrap();
    assert!(loose.product_id.is_none());
    assert_eq!(loose.name, "Loose soup");
    assert!(!loose.has_image);

    // Both appear in the complete list, resolved.
    let all = inv::list_items(&pool, user).await.unwrap();
    let names: Vec<_> = all.iter().map(|i| i.name.as_str()).collect();
    assert!(names.contains(&"Catalog Yoghurt"));
    assert!(names.contains(&"Loose soup"));
}

#[tokio::test]
async fn item_links_to_barcodeless_shop_product_by_id() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let user = UserId::new("catalog-shoplink-user");
    let external_id: ExternalId = "cat-test-ln-777777".parse().unwrap();
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM products WHERE source = 'waitrose' AND external_id = ?")
        .bind(&external_id)
        .execute(&pool)
        .await
        .unwrap();

    // A shop product has no EAN barcode — only the shop's own external id.
    let product = upsert_external(
        &pool,
        Source::Waitrose,
        &external_id,
        None, // barcodeless shop product
        &prod::ListingFields {
            raw_name: Some("Waitrose Cheddar"),
            brand: Some("Waitrose"),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    prod::reconcile(
        &pool,
        product.id,
        Some(prod::PictureChoice::Adopt {
            source: Source::Waitrose,
            bytes: vec![9, 8, 7],
            mime: "image/jpeg".into(),
        }),
        &[],
    )
    .await
    .unwrap();

    // Linking is only reachable via an explicit product_id — there's no barcode.
    let mut req = new_item("my scribble", None);
    req.product_id = Some(product.id);
    let linked = inv::create_item(&pool, user, req).await.unwrap();
    assert_eq!(
        linked.product_id,
        Some(product.id),
        "explicit link honoured"
    );
    assert_eq!(
        linked.name, "Waitrose Cheddar",
        "display name resolves from the shop product"
    );
    assert_eq!(linked.brand.as_deref(), Some("Waitrose"));
    assert!(
        linked.barcode.is_none(),
        "shop product carries no barcode to surface"
    );
    assert!(linked.has_image, "shop image surfaces on the linked item");

    // Re-linking via update keeps the association.
    let mut upd = new_item("my scribble", None);
    upd.product_id = Some(product.id);
    let updated = inv::update_item(&pool, user, linked.id, upd)
        .await
        .unwrap()
        .expect("item exists");
    assert_eq!(updated.product_id, Some(product.id));
    assert_eq!(updated.name, "Waitrose Cheddar");
}
