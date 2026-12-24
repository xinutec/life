//! Product facts against a real MariaDB: storing a product's nutrition panel,
//! ingredients, allergens, and dietary flags, then reading them back — plus the
//! whole-product REPLACE semantics of a re-lookup.

mod common;
#[path = "common/facts.rs"]
mod facts;
#[path = "common/listing.rs"]
mod listing;

use std::collections::BTreeMap;

use facts::facts_for;
use life::db;
use life::products::ids::{Barcode, ExternalId};
use life::products::nutrition::{Allergen, Claim, DietaryFlag, Nutrition, Presence, ProductFacts};
use life::products::source::Source;
use life::products::{brandbank, repo};
use listing::upsert_external;

const OALTY_BRANDBANK: &str = include_str!("fixtures/asda_brandbank_oalty.json");

fn nutrition() -> Nutrition {
    Nutrition {
        basis: "100g".parse().unwrap(),
        serving_size: Some("40g".into()),
        energy_kj: Some(1500.0),
        energy_kcal: Some(356.0),
        fat_g: Some(6.5),
        saturates_g: Some(1.2),
        carbohydrate_g: Some(60.0),
        sugars_g: Some(1.0),
        fibre_g: Some(10.0),
        protein_g: Some(11.0),
        salt_g: Some(0.1),
        extra: BTreeMap::from([("sodium".into(), 0.04)]),
    }
}

/// What a source that says nothing else declares.
fn only_allergens(allergens: Vec<Allergen>) -> ProductFacts {
    ProductFacts {
        nutrition: None,
        ingredients: None,
        allergens,
        dietary: Vec::new(),
    }
}

fn only_dietary(dietary: Vec<DietaryFlag>) -> ProductFacts {
    ProductFacts {
        dietary,
        ..only_allergens(Vec::new())
    }
}

