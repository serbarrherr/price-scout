//! Push notifications through [ntfy](https://ntfy.sh).

use std::time::Duration;

use async_trait::async_trait;
use price_scout_core::Price;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

use crate::{config::Ntfy, db::TrackedProduct};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub title: String,
    #[serde(rename = "message")]
    pub body: String,
    /// Page opened when the notification is tapped.
    pub click: String,
    /// Names of the emoji ntfy shows next to the title.
    pub tags: Vec<String>,
    /// From 1 to 5, 3 being ntfy's default.
    pub priority: u8,
}

impl Message {
    /// Describes a change worth a notification. Running out of stock is not:
    /// it stays in the history, and the product's return is what gets announced.
    pub fn for_change(product: &TrackedProduct, new: Option<Price>) -> Option<Self> {
        let new = new?;
        let (title, change, tag, priority) = match product.price {
            None => ("Vuelve a estar disponible", new.to_string(), "package", 4),
            Some(old) if new == old => return None,
            Some(old) => {
                let change = format!("{old} → {new} ({})", percentage(old, new));
                if new < old {
                    ("Baja de precio", change, "chart_with_downwards_trend", 4)
                } else {
                    ("Sube de precio", change, "chart_with_upwards_trend", 3)
                }
            }
        };
        Some(Self {
            title: format!("{title} en {}", product.store()),
            body: format!("{}\n{change}", product.title),
            click: product.url.as_str().to_owned(),
            tags: vec![tag.to_owned()],
            priority,
        })
    }
}

/// Relative change with one decimal, for display only.
#[allow(clippy::cast_precision_loss)]
fn percentage(old: Price, new: Price) -> String {
    let (old, new) = (old.cents() as f64, new.cents() as f64);
    format!("{:+.1} %", (new - old) / old * 100.0).replace('.', ",")
}

#[derive(Debug, Error)]
pub enum NotifyError {
    #[error("could not deliver the notification: {0}")]
    Http(#[from] reqwest::Error),
}

#[async_trait]
pub trait Notifier: Send + Sync {
    async fn send(&self, message: &Message) -> Result<(), NotifyError>;
}

pub struct NtfyClient {
    http: Client,
    url: Url,
    topic: String,
    token: Option<String>,
}

impl NtfyClient {
    pub fn new(config: Ntfy) -> Result<Self, reqwest::Error> {
        Ok(Self {
            http: Client::builder().timeout(Duration::from_secs(10)).build()?,
            url: config.url,
            topic: config.topic,
            token: config.token,
        })
    }
}

#[async_trait]
impl Notifier for NtfyClient {
    async fn send(&self, message: &Message) -> Result<(), NotifyError> {
        #[derive(Serialize)]
        struct Publish<'a> {
            topic: &'a str,
            #[serde(flatten)]
            message: &'a Message,
        }

        let mut request = self.http.post(self.url.clone()).json(&Publish {
            topic: &self.topic,
            message,
        });
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        request.send().await?.error_for_status()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
    use price_scout_core::ProductUrl;
    use serde_json::{Value, json};
    use tokio::sync::mpsc;

    use super::*;

    fn product(cents: Option<u64>) -> TrackedProduct {
        TrackedProduct {
            id: 1,
            url: ProductUrl::parse("https://www.neobyte.es/pc-1.html").unwrap(),
            title: "PC".to_owned(),
            price: cents.map(Price::from_cents),
            checked_at: 0,
            last_error: None,
        }
    }

    fn message(old: Option<u64>, new: Option<u64>) -> Option<Message> {
        Message::for_change(&product(old), new.map(Price::from_cents))
    }

    #[test]
    fn describes_price_changes() {
        let drop = message(Some(100_000), Some(87_500)).unwrap();
        assert_eq!(drop.title, "Baja de precio en Neobyte");
        assert_eq!(drop.body, "PC\n1000,00 € → 875,00 € (-12,5 %)");

        let rise = message(Some(1_000), Some(1_100)).unwrap();
        assert_eq!(rise.title, "Sube de precio en Neobyte");
        assert!(rise.priority < drop.priority);

        let back = message(None, Some(1_000)).unwrap();
        assert_eq!(back.title, "Vuelve a estar disponible en Neobyte");
    }

    #[test]
    fn stays_quiet_when_there_is_nothing_to_tell() {
        assert_eq!(message(Some(1_000), Some(1_000)), None);
        assert_eq!(message(Some(1_000), None), None);
        assert_eq!(message(None, None), None);
    }

    #[tokio::test]
    async fn publishes_in_the_format_ntfy_expects() {
        type Received = (Option<String>, Value);
        async fn receive(
            State(tx): State<mpsc::UnboundedSender<Received>>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) {
            let auth = headers.get("authorization");
            let auth = auth.map(|value| value.to_str().unwrap().to_owned());
            tx.send((auth, body)).unwrap();
        }

        let (tx, mut rx) = mpsc::unbounded_channel();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let app = Router::new().route("/", post(receive)).with_state(tx);
        tokio::spawn(async { axum::serve(listener, app).await });

        let client = NtfyClient::new(Ntfy {
            url,
            topic: "prices".to_owned(),
            token: Some("secret".to_owned()),
        })
        .unwrap();
        let message = message(Some(1_000), Some(900)).unwrap();
        client.send(&message).await.unwrap();

        let (auth, body) = rx.recv().await.unwrap();
        assert_eq!(auth.as_deref(), Some("Bearer secret"));
        assert_eq!(
            body,
            json!({
                "topic": "prices",
                "title": "Baja de precio en Neobyte",
                "message": "PC\n10,00 € → 9,00 € (-10,0 %)",
                "click": "https://www.neobyte.es/pc-1.html",
                "tags": ["chart_with_downwards_trend"],
                "priority": 4,
            })
        );
    }
}
