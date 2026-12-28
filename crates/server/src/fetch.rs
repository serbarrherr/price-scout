//! Downloads product pages, never leaving the allowlisted store hosts.

use std::time::Duration;

use async_trait::async_trait;
use price_scout_core::{ParseError, Product, ProductUrl, Store, UrlError, parse_product};
use reqwest::{Client, StatusCode, header, redirect};
use thiserror::Error;
use tokio::sync::Semaphore;
use url::Url;

const USER_AGENT: &str = "Mozilla/5.0 (compatible; price-monitor)";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: usize = 5;
/// Amazon pages take about 2.5 MB; anything far beyond that is not a product page.
const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;
/// Bounds the memory in use, however many products are being added.
const MAX_PARALLEL_LOOKUPS: usize = 2;

#[derive(Debug, Error)]
pub enum LookupError {
    #[error("the store refused the request")]
    Refused,
    #[error("the product page no longer exists")]
    Gone,
    #[error("the store answered with status {0}")]
    Status(u16),
    #[error("could not reach the store")]
    Network(#[from] reqwest::Error),
    #[error("the store redirected to a page that is not allowed: {0}")]
    Redirect(#[from] UrlError),
    #[error("too many redirects")]
    TooManyRedirects,
    #[error("the page is too large")]
    TooLarge,
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error("the page could not be processed")]
    Unprocessable,
}

impl LookupError {
    /// Whether the store is turning us away, so insisting would be pointless.
    pub const fn is_blocked(&self) -> bool {
        matches!(self, Self::Refused | Self::Parse(ParseError::Blocked))
    }
}

/// Where product data comes from. Tests replace it to avoid real requests.
#[async_trait]
pub trait ProductSource: Send + Sync {
    async fn look_up(&self, url: &ProductUrl) -> Result<Product, LookupError>;
}

pub struct StoreClient {
    http: Client,
    slots: Semaphore,
}

impl StoreClient {
    pub fn new() -> Result<Self, reqwest::Error> {
        let headers = [
            (header::ACCEPT, "text/html,application/xhtml+xml"),
            (header::ACCEPT_LANGUAGE, "es-ES,es;q=0.9"),
        ]
        .map(|(name, value)| (name, header::HeaderValue::from_static(value)));
        let http = Client::builder()
            .user_agent(USER_AGENT)
            .default_headers(headers.into_iter().collect())
            .timeout(TIMEOUT)
            .https_only(true)
            // Redirects are followed by hand to validate every hop.
            .redirect(redirect::Policy::none())
            .build()?;
        Ok(Self {
            http,
            slots: Semaphore::new(MAX_PARALLEL_LOOKUPS),
        })
    }

    async fn download(&self, product: &ProductUrl) -> Result<String, LookupError> {
        let mut url = product.as_url().clone();
        for _ in 0..=MAX_REDIRECTS {
            let mut response = self.http.get(url.clone()).send().await?;
            let status = response.status();

            if status.is_redirection() {
                let location = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or(LookupError::Status(status.as_u16()))?;
                url = next_hop(product.store(), &url, location)?;
                continue;
            }
            check_status(status)?;

            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                if body.len() + chunk.len() > MAX_PAGE_BYTES {
                    return Err(LookupError::TooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            return Ok(String::from_utf8_lossy(&body).into_owned());
        }
        Err(LookupError::TooManyRedirects)
    }
}

#[async_trait]
impl ProductSource for StoreClient {
    async fn look_up(&self, url: &ProductUrl) -> Result<Product, LookupError> {
        // Fails only if the semaphore is closed, which never happens.
        let _slot = self.slots.acquire().await;
        let html = self.download(url).await?;
        let store = url.store();
        // Parsing megabytes of HTML would stall the async runtime. Being a task of
        // its own, a page that crashes the parser takes nothing else down.
        let product = tokio::task::spawn_blocking(move || parse_product(store, &html))
            .await
            .map_err(|_| LookupError::Unprocessable)??;
        Ok(product)
    }
}

fn check_status(status: StatusCode) -> Result<(), LookupError> {
    match status {
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
            Err(LookupError::Refused)
        }
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(LookupError::Gone),
        status if status.is_success() => Ok(()),
        status => Err(LookupError::Status(status.as_u16())),
    }
}

/// Resolves a redirect, which must stay within the same store.
fn next_hop(store: Store, current: &Url, location: &str) -> Result<Url, UrlError> {
    let next = current.join(location).map_err(|_| UrlError::Malformed)?;
    if Store::from_url(&next)? == store {
        Ok(next)
    } else {
        Err(UrlError::UnsupportedStore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_stay_within_the_store() {
        let current = Url::parse("https://www.amazon.es/dp/B00CWNMV4G").unwrap();
        let hop = |location| next_hop(Store::Amazon, &current, location);

        assert_eq!(
            hop("/dp/B00CWNMV4G?th=1").unwrap().as_str(),
            "https://www.amazon.es/dp/B00CWNMV4G?th=1"
        );
        for location in [
            "http://192.168.1.1/",
            "https://127.0.0.1/",
            "//router.local/",
            "http://www.amazon.es/",
            "https://www.ldlc.com/",
        ] {
            assert!(hop(location).is_err(), "{location}");
        }
    }

    #[test]
    fn tells_blocks_apart_from_other_failures() {
        for (status, blocked) in [
            (403, true),
            (429, true),
            (503, true),
            (404, false),
            (500, false),
        ] {
            let error = check_status(StatusCode::from_u16(status).unwrap()).unwrap_err();
            assert_eq!(error.is_blocked(), blocked, "{status}");
        }
        assert!(check_status(StatusCode::OK).is_ok());
    }
}
