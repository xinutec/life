//! Purchases against a real MariaDB: what was paid, where, and whether it can
//! still be found after the catalogue changes underneath it.

mod common;

use life::db;
use life::products::ids::ProductId;
use life::products::prices::Currency;
use life::purchases::repo::{self, BoughtItem};
use life::purchases::types::NewPurchase;
use life::user_id::UserId;

async fn product(pool: &sqlx::MySqlPool, barcode: &str, name: &str) -> ProductId {
    sqlx::query(
        "INSERT INTO products (barcode, name) VALUES (?, ?) \
         ON DUPLICATE KEY UPDATE name = VALUES(name)",
    )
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

/// A bare cupboard row to hang a purchase on. Real, because `purchases.item_id`
/// is a foreign key — a made-up id would be rejected, which is the point of it.
async fn item_row(
    pool: &sqlx::MySqlPool,
    user: UserId<'_>,
    name: &str,
) -> life::inventory::types::ItemId {
    sqlx::query("INSERT INTO items (user_id, name, category) VALUES (?, ?, 'food')")
        .bind(user)
        .bind(name)
        .execute(pool)
        .await
        .expect("insert item")
        .last_insert_id()
        .into()
}

fn paid(shop: &str, amount_minor: i64) -> NewPurchase {
    NewPurchase {
        shop: shop.into(),
        amount_minor,
        currency: Currency::gbp(),
        bought_on: None,
        warranty_months: None,
    }
}

#[tokio::test]
async fn a_purchase_survives_being_relinked_to_a_different_product() {
    // The reason a purchase carries barcode AND product id AND name. An item can
    // be linked to the WRONG product with every barcode agreeing, so relinking is
    // a normal correction — and it must not orphan what was spent.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-purchases");
    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");

    let wrong = product(&pool, "9995500000001", "Organic Honey").await;
    let item = BoughtItem {
        id: item_row(&pool, user, "Blue dragon Oyster Sauce").await,
        product_id: Some(wrong),
        barcode: Some("9995500000001"),
        name: "Blue dragon Oyster Sauce",
        quantity: Some(150.0),
        unit: Some("ml"),
    };
    repo::record(&pool, user, &item, &paid("Waitrose", 330))
        .await
        .expect("record");

    let by_product = repo::history(&pool, user, Some(wrong), None)
        .await
        .expect("history");
    assert_eq!(by_product.len(), 1);
    assert_eq!(by_product[0].amount_minor, 330);
    assert_eq!(by_product[0].shop, "Waitrose");
    assert_eq!(
        by_product[0].name, "Blue dragon Oyster Sauce",
        "the name it was bought under is kept, not the catalogue's"
    );

    // The correction: the link was wrong, so it goes away.
    sqlx::query("UPDATE purchases SET product_id = NULL WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("unlink");

    let by_barcode = repo::history(&pool, user, None, Some("9995500000001"))
        .await
        .expect("history by barcode");
    assert_eq!(
        by_barcode.len(),
        1,
        "the barcode must still find a purchase whose product link was removed"
    );
    assert_eq!(by_barcode[0].amount_minor, 330);

    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up items");
}

#[tokio::test]
async fn deleting_a_product_keeps_the_purchase() {
    // ON DELETE SET NULL, never CASCADE. price_observations cascades because a
    // scrape series is meaningless without its listing; spending history is not,
    // and a catalogue tidy-up must never be able to erase it.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-purchases-cascade");
    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");

    let pid = product(&pool, "9995500000002", "Doomed Product").await;
    let item = BoughtItem {
        id: item_row(&pool, user, "Doomed Product").await,
        product_id: Some(pid),
        barcode: Some("9995500000002"),
        name: "Doomed Product",
        quantity: None,
        unit: None,
    };
    repo::record(&pool, user, &item, &paid("Asda", 199))
        .await
        .expect("record");

    sqlx::query("DELETE FROM products WHERE id = ?")
        .bind(pid)
        .execute(&pool)
        .await
        .expect("delete product");

    let left = repo::history(&pool, user, None, Some("9995500000002"))
        .await
        .expect("history");
    assert_eq!(left.len(), 1, "the purchase must outlive the product");
    assert!(
        left[0].product_id.is_none(),
        "its link is cleared, not cascaded"
    );

    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up items");
}

#[tokio::test]
async fn a_nonsense_price_is_refused_rather_than_stored() {
    // The whole value of this table is that its numbers are true. A stored
    // nonsense figure is indistinguishable from a real one afterwards.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-purchases-bad");
    let item = BoughtItem {
        id: item_row(&pool, user, "Something").await,
        product_id: None,
        barcode: None,
        name: "Something",
        quantity: None,
        unit: None,
    };

    assert!(
        repo::record(&pool, user, &item, &paid("Waitrose", -1))
            .await
            .is_err(),
        "a negative price is a bug or a fat finger, not a refund"
    );
    assert!(
        repo::record(&pool, user, &item, &paid("   ", 100))
            .await
            .is_err(),
        "a purchase with no shop cannot answer the question this table exists for"
    );
    assert!(
        "pounds".parse::<Currency>().is_err(),
        "currency must be ISO 4217, or amounts cannot be compared at all"
    );

    let none = repo::for_item(&pool, user, item.id)
        .await
        .expect("for item");
    assert!(none.is_empty(), "nothing was stored: {none:?}");
}

#[tokio::test]
async fn something_free_is_still_a_purchase() {
    // A free sample, the free half of a two-for-one: £0.00 is a true price.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-purchases-free");
    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");
    let item = BoughtItem {
        id: item_row(&pool, user, "Sample sachet").await,
        product_id: None,
        barcode: None,
        name: "Sample sachet",
        quantity: None,
        unit: None,
    };

    repo::record(&pool, user, &item, &paid("Waitrose", 0))
        .await
        .expect("a free purchase is recorded");
    let got = repo::for_item(&pool, user, item.id).await.expect("history");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].amount_minor, 0);

    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up items");
}

