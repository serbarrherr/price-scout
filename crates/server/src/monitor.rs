//! Periodic price checks.

use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tracing::{error, info, warn};

use crate::{
    db::Database,
    fetch::ProductSource,
    notify::{Message, Notifier},
};

/// How often to look for products due for a check and undelivered messages.
const TICK: Duration = Duration::from_secs(60);
/// Pause between requests, to go easy on the stores.
const REQUEST_DELAY: Duration = Duration::from_secs(5);

pub struct Monitor {
    pub db: Database,
    pub source: Arc<dyn ProductSource>,
    pub notifier: Arc<dyn Notifier>,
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
        self.deliver_pending().await?;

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
                    let message = Message::for_change(product, found.price);
                    self.db
                        .record_price(product, found.price, message.as_ref(), unix_now())
                        .await?;
                    if message.is_some() {
                        info!(product = product.id, "price changed");
                        self.deliver_pending().await?;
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

    /// Sends queued notifications in order, stopping at the first failure.
    async fn deliver_pending(&self) -> Result<(), sqlx::Error> {
        for (id, message) in self.db.pending_messages().await? {
            if let Err(error) = self.notifier.send(&message).await {
                warn!(%error, "will retry the notification later");
                break;
            }
            self.db.mark_delivered(id).await?;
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
    use crate::{fetch::LookupError, notify::NotifyError};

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

    #[derive(Default)]
    struct FakePhone {
        offline: Mutex<bool>,
        received: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl Notifier for FakePhone {
        async fn send(&self, message: &Message) -> Result<(), NotifyError> {
            if *self.offline.lock().unwrap() {
                let error = reqwest::Client::new().get("not a url").send().await;
                return Err(error.unwrap_err().into());
            }
            self.received.lock().unwrap().push(message.title.clone());
            Ok(())
        }
    }

    /// A monitor for which every product is always due.
    async fn monitor(products: &[&str]) -> (Monitor, Arc<FakeStore>, Arc<FakePhone>) {
        let (store, phone) = (Arc::<FakeStore>::default(), Arc::<FakePhone>::default());
        let db = Database::in_memory().await.unwrap();
        for url in products {
            let product = Product {
                title: "PC".to_owned(),
                price: Some(Price::from_cents(1_000)),
            };
            let url = ProductUrl::parse(url).unwrap();
            db.add(&url, &product, 0).await.unwrap();
        }
        let monitor = Monitor {
            db,
            source: store.clone(),
            notifier: phone.clone(),
            interval: Duration::ZERO,
        };
        (monitor, store, phone)
    }

    const PC: &str = "https://www.neobyte.es/pc-1.html";

    #[tokio::test]
    async fn notifies_each_change_once() {
        let (monitor, store, phone) = monitor(&[PC]).await;
        for cents in [1_000, 900, 900] {
            *store.cents.lock().unwrap() = Some(cents);
            monitor.tick().await.unwrap();
        }
        assert_eq!(
            *phone.received.lock().unwrap(),
            ["Baja de precio en Neobyte"]
        );
    }

    #[tokio::test]
    async fn retries_notifications_until_delivered() {
        let (monitor, store, phone) = monitor(&[PC]).await;
        *store.cents.lock().unwrap() = Some(900);
        *phone.offline.lock().unwrap() = true;
        monitor.tick().await.unwrap();
        assert!(phone.received.lock().unwrap().is_empty());

        *phone.offline.lock().unwrap() = false;
        monitor.tick().await.unwrap();
        monitor.tick().await.unwrap();
        assert_eq!(phone.received.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn backs_off_from_a_store_that_refuses_requests() {
        let (monitor, store, phone) = monitor(&[PC, "https://www.neobyte.es/pc-2.html"]).await;
        monitor.tick().await.unwrap();

        assert_eq!(*store.requests.lock().unwrap(), 1);
        assert!(phone.received.lock().unwrap().is_empty());
        for product in monitor.db.products().await.unwrap() {
            assert!(product.last_error.is_some());
            assert_eq!(product.price, Some(Price::from_cents(1_000)));
        }
    }

    #[tokio::test]
    async fn waits_for_the_interval_before_checking_again() {
        let (mut monitor, store, _) = monitor(&[PC]).await;
        monitor.interval = Duration::from_secs(3_600);
        *store.cents.lock().unwrap() = Some(1_000);
        monitor.tick().await.unwrap();
        monitor.tick().await.unwrap();
        assert_eq!(*store.requests.lock().unwrap(), 1);
    }
}
