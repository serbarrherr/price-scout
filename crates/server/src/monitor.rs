//! Periodic price checks.

use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tracing::{error, info, warn};

use crate::{db::Database, fetch::ProductSource};

/// How often to look for products due for a check.
const TICK: Duration = Duration::from_secs(60);
/// Pause between requests, to go easy on the stores.
const REQUEST_DELAY: Duration = Duration::from_secs(5);

pub struct Monitor {
    pub db: Database,
    pub source: Arc<dyn ProductSource>,
    pub interval: Duration,
}

impl Monitor {
    pub async fn run(&self) {
        loop {
            if let Err(error) = self.tick().await {
                error!(%error, "database error while checking prices");
            }
            tokio::time::sleep(TICK).await;
        }
    }

    async fn tick(&self) -> Result<(), sqlx::Error> {
        let interval = i64::try_from(self.interval.as_secs()).unwrap_or(i64::MAX);
        let due = self.db.products_due(unix_now() - interval).await?;
        let mut blocked_by = HashSet::new();

        for (i, product) in due.iter().enumerate() {
            // Once a store turns us away, leave it alone until the next round.
            if blocked_by.contains(&product.store()) {
                let reason = "skipped: the store is refusing requests";
                self.db
                    .record_failure(product.id, reason, unix_now())
                    .await?;
                continue;
            }
            if i > 0 {
                tokio::time::sleep(REQUEST_DELAY).await;
            }
            match self.source.look_up(&product.url).await {
                Ok(found) => {
                    self.db
                        .record_price(product, found.price, unix_now())
                        .await?;
                    if found.price != product.price {
                        info!(product = product.id, "price changed");
                    }
                }
                Err(error) => {
                    warn!(product = product.id, store = %product.store(), %error, "check failed");
                    self.db
                        .record_failure(product.id, &error.to_string(), unix_now())
                        .await?;
                    if error.is_blocked() {
                        blocked_by.insert(product.store());
                    }
                }
            }
        }
        Ok(())
    }
}

pub fn unix_now() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use price_scout_core::{Price, Product, ProductUrl};

    use super::*;
    use crate::fetch::LookupError;

    /// Answers every request with the same price, or refuses if there is none.
    #[derive(Default)]
    struct FakeStore {
        cents: Mutex<Option<u64>>,
        requests: Mutex<usize>,
    }

    #[async_trait]
    impl ProductSource for FakeStore {
        async fn look_up(&self, _: &ProductUrl) -> Result<Product, LookupError> {
            *self.requests.lock().unwrap() += 1;
            let cents = self.cents.lock().unwrap().ok_or(LookupError::Refused)?;
            Ok(Product {
                title: "PC".to_owned(),
                price: Some(Price::from_cents(cents)),
            })
        }
    }

    /// A monitor for which every product is always due.
    async fn monitor(products: &[&str]) -> (Monitor, Arc<FakeStore>) {
        let store = Arc::<FakeStore>::default();
        let db = Database::in_memory().await.unwrap();
        for url in products {
            let product = Product {
                title: "PC".to_owned(),
                price: Some(Price::from_cents(1_000)),
            };
            let url = ProductUrl::parse(url).unwrap();
            db.add(&url, &product, 0).await.unwrap();
        }
        // Follows what was already there.
        db.create_admin("ana", "hash", 0).await.unwrap();
        let monitor = Monitor {
            db,
            source: store.clone(),
            interval: Duration::ZERO,
        };
        (monitor, store)
    }

    const PC: &str = "https://www.neobyte.es/pc-1.html";

    #[tokio::test]
    async fn records_each_change_once() {
        let (monitor, store) = monitor(&[PC]).await;
        for cents in [1_000, 900, 900] {
            *store.cents.lock().unwrap() = Some(cents);
            monitor.tick().await.unwrap();
        }
        assert_eq!(
            monitor.db.changes(1, Some(0)).await.unwrap().changes.len(),
            1
        );
    }

    #[tokio::test]
    async fn backs_off_from_a_store_that_refuses_requests() {
        let (monitor, store) = monitor(&[PC, "https://www.neobyte.es/pc-2.html"]).await;
        monitor.tick().await.unwrap();

        assert_eq!(*store.requests.lock().unwrap(), 1);
        for product in monitor.db.products(1).await.unwrap() {
            assert!(product.last_error.is_some());
            assert_eq!(product.price, Some(Price::from_cents(1_000)));
        }
    }

    #[tokio::test]
    async fn waits_for_the_interval_before_checking_again() {
        let (mut monitor, store) = monitor(&[PC]).await;
        monitor.interval = Duration::from_secs(3_600);
        *store.cents.lock().unwrap() = Some(1_000);
        monitor.tick().await.unwrap();
        monitor.tick().await.unwrap();
        assert_eq!(*store.requests.lock().unwrap(), 1);
    }
}