#[tokio::test]
async fn store_and_read_facts_then_replace_on_relookup() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000456".parse().unwrap();
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();

    let product = upsert_external(
        &pool,
        Source::Off,
        &ExternalId::from(&barcode),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Porridge Oats"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // A product with no facts yet reads back empty.
    let empty = facts_for(&pool, product.id).await.unwrap();
    assert!(empty.nutrition.is_none());
    assert!(empty.ingredients.is_none());
    assert!(empty.allergens.is_empty());
    assert!(empty.dietary.is_empty());

    let facts = ProductFacts {
        nutrition: Some(nutrition()),
        ingredients: Some("Wholegrain oats (95%), sugar".into()),
        allergens: vec![
            Allergen {
                allergen: "nuts".parse().unwrap(),
                presence: Presence::MayContain,
            },
            Allergen {
                allergen: "gluten".parse().unwrap(),
                presence: Presence::Contains,
            },
        ],
        dietary: vec![
            DietaryFlag {
                flag: "vegan".parse().unwrap(),
                value: Claim::Yes,
            },
            DietaryFlag {
                flag: "palm_oil_free".parse().unwrap(),
                value: Claim::Maybe,
            },
        ],
    };
    repo::store_facts(&pool, product.id, &facts, Source::Off)
        .await
        .unwrap();

    let read = facts_for(&pool, product.id).await.unwrap();
    // Nutrition round-trips, extra JSON included.
    let n = read.nutrition.expect("nutrition");
    assert_eq!(n.basis.as_str(), "100g");
    assert_eq!(n.serving_size.as_deref(), Some("40g"));
    assert_eq!(n.energy_kcal, Some(356.0));
    assert_eq!(n.salt_g, Some(0.1));
    assert_eq!(n.extra.get("sodium"), Some(&0.04));
    assert_eq!(
        read.ingredients.as_deref(),
        Some("Wholegrain oats (95%), sugar")
    );
    // Allergens and dietary come back sorted by their key.
    assert_eq!(
        read.allergens
            .iter()
            .map(|a| (a.allergen.as_str(), a.presence))
            .collect::<Vec<_>>(),
        vec![
            ("gluten", Presence::Contains),
            ("nuts", Presence::MayContain)
        ]
    );
    assert_eq!(
        read.dietary
            .iter()
            .map(|d| (d.flag.as_str(), d.value))
            .collect::<Vec<_>>(),
        vec![("palm_oil_free", Claim::Maybe), ("vegan", Claim::Yes)]
    );

    // A re-lookup restates facts in full: the old allergen/flag sets are replaced,
    // not merged. Here the product turns out to have no allergens and one flag.
    let restated = ProductFacts {
        nutrition: Some(Nutrition {
            salt_g: Some(0.2),
            ..nutrition()
        }),
        ingredients: Some("Wholegrain oats (100%)".into()),
        allergens: vec![],
        dietary: vec![DietaryFlag {
            flag: "vegan".parse().unwrap(),
            value: Claim::Yes,
        }],
    };
    repo::store_facts(&pool, product.id, &restated, Source::Off)
        .await
        .unwrap();

    let read = facts_for(&pool, product.id).await.unwrap();
    assert_eq!(read.nutrition.unwrap().salt_g, Some(0.2), "panel updated");
    assert_eq!(read.ingredients.as_deref(), Some("Wholegrain oats (100%)"));
    assert!(read.allergens.is_empty(), "allergens replaced, not merged");
    assert_eq!(read.dietary.len(), 1, "flags replaced");

    // Deleting the product cascades every facts row it still has.
    let tables = [
        "SELECT COUNT(*) FROM product_nutrition WHERE product_id = ?",
        "SELECT COUNT(*) FROM product_ingredients WHERE product_id = ?",
        "SELECT COUNT(*) FROM product_dietary_flags WHERE product_id = ?",
    ];
    for sql in tables {
        let (count,): (i64,) = sqlx::query_as(sql)
            .bind(product.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(count > 0, "nothing to cascade: {sql}");
    }
    sqlx::query("DELETE FROM products WHERE id = ?")
        .bind(product.id)
        .execute(&pool)
        .await
        .unwrap();
    for sql in tables {
        let (count,): (i64,) = sqlx::query_as(sql)
            .bind(product.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0, "{sql}");
    }
}

#[tokio::test]
async fn two_sources_dietary_claims_coexist_and_merge() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000654".parse().unwrap();
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    let product = upsert_external(
        &pool,
        Source::Off,
        &ExternalId::from(&barcode),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Oat Drink"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // Open Food Facts' ingredient analysis: a guess on vegan, firm on palm oil.
    repo::store_facts(
        &pool,
        product.id,
        &only_dietary(vec![
            DietaryFlag {
                flag: "vegan".parse().unwrap(),
                value: Claim::Maybe,
            },
            DietaryFlag {
                flag: "palm_oil_free".parse().unwrap(),
                value: Claim::Yes,
            },
            DietaryFlag {
                flag: "vegetarian".parse().unwrap(),
                value: Claim::No,
            },
        ]),
        Source::Off,
    )
    .await
    .unwrap();

    // Asda's lifestyle tags for the same product: firm claims, 'yes'-only.
    repo::store_facts(
        &pool,
        product.id,
        &only_dietary(vec![
            DietaryFlag {
                flag: "vegan".parse().unwrap(),
                value: Claim::Yes,
            },
            DietaryFlag {
                flag: "vegetarian".parse().unwrap(),
                value: Claim::Yes,
            },
        ]),
        Source::Asda,
    )
    .await
    .unwrap();

    let read = |flag: &str, facts: &life::products::nutrition::ProductFacts| {
        facts
            .dietary
            .iter()
            .find(|d| d.flag.as_str() == flag)
            .map(|d| d.value)
    };
    let facts = facts_for(&pool, product.id).await.unwrap();
    assert_eq!(
        read("vegan", &facts),
        Some(Claim::Yes),
        "a firm claim settles a maybe"
    );
    assert_eq!(
        read("palm_oil_free", &facts),
        Some(Claim::Yes),
        "OFF's own claim survives"
    );
    assert_eq!(
        read("vegetarian", &facts),
        Some(Claim::Maybe),
        "sources disagree — say so rather than over-claim"
    );

    // Re-looking-up the barcode on OFF restates OFF's flags, and must NOT wipe
    // Asda's.
    repo::store_facts(
        &pool,
        product.id,
        &only_dietary(vec![DietaryFlag {
            flag: "vegan".parse().unwrap(),
            value: Claim::Maybe,
        }]),
        Source::Off,
    )
    .await
    .unwrap();
    let facts = facts_for(&pool, product.id).await.unwrap();
    assert_eq!(
        read("vegan", &facts),
        Some(Claim::Yes),
        "Asda's claim survives an OFF re-lookup"
    );
    assert_eq!(
        read("vegetarian", &facts),
        Some(Claim::Yes),
        "and OFF dropping its own claim leaves Asda's standing"
    );
}

#[tokio::test]
async fn two_sources_nutrition_allergens_ingredients_coexist_and_merge() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000655".parse().unwrap();
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    let product = upsert_external(
        &pool,
        Source::Off,
        &ExternalId::from(&barcode),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Oat Drink"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // OFF: a crowd panel + ingredients, and milk only as a trace.
    repo::store_facts(
        &pool,
        product.id,
        &ProductFacts {
            nutrition: Some(Nutrition {
                salt_g: Some(0.1),
                ..nutrition()
            }),
            ingredients: Some("crowd-entered ingredients".into()),
            allergens: vec![Allergen {
                allergen: "milk".parse().unwrap(),
                presence: Presence::MayContain,
            }],
            dietary: vec![],
        },
        Source::Off,
    )
    .await
    .unwrap();

    // Asda (Brandbank): its own panel + ingredients, milk declared, soya added.
    repo::store_facts(
        &pool,
        product.id,
        &ProductFacts {
            nutrition: Some(Nutrition {
                salt_g: Some(0.9),
                ..nutrition()
            }),
            ingredients: Some("Water, Oats 10%".into()),
            allergens: vec![
                Allergen {
                    allergen: "milk".parse().unwrap(),
                    presence: Presence::Contains,
                },
                Allergen {
                    allergen: "soya".parse().unwrap(),
                    presence: Presence::Contains,
                },
            ],
            dietary: vec![],
        },
        Source::Asda,
    )
    .await
    .unwrap();

    let facts = facts_for(&pool, product.id).await.unwrap();
    // Nutrition + ingredients: the retailer's panel wins whole (not blended).
    assert_eq!(
        facts.nutrition.unwrap().salt_g,
        Some(0.9),
        "Asda's panel is shown, not OFF's or an average"
    );
    assert_eq!(facts.ingredients.as_deref(), Some("Water, Oats 10%"));
    // Allergens union, most-severe presence winning.
    assert_eq!(
        facts
            .allergens
            .iter()
            .map(|a| (a.allergen.as_str(), a.presence))
            .collect::<Vec<_>>(),
        vec![
            ("milk", Presence::Contains),
            ("soybeans", Presence::Contains)
        ],
        "milk upgraded to 'contains'; soya kept though OFF was silent"
    );

    // OFF re-lookup restates only OFF's rows — Asda's facts survive.
    repo::store_facts(
        &pool,
        product.id,
        &ProductFacts {
            nutrition: Some(Nutrition {
                salt_g: Some(0.1),
                ..nutrition()
            }),
            ingredients: Some("crowd-entered ingredients v2".into()),
            allergens: vec![],
            dietary: vec![],
        },
        Source::Off,
    )
    .await
    .unwrap();
    let facts = facts_for(&pool, product.id).await.unwrap();
    assert_eq!(
        facts.nutrition.unwrap().salt_g,
        Some(0.9),
        "Asda's panel still wins after an OFF re-lookup"
    );
    assert_eq!(facts.ingredients.as_deref(), Some("Water, Oats 10%"));
    assert!(
        facts.allergens.iter().any(|a| a.allergen == "soybeans"),
        "Asda's soya allergen survives OFF clearing its own"
    );
}

#[tokio::test]
async fn real_brandbank_facts_parse_store_and_read_back() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "7394376616228".parse().unwrap(); // the real Oalty EAN from the fixture
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    let product = upsert_external(
        &pool,
        Source::Asda,
        &"6163443".parse::<ExternalId>().unwrap(),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Oalty Oat Drink Barista Edition 1L Long Life"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // The whole chain the endpoint runs: parse the page blob, store as 'asda'.
    let facts = brandbank::parse(OALTY_BRANDBANK).expect("parse Brandbank");
    repo::store_facts(&pool, product.id, &facts, Source::Asda)
        .await
        .unwrap();

    let read = facts_for(&pool, product.id).await.unwrap();
    let n = read.nutrition.expect("panel");
    assert_eq!(n.basis.as_str(), "100ml");
    assert_eq!(n.energy_kj, Some(257.0));
    assert_eq!(n.salt_g, Some(0.1));
    assert!(
        read.ingredients
            .as_deref()
            .unwrap()
            .starts_with("Water, Oats 10%")
    );
    assert!(
        read.allergens.iter().any(|a| a.allergen == "gluten"),
        "Oats declared, as the gluten OFF files them under"
    );
    let vegan = read.dietary.iter().find(|d| d.flag.as_str() == "vegan");
    assert_eq!(vegan.map(|d| d.value), Some(Claim::Yes));
    assert!(
        read.dietary.iter().any(|d| d.flag.as_str() == "milk_free"),
        "free-from booleans became dietary flags"
    );
}

/// A replace that fails partway keeps the source's previous set: `facts_for`
/// unions sources, so a half-applied replace would read as "no nut allergen".
/// A value too long for `allergen` VARCHAR(48) makes the database itself fail
/// the write mid-way.
#[tokio::test]
async fn a_failed_allergen_replace_keeps_the_previous_set() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000459".parse().unwrap();
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    let product = upsert_external(
        &pool,
        Source::Off,
        &ExternalId::from(&barcode),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Nut Bar"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let declared = |a: &str| Allergen {
        allergen: a.parse().unwrap(),
        presence: Presence::Contains,
    };
    repo::store_facts(
        &pool,
        product.id,
        &only_allergens(vec![declared("nuts"), declared("milk")]),
        Source::Asda,
    )
    .await
    .unwrap();

    // A second allergen too long for the column: the first INSERT of this batch
    // succeeds, the second fails, and the DELETE must roll back with it.
    let err = repo::store_facts(
        &pool,
        product.id,
        &only_allergens(vec![declared("soya"), declared(&"x".repeat(64))]),
        Source::Asda,
    )
    .await;
    assert!(err.is_err(), "an over-long allergen must be rejected");

    let facts = facts_for(&pool, product.id).await.unwrap();
    let mut kept: Vec<&str> = facts
        .allergens
        .iter()
        .map(|a| a.allergen.as_str())
        .collect();
    kept.sort_unstable();
    assert_eq!(
        kept,
        ["milk", "nuts"],
        "the rejected replace must roll back whole — not drop the declared allergens"
    );
}

