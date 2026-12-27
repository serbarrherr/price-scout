//! SQLite storage for products, their price history and pending notifications.

use std::{path::Path, time::Duration};

use price_scout_core::{Price, Product, ProductUrl, Store};
use serde::Serialize;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::notify::Message;

/// A product with its latest known price. Times are Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedProduct {
    pub id: i64,
    pub url: ProductUrl,
    pub title: String,
    /// `None` when out of stock.
    pub price: Option<Price>,
    pub checked_at: i64,
    /// Why the last check failed, if it did.
    pub last_error: Option<String>,
}

impl TrackedProduct {
    pub const fn store(&self) -> Store {
        self.url.store()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PricePoint {
    pub price_cents: Option<Price>,
    pub recorded_at: i64,
}

#[derive(sqlx::FromRow)]
struct ProductRow {
    id: i64,
    url: String,
    title: String,
    price_cents: Option<i64>,
    checked_at: i64,
    last_error: Option<String>,
}

impl TryFrom<ProductRow> for TrackedProduct {
    type Error = sqlx::Error;

    fn try_from(row: ProductRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            url: ProductUrl::parse(&row.url).map_err(decode)?,
            title: row.title,
            price: row.price_cents.map(price_from_sql).transpose()?,
            checked_at: row.checked_at,
            last_error: row.last_error,
        })
    }
}

fn decode(error: impl std::error::Error + Send + Sync + 'static) -> sqlx::Error {
    sqlx::Error::Decode(Box::new(error))
}

fn price_from_sql(cents: i64) -> Result<Price, sqlx::Error> {
    u64::try_from(cents).map(Price::from_cents).map_err(decode)
}

fn price_to_sql(price: Price) -> Result<i64, sqlx::Error> {
    i64::try_from(price.cents()).map_err(|error| sqlx::Error::Encode(Box::new(error)))
}

const SELECT_PRODUCT: &str = "
    SELECT id, url, title, checked_at, last_error,
           (SELECT price_cents FROM price_history
            WHERE product_id = products.id ORDER BY id DESC LIMIT 1) AS price_cents
    FROM products";

