//! SQLite storage for products, their price history and who follows them.

mod accounts;

use std::{path::Path, time::Duration};

pub use accounts::User;
use price_scout_core::{Price, Product, ProductUrl, Store};
use serde::Serialize;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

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
    /// First of the failed checks in a row, if the last one failed.
    pub failing_since: Option<i64>,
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

/// A price that differs from the one before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub id: i64,
    pub url: ProductUrl,
    pub title: String,
    pub old: Option<Price>,
    pub new: Option<Price>,
}

/// A product whose price has not been readable for a long time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outage {
    pub id: i64,
    pub url: ProductUrl,
    pub title: String,
}

/// News after a given point. Asking again from `last_id` continues the feed.
#[derive(Debug, PartialEq, Eq)]
pub struct Changes {
    pub last_id: i64,
    pub changes: Vec<Change>,
    /// Those still going on.
    pub outages: Vec<Outage>,
}

#[derive(sqlx::FromRow)]
struct ChangeRow {
    id: i64,
    url: String,
    title: String,
    old_cents: Option<i64>,
    new_cents: Option<i64>,
}

impl TryFrom<ChangeRow> for Change {
    type Error = sqlx::Error;

    fn try_from(row: ChangeRow) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id,
            url: ProductUrl::parse(&row.url).map_err(decode)?,
            title: row.title,
            old: row.old_cents.map(price_from_sql).transpose()?,
            new: row.new_cents.map(price_from_sql).transpose()?,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ProductRow {
    id: i64,
    url: String,
    title: String,
    price_cents: Option<i64>,
    checked_at: i64,
    last_error: Option<String>,
    failing_since: Option<i64>,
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
            failing_since: row.failing_since,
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

const MAX_CHANGES: usize = 100;

const SELECT_CHANGES: &str = "
    SELECT changes.id, url, title, old_cents, new_cents
    FROM (SELECT id, product_id, price_cents AS new_cents,
                 LAG(price_cents) OVER by_product AS old_cents,
                 LAG(id) OVER by_product AS previous_id
          FROM price_history
          WINDOW by_product AS (PARTITION BY product_id ORDER BY id)) AS changes
    JOIN products ON products.id = changes.product_id
    JOIN follows ON follows.product_id = changes.product_id
    WHERE previous_id IS NOT NULL AND changes.id > since AND user_id = ? AND changes.id > ?
    ORDER BY changes.id LIMIT ?";

/// Selects products with their latest price. Being a macro keeps every query a
/// literal: `sqlx` rejects SQL assembled at run time, which rules out injection.
macro_rules! select_products {
    ($rest:literal) => {
        concat!(
            "SELECT id, url, title, checked_at, last_error, failing_since,
                    (SELECT price_cents FROM price_history
                     WHERE product_id = products.id ORDER BY id DESC LIMIT 1) AS price_cents
             FROM products ",
            $rest
        )
    };
}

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

    /// Products a user follows.
    pub async fn products(&self, user_id: i64) -> Result<Vec<TrackedProduct>, sqlx::Error> {
        let query = select_products!(
            "JOIN follows ON follows.product_id = products.id WHERE user_id = ? ORDER BY id"
        );
        let rows: Vec<ProductRow> = sqlx::query_as(query)
            .bind(user_id)
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter().map(TryInto::try_into).collect()
    }

    /// Products not checked since `before`. Those whose page was requested longest
    /// ago go first, so one that makes the store refuse cannot hold up the rest.
    pub async fn products_due(&self, before: i64) -> Result<Vec<TrackedProduct>, sqlx::Error> {
        let query = select_products!("WHERE checked_at <= ? ORDER BY requested_at, id");
        let rows: Vec<ProductRow> = sqlx::query_as(query)
            .bind(before)
            .fetch_all(&self.pool)
            .await?;
        rows.into_iter().map(TryInto::try_into).collect()
    }

    /// Makes a user follow a product, unless nobody has added it yet. Also tells
    /// whether they were not following it before.
    pub async fn follow(
        &self,
        user_id: i64,
        url: &ProductUrl,
    ) -> Result<Option<(TrackedProduct, bool)>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let row: Option<ProductRow> = sqlx::query_as(select_products!("WHERE url = ?"))
            .bind(url.as_str())
            .fetch_optional(&mut *tx)
            .await?;
        let Some(row) = row else { return Ok(None) };
        let product = TrackedProduct::try_from(row)?;
        let inserted = sqlx::query(
            "INSERT INTO follows (user_id, product_id, since)
             VALUES (?, ?, (SELECT MAX(seq) FROM sqlite_sequence WHERE name = 'price_history'))
             ON CONFLICT DO NOTHING",
        )
        .bind(user_id)
        .bind(product.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some((product, inserted.rows_affected() > 0)))
    }