#[tokio::test]
async fn allergens_stored_under_a_retailers_names_read_as_off_ids() {
    let url = common::test_db_url();
    let pool = db::connect(&url).await.expect("connect");
    db::migrate(&pool).await.expect("migrate");

    let barcode: Barcode = "5000000000466".parse().unwrap();
    sqlx::query("DELETE FROM products WHERE barcode = ?")
        .bind(&barcode)
        .execute(&pool)
        .await
        .unwrap();
    let product = upsert_external(
        &pool,
        Source::Off,
        &ExternalId::from(&barcode),
        Some(&barcode),
        &repo::ListingFields {
            raw_name: Some("Malt Loaf"),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    // Rows written before the names were mapped, as Brandbank words.
    for (allergen, presence) in [("wheat", "may_contain"), ("barley", "contains")] {
        sqlx::query(
            "INSERT INTO product_allergens (product_id, allergen, presence, source) \
             VALUES (?, ?, ?, 'asda')",
        )
        .bind(product.id)
        .bind(allergen)
        .bind(presence)
        .execute(&pool)
        .await
        .unwrap();
    }

    let by_source = repo::facts_by_source(&pool, product.id).await.unwrap();
    let asda: Vec<(&str, Presence)> = by_source[0]
        .facts
        .allergens
        .iter()
        .map(|a| (a.allergen.as_str(), a.presence))
        .collect();
    assert_eq!(asda, [("gluten", Presence::Contains)]);

    // Writing both names again stores the one id, not two rows for one key.
    let named = |a: &str| Allergen {
        allergen: a.parse().unwrap(),
        presence: Presence::Contains,
    };
    repo::store_facts(
        &pool,
        product.id,
        &only_allergens(vec![named("Wheat"), named("Barley")]),
        Source::Asda,
    )
    .await
    .unwrap();
    let facts = facts_for(&pool, product.id).await.unwrap();
    assert_eq!(facts.allergens, [named("gluten")]);
}
