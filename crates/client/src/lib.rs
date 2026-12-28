//! Client for the Price Scout server API, used by the app.

use std::time::Duration;

use reqwest::{Method, RequestBuilder, StatusCode, redirect};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use thiserror::Error;
use url::Url;

/// Adding a product makes the server visit the store, which takes a while.
const TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("the address is not valid")]
    InvalidAddress,
    #[error("the address must start with https://")]
    InsecureAddress,
    #[error("wrong token")]
    Unauthorized,
    /// The server understood the request and explained why it failed.
    #[error("{0}")]
    Rejected(String),
    #[error("unexpected answer: is this a Price Scout server?")]
    UnexpectedAnswer,
    #[error("could not reach the server")]
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Product {
    pub id: i64,
    pub store: String,
    pub title: String,
    pub url: String,
    /// `None` when out of stock.
    pub price_cents: Option<u64>,
    pub checked_at: i64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricePoint {
    pub price_cents: Option<u64>,
    pub recorded_at: i64,
}

/// Validates a server address typed by the user. The token travels with every
/// request, so unencrypted connections are not accepted.
pub fn parse_address(input: &str) -> Result<Url, ClientError> {
    let input = input.trim();
    let url = if input.contains("://") {
        Url::parse(input)
    } else {
        Url::parse(&format!("https://{input}"))
    }
    .map_err(|_| ClientError::InvalidAddress)?;
    if url.scheme() != "https" {
        return Err(ClientError::InsecureAddress);
    }
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(ClientError::InvalidAddress);
    }
    // Only the origin matters: paths are the client's business.
    url.join("/").map_err(|_| ClientError::InvalidAddress)
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    server: Url,
    token: String,
}

impl Client {
    pub fn new(server: Url, token: &str) -> Result<Self, ClientError> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(redirect::Policy::none())
            .build()
            .map_err(|_| ClientError::Unreachable)?;
        Ok(Self {
            http,
            server,
            token: token.trim().to_owned(),
        })
    }

    pub async fn products(&self) -> Result<Vec<Product>, ClientError> {
        read(self.request(Method::GET, "api/products")?).await
    }

    pub async fn add_product(&self, url: &str) -> Result<Product, ClientError> {
        let request = self.request(Method::POST, "api/products")?;
        read(request.json(&json!({ "url": url }))).await
    }

    pub async fn remove_product(&self, id: i64) -> Result<(), ClientError> {
        send(self.request(Method::DELETE, &format!("api/products/{id}"))?).await?;
        Ok(())
    }

    /// Price changes, oldest first.
    pub async fn history(&self, id: i64) -> Result<Vec<PricePoint>, ClientError> {
        read(self.request(Method::GET, &format!("api/products/{id}/history"))?).await
    }

    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, ClientError> {
        let url = self
            .server
            .join(path)
            .map_err(|_| ClientError::InvalidAddress)?;
        Ok(self.http.request(method, url).bearer_auth(&self.token))
    }
}

async fn send(request: RequestBuilder) -> Result<reqwest::Response, ClientError> {
    #[derive(Deserialize)]
    struct Rejection {
        error: String,
    }

    let response = request.send().await.map_err(|_| ClientError::Unreachable)?;
    match response.status() {
        status if status.is_success() => Ok(response),
        StatusCode::UNAUTHORIZED => Err(ClientError::Unauthorized),
        _ => Err(response
            .json::<Rejection>()
            .await
            .map_or(ClientError::UnexpectedAnswer, |rejection| {
                ClientError::Rejected(rejection.error)
            })),
    }
}

async fn read<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, ClientError> {
    let response = send(request).await?;
    response
        .json()
        .await
        .map_err(|_| ClientError::UnexpectedAnswer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_addresses_as_people_type_them() {
        for input in [
            "https://server.example.ts.net",
            " server.example.ts.net ",
            "https://server.example.ts.net/some/path?x=1",
        ] {
            let url = parse_address(input).unwrap();
            assert_eq!(url.as_str(), "https://server.example.ts.net/", "{input}");
        }
    }

    #[test]
    fn rejects_addresses_that_would_expose_the_token() {
        for input in [
            "http://server",
            "ftp://server",
            "",
            "https://",
            "https://me@server",
        ] {
            assert!(parse_address(input).is_err(), "{input}");
        }
    }
}