    /// Adds a product for users to follow. Does nothing if it is already there.
    pub async fn add(
        &self,
        url: &ProductUrl,
        product: &Product,
        now: i64,
    ) -> Result<(), sqlx::Error> {
        let price = product.price.map(price_to_sql).transpose()?;
        let mut tx = self.pool.begin().await?;
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO products (url, title, checked_at, requested_at) VALUES (?, ?, ?, ?)
             ON CONFLICT (url) DO NOTHING RETURNING id",
        )
        .bind(url.as_str())
        .bind(&product.title)
        .bind(now)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = id {
            insert_price(&mut tx, id, price, now).await?;
        }
        tx.commit().await
    }

    /// Stops following a product, which is deleted once nobody follows it.
    /// Returns whether the user was following it.
    pub async fn unfollow(&self, user_id: i64, id: i64) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let removed = sqlx::query("DELETE FROM follows WHERE user_id = ? AND product_id = ?")
            .bind(user_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if removed.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query(
            "DELETE FROM products
             WHERE id = ? AND id NOT IN (SELECT product_id FROM follows)",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Price changes of a product, oldest first, or `None` if the user does not
    /// follow it.
    pub async fn history(
        &self,
        user_id: i64,
        id: i64,
    ) -> Result<Option<Vec<PricePoint>>, sqlx::Error> {
        let rows: Vec<(Option<i64>, i64)> = sqlx::query_as(
            "SELECT price_cents, recorded_at
             FROM price_history JOIN follows USING (product_id)
             WHERE user_id = ? AND product_id = ? ORDER BY id",
        )
        .bind(user_id)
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

    /// Saves a successful check, extending the history if the price changed.
    pub async fn record_price(
        &self,
        product: &TrackedProduct,
        price: Option<Price>,
        now: i64,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let updated = sqlx::query(
            "UPDATE products
             SET checked_at = ?, requested_at = ?, last_error = NULL, failing_since = NULL
             WHERE id = ?",
        )
        .bind(now)
        .bind(now)
        .bind(product.id)
        .execute(&mut *tx)
        .await?;
        // The product may have been removed while its page was downloading.
        if updated.rows_affected() == 0 {
            return Ok(());
        }
        sqlx::query("DELETE FROM outages WHERE product_id = ?")
            .bind(product.id)
            .execute(&mut *tx)
            .await?;
        if price != product.price {
            let price = price.map(price_to_sql).transpose()?;
            insert_price(&mut tx, product.id, price, now).await?;
        }
        tx.commit().await
    }

    /// Saves a failed check, leaving the last known price untouched.
    pub async fn record_failure(&self, id: i64, error: &str, now: i64) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE products SET requested_at = ? WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        mark_failed(&mut tx, id, error, now).await?;
        tx.commit().await
    }

    /// Saves a check that was not even tried. To followers it is one more failure.
    pub async fn record_skip(&self, id: i64, reason: &str, now: i64) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        mark_failed(&mut tx, id, reason, now).await?;
        tx.commit().await
    }

    /// Announces, once each, the products that have been failing since `before`.
    pub async fn record_outages(&self, before: i64) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let failing: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM products
             WHERE failing_since <= ? AND id NOT IN (SELECT product_id FROM outages)
             ORDER BY id",
        )
        .bind(before)
        .fetch_all(&mut *tx)
        .await?;
        for product_id in failing {
            // Every product has a price, so the sequence is already there.
            let id: i64 = sqlx::query_scalar(
                "UPDATE sqlite_sequence SET seq = seq + 1 WHERE name = 'price_history'
                 RETURNING seq",
            )
            .fetch_one(&mut *tx)
            .await?;
            sqlx::query("INSERT INTO outages (id, product_id) VALUES (?, ?)")
                .bind(id)
                .bind(product_id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await
    }

    /// News recorded after `after` in what a user follows, oldest first. Without
    /// a starting point it returns none, only the point from which to go on.
    pub async fn changes(&self, user_id: i64, after: Option<i64>) -> Result<Changes, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let newest: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) FROM sqlite_sequence WHERE name = 'price_history'",
        )
        .fetch_one(&mut *tx)
        .await?;
        // A point in the future comes from another database, such as one that
        // was deleted and created again. Start over instead of going silent.
        let Some(after) = after.filter(|after| *after <= newest) else {
            return Ok(Changes {
                last_id: newest,
                changes: Vec::new(),
                outages: Vec::new(),
            });
        };
        let rows: Vec<ChangeRow> = sqlx::query_as(SELECT_CHANGES)
            .bind(user_id)
            .bind(after)
            .bind(i64::try_from(MAX_CHANGES).unwrap_or(i64::MAX))
            .fetch_all(&mut *tx)
            .await?;
        let changes: Vec<Change> = rows
            .into_iter()
            .map(TryInto::try_into)
            .collect::<Result<_, _>>()?;
        let last_id = match changes.last() {
            Some(last) if changes.len() == MAX_CHANGES => last.id,
            _ => newest,
        };
        let rows: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT outages.id, url, title
             FROM outages
             JOIN products ON products.id = outages.product_id
             JOIN follows ON follows.product_id = outages.product_id
             WHERE outages.id > since AND user_id = ? AND outages.id > ? AND outages.id <= ?
             ORDER BY outages.id",
        )
        .bind(user_id)
        .bind(after)
        .bind(last_id)
        .fetch_all(&mut *tx)
        .await?;
        let outages = rows
            .into_iter()
            .map(|(id, url, title)| {
                let url = ProductUrl::parse(&url).map_err(decode)?;
                Ok(Outage { id, url, title })
            })
            .collect::<Result<_, sqlx::Error>>()?;
        Ok(Changes {
            last_id,
            changes,
            outages,
        })
    }
}

