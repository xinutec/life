//! A product's facts as its page shows them.

use anyhow::Result;
use life::products::ids::ProductId;
use life::products::nutrition::ProductFacts;
use life::products::repo;
use sqlx::MySqlPool;

/// Every source's facts, merged by precedence and the picks made.
pub(crate) async fn facts_for(pool: &MySqlPool, product_id: ProductId) -> Result<ProductFacts> {
    let by_source = repo::facts_by_source(pool, product_id).await?;
    let prefs = repo::fact_source_prefs(pool, product_id).await?;
    Ok(repo::merge_facts(&by_source, &prefs))
}