#[tokio::test]
async fn the_rate_is_quoted_per_kg_and_refused_when_the_pack_cannot_be_read() {
    // The pack is captured so £3.30 can be compared with £3.30, which needs a
    // RATE. Quoted per kg / per litre because that is the scale the shop prices
    // beside it already use ("£8.00/KG") — a rate nobody can compare against the
    // row below it is not worth showing.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-purchases-rate");
    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");

    /// One pack, and the rate it should work out to. Named rather than a
    /// 4-tuple of options, which nobody can read at the call site.
    struct Case {
        quantity: Option<f64>,
        unit: Option<&'static str>,
        amount_minor: i64,
        /// `None` = no rate should be quoted at all.
        want: Option<(i64, &'static str)>,
    }
    let case = |quantity, unit, amount_minor, want| Case {
        quantity,
        unit,
        amount_minor,
        want,
    };
    let cases = [
        // 425p for 594g -> £7.15/kg.
        case(Some(594.0), Some("g"), 425, Some((715, "KG"))),
        // The unit is normalised, not assumed: 2kg is the same dimension.
        case(Some(2.0), Some("kg"), 400, Some((200, "KG"))),
        case(Some(750.0), Some("ml"), 900, Some((1200, "L"))),
        // A unit `packsize::parse` refuses. An unreadable unit means the rate is
        // unknown; inventing a dimension would be worse than saying nothing.
        case(Some(3.0), Some("sachets"), 300, None),
        // Past £1,000,000/kg the pack was misread, not the price.
        case(Some(0.001), Some("g"), 425, None),
        // No pack at all — the common case for a hand-typed buy-list row.
        case(None, None, 300, None),
    ];

    for (
        i,
        Case {
            quantity,
            unit,
            amount_minor,
            want,
        },
    ) in cases.into_iter().enumerate()
    {
        let barcode = format!("99966000000{i:02}");
        let item = BoughtItem {
            id: item_row(&pool, user, "Thing").await,
            product_id: None,
            barcode: Some(&barcode),
            name: "Thing",
            quantity,
            unit,
        };
        repo::record(&pool, user, &item, &paid("Waitrose", amount_minor))
            .await
            .expect("record");
        let got = repo::history(&pool, user, None, Some(&barcode))
            .await
            .expect("history");
        let p = &got[0];
        assert_eq!(
            p.unit_price.map(|u| (u.amount_minor, u.measure.as_str())),
            want,
            "case {i}: {quantity:?} {unit:?} at {amount_minor}"
        );
    }

    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
    sqlx::query("DELETE FROM items WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up items");
}

#[tokio::test]
async fn a_hand_typed_row_is_reachable_by_its_item_and_by_nothing_else() {
    // A hand-typed buy-list row has no barcode and no catalogue
    // product, so `history` — which matches on those two — can never find it.
    // Every buy knows its item, so that is the key that always works.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-purchases-item");
    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");

    let id = item_row(&pool, user, "Milk").await;
    let item = BoughtItem {
        id,
        product_id: None,
        barcode: None,
        name: "Milk",
        quantity: Some(2.0),
        unit: Some("l"),
    };
    repo::record(&pool, user, &item, &paid("Waitrose", 250))
        .await
        .expect("record");

    let by_item = repo::for_item(&pool, user, id).await.expect("for_item");
    assert_eq!(by_item.len(), 1, "the item must find its own purchase");
    assert_eq!(by_item[0].amount_minor, 250);
    assert_eq!(by_item[0].item_id, Some(id));
    // 250p for 2 l -> £1.25/L. The rate must be filled the same way both
    // readers do it, or the two screens disagree about the same purchase.
    assert_eq!(
        by_item[0]
            .unit_price
            .map(|u| (u.amount_minor, u.measure.as_str())),
        Some((125, "L"))
    );

    // The spending record outlives the thing it bought.
    sqlx::query("DELETE FROM items WHERE id = ?")
        .bind(id)
        .execute(&pool)
        .await
        .expect("delete item");
    let (left,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM purchases WHERE user_id = ?")
        .bind(user)
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(
        left, 1,
        "deleting the item must not delete what was paid for it"
    );

    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
}

#[tokio::test]
async fn a_purchase_is_only_its_owners() {
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let mine = UserId::new("test-user-purchases-mine");
    let yours = UserId::new("test-user-purchases-yours");
    for u in [mine, yours] {
        sqlx::query("DELETE FROM purchases WHERE user_id = ?")
            .bind(u)
            .execute(&pool)
            .await
            .expect("clean");
    }

    let item = BoughtItem {
        id: item_row(&pool, mine, "Tea").await,
        product_id: None,
        barcode: Some("9995500000003"),
        name: "Tea",
        quantity: None,
        unit: None,
    };
    repo::record(&pool, mine, &item, &paid("Waitrose", 250))
        .await
        .expect("record");

    assert_eq!(
        repo::history(&pool, mine, None, Some("9995500000003"))
            .await
            .expect("history")
            .len(),
        1,
        "the barcode finds it for its owner"
    );
    let theirs = repo::history(&pool, yours, None, Some("9995500000003"))
        .await
        .expect("history");
    assert!(
        theirs.is_empty(),
        "what someone paid is nobody else's business"
    );

    for u in [mine, yours] {
        sqlx::query("DELETE FROM purchases WHERE user_id = ?")
            .bind(u)
            .execute(&pool)
            .await
            .expect("clean up");
    }
}

#[tokio::test]
async fn a_removed_purchase_is_in_the_trash_with_its_receipt_and_comes_back() {
    // One tap removes a purchase, so it must be undoable. A hard delete would
    // also unlink its receipt (`item_files.purchase_id` is ON DELETE SET NULL),
    // which re-creating the purchase could not repair.
    let pool = db::connect(&common::test_db_url()).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");
    let user = UserId::new("test-user-purchases-trash");
    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean");

    let id = item_row(&pool, user, "Kettle").await;
    let item = BoughtItem {
        id,
        product_id: None,
        barcode: None,
        name: "Kettle",
        quantity: None,
        unit: None,
    };
    let purchase = repo::record(&pool, user, &item, &paid("Argos", 2999))
        .await
        .expect("record");
    let receipt = life::files::repo::add(
        &pool,
        user,
        id,
        Some(purchase),
        "receipt.pdf",
        "application/pdf",
        b"%PDF",
    )
    .await
    .expect("attach receipt");

    assert!(
        repo::remove(&pool, user, id, purchase)
            .await
            .expect("remove")
    );
    assert!(
        repo::for_item(&pool, user, id)
            .await
            .expect("for_item")
            .is_empty()
    );
    let trash = life::trash::repo::list(&pool, user).await.expect("trash");
    assert!(
        trash
            .iter()
            .any(|e| e.kind == life::trash::TrashKind::Purchase && e.ref_ == purchase.to_string()),
        "a removed purchase is listed in the trash"
    );

    assert!(
        life::trash::repo::restore(
            &pool,
            user,
            life::trash::TrashKind::Purchase,
            &purchase.to_string()
        )
        .await
        .expect("restore")
    );
    let back = repo::for_item(&pool, user, id).await.expect("for_item");
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].amount_minor, 2999);
    let (linked,): (Option<life::purchases::types::PurchaseId>,) =
        sqlx::query_as("SELECT purchase_id FROM item_files WHERE id = ?")
            .bind(receipt)
            .fetch_one(&pool)
            .await
            .expect("receipt");
    assert_eq!(
        linked,
        Some(purchase),
        "the receipt is still the purchase's"
    );
    assert!(
        !life::trash::repo::restore(
            &pool,
            user,
            life::trash::TrashKind::Purchase,
            &purchase.to_string()
        )
        .await
        .expect("restore again"),
        "restoring twice is a no-op"
    );

    sqlx::query("DELETE FROM purchases WHERE user_id = ?")
        .bind(user)
        .execute(&pool)
        .await
        .expect("clean up");
}
