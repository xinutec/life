//! A product to test on.

use anyhow::Result;
use life::products::ids::{Barcode, ExternalId};
use life::products::ingest::{FactsUpdate, SourceAccount};
use life::products::repo::{self, ListingFields};
use life::products::source::Source;
use life::products::types::Product;
use sqlx::MySqlPool;

/// A listing alone, with no price, facts or picture: `ingest` with nothing more to
/// say. A barcode lands it on the shared product.
pub(crate) async fn upsert_external(
    pool: &MySqlPool,
    source: Source,
    external_id: &ExternalId,
    barcode: Option<&Barcode>,
    fields: &ListingFields<'_>,
) -> Result<Product> {
    let owned = |v: Option<&str>| v.map(str::to_string);
    let account = SourceAccount {
        source,
        external_id: external_id.clone(),
        barcode: barcode.cloned(),
        name: owned(fields.raw_name),
        brand: owned(fields.brand),
        quantity_label: owned(fields.quantity_label),
        url: owned(fields.url),
        image_url: owned(fields.image_url),
        raw_json: owned(fields.raw_json),
        price: None,
        facts: FactsUpdate::None,
    };
    repo::ingest(pool, &account, None).await
}