async fn mark_failed(
    tx: &mut sqlx::SqliteConnection,
    id: i64,
    error: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE products
         SET checked_at = ?, last_error = ?, failing_since = COALESCE(failing_since, ?)
         WHERE id = ?",
    )
    .bind(now)
    .bind(error)
    .bind(now)
    .bind(id)
    .execute(tx)
    .await?;
    Ok(())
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

    /// The first user of a new database.
    const ANA: i64 = 1;

    async fn with_product(cents: u64) -> (Database, TrackedProduct) {
        let db = Database::in_memory().await.unwrap();
        db.create_admin("ana", "hash", 0).await.unwrap();
        let url = ProductUrl::parse("https://www.neobyte.es/pc-1.html").unwrap();
        let product = Product {
            title: "PC".to_owned(),
            price: Some(Price::from_cents(cents)),
        };
        db.add(&url, &product, 100).await.unwrap();
        // Adding it twice must not duplicate anything.
        db.add(&url, &product, 200).await.unwrap();
        let (tracked, new) = db.follow(ANA, &url).await.unwrap().unwrap();
        assert!(new);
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

        db.record_price(&product, product.price, 300).await.unwrap();
        db.record_price(&product, None, 400).await.unwrap();

        assert_eq!(
            prices(db.history(ANA, product.id).await.unwrap()),
            [Some(1_000), None]
        );
        let product = &db.products(ANA).await.unwrap()[0];
        assert_eq!((product.price, product.checked_at), (None, 400));
    }

    #[tokio::test]
    async fn failures_keep_the_last_price() {
        let (db, product) = with_product(1_000).await;
        db.record_failure(product.id, "blocked", 300).await.unwrap();

        let failed = &db.products(ANA).await.unwrap()[0];
        assert_eq!(failed.price, product.price);
        assert_eq!(failed.last_error.as_deref(), Some("blocked"));
        assert!(db.products_due(299).await.unwrap().is_empty());
        assert_eq!(db.products_due(300).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn long_outages_are_announced_once() {
        let (db, product) = with_product(1_000).await;
        let start = db.changes(ANA, None).await.unwrap().last_id;
        db.record_failure(product.id, "blocked", 300).await.unwrap();
        db.record_skip(product.id, "skipped", 400).await.unwrap();
        assert_eq!(db.products(ANA).await.unwrap()[0].failing_since, Some(300));

        db.record_outages(299).await.unwrap();
        let feed = db.changes(ANA, Some(start)).await.unwrap();
        assert!(feed.outages.is_empty());

        db.record_outages(300).await.unwrap();
        db.record_outages(300).await.unwrap();
        let feed = db.changes(ANA, Some(start)).await.unwrap();
        assert_eq!((feed.outages.len(), feed.changes.len()), (1, 0));
        let next = db.changes(ANA, Some(feed.last_id)).await.unwrap();
        assert!(next.outages.is_empty());

        // Once it works again there is nothing to tell, until it fails again.
        let price = Some(Price::from_cents(900));
        db.record_price(&product, price, 500).await.unwrap();
        assert_eq!(db.products(ANA).await.unwrap()[0].failing_since, None);
        let feed = db.changes(ANA, Some(start)).await.unwrap();
        assert_eq!((feed.outages.len(), feed.changes.len()), (0, 1));
        db.record_failure(product.id, "blocked", 600).await.unwrap();
        db.record_outages(600).await.unwrap();
        let feed = db.changes(ANA, Some(feed.last_id)).await.unwrap();
        assert_eq!(feed.outages.len(), 1);
    }

    #[tokio::test]
    async fn removing_a_product_removes_everything_about_it() {
        let (db, product) = with_product(1_000).await;
        let price = Some(Price::from_cents(900));
        db.record_price(&product, price, 300).await.unwrap();
        assert_eq!(db.changes(ANA, Some(0)).await.unwrap().changes.len(), 1);

        assert!(db.unfollow(ANA, product.id).await.unwrap());
        assert!(!db.unfollow(ANA, product.id).await.unwrap());
        assert!(db.changes(ANA, Some(0)).await.unwrap().changes.is_empty());
        assert_eq!(db.history(ANA, product.id).await.unwrap(), None);

        // A check that was under way when the product was removed.
        db.record_price(&product, None, 400).await.unwrap();
        assert!(db.products(ANA).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn changes_can_be_followed_without_gaps_or_repeats() {
        let (db, product) = with_product(1_000).await;
        let start = db.changes(ANA, None).await.unwrap();
        assert!(start.changes.is_empty());

        let price = Some(Price::from_cents(900));
        db.record_price(&product, price, 300).await.unwrap();
        let next = db.changes(ANA, Some(start.last_id)).await.unwrap();
        let change = &next.changes[0];
        assert_eq!((change.old, change.new), (product.price, price));
        assert_eq!(next.changes.len(), 1);

        let end = db.changes(ANA, Some(next.last_id)).await.unwrap();
        assert!(end.changes.is_empty());
        assert_eq!(end.last_id, next.last_id);
    }

    #[tokio::test]
    async fn following_survives_deletions_and_new_databases() {
        let (db, product) = with_product(1_000).await;
        let seen = db.changes(ANA, None).await.unwrap().last_id;
        db.unfollow(ANA, product.id).await.unwrap();

        // Its rows are gone, but their ids must not come back.
        let other = Product {
            title: "PC".to_owned(),
            price: Some(Price::from_cents(1_000)),
        };
        db.add(&product.url, &other, 200).await.unwrap();
        let product = db.follow(ANA, &product.url).await.unwrap().unwrap().0;
        db.record_price(&product, None, 300).await.unwrap();
        assert_eq!(db.changes(ANA, Some(seen)).await.unwrap().changes.len(), 1);

        let from_another_database = db.changes(ANA, Some(999)).await.unwrap();
        assert!(from_another_database.last_id < 999);
    }

    #[tokio::test]
    async fn long_feeds_are_served_in_parts() {
        let (db, mut product) = with_product(1_000).await;
        for i in 0..150 {
            let price = Some(Price::from_cents(2_000 + i));
            db.record_price(&product, price, 300).await.unwrap();
            product.price = price;
        }
        let first = db.changes(ANA, Some(0)).await.unwrap();
        let second = db.changes(ANA, Some(first.last_id)).await.unwrap();
        assert_eq!((first.changes.len(), second.changes.len()), (100, 50));
    }

    #[tokio::test]
    async fn each_user_has_their_own_list() {
        let (db, product) = with_product(1_000).await;
        let bea = db.create_user("bea", "hash", 0).await.unwrap().unwrap().id;
        let price = |cents| Some(Price::from_cents(cents));
        db.record_price(&product, price(900), 300).await.unwrap();

        assert!(db.products(bea).await.unwrap().is_empty());
        assert_eq!(db.history(bea, product.id).await.unwrap(), None);
        assert!(!db.unfollow(bea, product.id).await.unwrap());

        // Changes from before following a product are not announced.
        let (product, new) = db.follow(bea, &product.url).await.unwrap().unwrap();
        assert!(new);
        assert!(!db.follow(bea, &product.url).await.unwrap().unwrap().1);
        db.record_price(&product, price(800), 400).await.unwrap();
        for (user, expected) in [(ANA, 2), (bea, 1)] {
            let feed = db.changes(user, Some(0)).await.unwrap();
            assert_eq!(feed.changes.len(), expected);
        }

        // It stays while someone follows it.
        assert!(db.unfollow(ANA, product.id).await.unwrap());
        assert!(db.changes(ANA, Some(0)).await.unwrap().changes.is_empty());
        assert_eq!(db.products(bea).await.unwrap().len(), 1);
        assert!(db.remove_user(bea).await.unwrap());
        assert!(db.products_due(i64::MAX).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_admin_inherits_products_from_before_there_were_accounts() {
        let db = Database::in_memory().await.unwrap();
        let url = ProductUrl::parse("https://www.neobyte.es/pc-1.html").unwrap();
        let product = Product {
            title: "PC".to_owned(),
            price: None,
        };
        db.add(&url, &product, 100).await.unwrap();
        db.create_admin("ana", "hash", 0).await.unwrap();
        assert_eq!(db.products(ANA).await.unwrap().len(), 1);
    }
}