#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    pub async fn open(path: &Path) -> Result<Self, sqlx::Error> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));
        Self::connect(options).await
    }

    pub async fn in_memory() -> Result<Self, sqlx::Error> {
        Self::connect(SqliteConnectOptions::new().in_memory(true)).await
    }

    async fn connect(options: SqliteConnectOptions) -> Result<Self, sqlx::Error> {
        // SQLite allows one writer at a time. A single long-lived connection is
        // plenty for one household and rules out lock contention.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options.foreign_keys(true))
            .await?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Self { pool })
    }

    pub async fn products(&self) -> Result<Vec<TrackedProduct>, sqlx::Error> {
        let rows: Vec<ProductRow> = sqlx::query_as(&format!("{SELECT_PRODUCT} ORDER BY id"))
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter().map(TryInto::try_into).collect()
    }

    /// Products not checked since `before`, the most outdated first.
    pub async fn products_due(&self, before: i64) -> Result<Vec<TrackedProduct>, sqlx::Error> {
        let query = format!("{SELECT_PRODUCT} WHERE checked_at <= ? ORDER BY checked_at, id");
        let rows: Vec<ProductRow> = sqlx::query_as(&query)
            .bind(before)
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter().map(TryInto::try_into).collect()
    }

    pub async fn find(&self, url: &ProductUrl) -> Result<Option<TrackedProduct>, sqlx::Error> {
        let row: Option<ProductRow> = sqlx::query_as(&format!("{SELECT_PRODUCT} WHERE url = ?"))
            .bind(url.as_str())
            .fetch_optional(&self.pool)
            .await?;
        row.map(TryInto::try_into).transpose()
    }

    /// Starts tracking a product. Does nothing if its URL is already tracked.
    pub async fn add(
        &self,
        url: &ProductUrl,
        product: &Product,
        now: i64,
    ) -> Result<(), sqlx::Error> {
        let price = product.price.map(price_to_sql).transpose()?;
        let mut tx = self.pool.begin().await?;
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO products (url, title, checked_at) VALUES (?, ?, ?)
             ON CONFLICT (url) DO NOTHING RETURNING id",
        )
        .bind(url.as_str())
        .bind(&product.title)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = id {
            insert_price(&mut tx, id, price, now).await?;
        }
        tx.commit().await
    }

    /// Returns whether the product existed.
    pub async fn remove(&self, id: i64) -> Result<bool, sqlx::Error> {
        let result = sqlx::query("DELETE FROM products WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Price changes of a product, oldest first, or `None` if it is not tracked.
    pub async fn history(&self, id: i64) -> Result<Option<Vec<PricePoint>>, sqlx::Error> {
        let rows: Vec<(Option<i64>, i64)> = sqlx::query_as(
            "SELECT price_cents, recorded_at FROM price_history WHERE product_id = ? ORDER BY id",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        // Every product has at least the price it was added with.
        if rows.is_empty() {
            return Ok(None);
        }
        rows.into_iter()
            .map(|(cents, recorded_at)| {
                Ok(PricePoint {
                    price_cents: cents.map(price_from_sql).transpose()?,
                    recorded_at,
                })
            })
            .collect::<Result<_, _>>()
            .map(Some)
    }

    /// Saves a successful check. A new price and its notification are stored
    /// together, so a crash cannot leave one without the other.
    pub async fn record_price(
        &self,
        product: &TrackedProduct,
        price: Option<Price>,
        message: Option<&Message>,
        now: i64,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let updated =
            sqlx::query("UPDATE products SET checked_at = ?, last_error = NULL WHERE id = ?")
                .bind(now)
                .bind(product.id)
                .execute(&mut *tx)
                .await?;
        // The product may have been removed while its page was downloading.
        if updated.rows_affected() == 0 {
            return Ok(());
        }
        if price != product.price {
            let price = price.map(price_to_sql).transpose()?;
            insert_price(&mut tx, product.id, price, now).await?;
        }
        if let Some(message) = message {
            let message = serde_json::to_string(message)
                .map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
            sqlx::query("INSERT INTO outbox (product_id, message) VALUES (?, ?)")
                .bind(product.id)
                .bind(message)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await
    }

    /// Saves a failed check, leaving the last known price untouched.
    pub async fn record_failure(&self, id: i64, error: &str, now: i64) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE products SET checked_at = ?, last_error = ? WHERE id = ?")
            .bind(now)
            .bind(error)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn pending_messages(&self) -> Result<Vec<(i64, Message)>, sqlx::Error> {
        let rows: Vec<(i64, String)> = sqlx::query_as("SELECT id, message FROM outbox ORDER BY id")
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter()
            .map(|(id, message)| Ok((id, serde_json::from_str(&message).map_err(decode)?)))
            .collect()
    }

    pub async fn mark_delivered(&self, message_id: i64) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM outbox WHERE id = ?")
            .bind(message_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

async fn insert_price(
    tx: &mut sqlx::SqliteConnection,
    product_id: i64,
    cents: Option<i64>,
    now: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO price_history (product_id, price_cents, recorded_at) VALUES (?, ?, ?)",
    )
    .bind(product_id)
    .bind(cents)
    .bind(now)
    .execute(tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn with_product(cents: u64) -> (Database, TrackedProduct) {
        let db = Database::in_memory().await.unwrap();
        let url = ProductUrl::parse("https://www.neobyte.es/pc-1.html").unwrap();
        let product = Product {
            title: "PC".to_owned(),
            price: Some(Price::from_cents(cents)),
        };
        db.add(&url, &product, 100).await.unwrap();
        // Adding it twice must not duplicate anything.
        db.add(&url, &product, 200).await.unwrap();
        let tracked = db.find(&url).await.unwrap().unwrap();
        (db, tracked)
    }

    fn prices(history: Option<Vec<PricePoint>>) -> Vec<Option<u64>> {
        let points = history.unwrap().into_iter();
        points.map(|p| p.price_cents.map(Price::cents)).collect()
    }

    #[tokio::test]
    async fn history_only_grows_when_the_price_changes() {
        let (db, product) = with_product(1_000).await;
        assert_eq!(product.checked_at, 100);

        db.record_price(&product, product.price, None, 300)
            .await
            .unwrap();
        db.record_price(&product, None, None, 400).await.unwrap();

        assert_eq!(
            prices(db.history(product.id).await.unwrap()),
            [Some(1_000), None]
        );
        let product = &db.products().await.unwrap()[0];
        assert_eq!((product.price, product.checked_at), (None, 400));
    }

    #[tokio::test]
    async fn failures_keep_the_last_price() {
        let (db, product) = with_product(1_000).await;
        db.record_failure(product.id, "blocked", 300).await.unwrap();

        let failed = &db.products().await.unwrap()[0];
        assert_eq!(failed.price, product.price);
        assert_eq!(failed.last_error.as_deref(), Some("blocked"));
        assert!(db.products_due(299).await.unwrap().is_empty());
        assert_eq!(db.products_due(300).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn removing_a_product_removes_everything_about_it() {
        let (db, product) = with_product(1_000).await;
        let price = Some(Price::from_cents(900));
        let message = Message::for_change(&product, price);
        db.record_price(&product, price, message.as_ref(), 300)
            .await
            .unwrap();
        assert_eq!(db.pending_messages().await.unwrap().len(), 1);

        assert!(db.remove(product.id).await.unwrap());
        assert!(!db.remove(product.id).await.unwrap());
        assert!(db.pending_messages().await.unwrap().is_empty());
        assert_eq!(db.history(product.id).await.unwrap(), None);

        // A check that was under way when the product was removed.
        db.record_price(&product, None, None, 400).await.unwrap();
        assert!(db.products().await.unwrap().is_empty());
    }
}
