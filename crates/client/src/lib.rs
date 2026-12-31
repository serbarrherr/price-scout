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
    #[error("the session is over")]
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
    /// First of the failed checks in a row, if the last one failed.
    pub failing_since: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricePoint {
    pub price_cents: Option<u64>,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub is_admin: bool,
    pub active: bool,
    pub must_change_password: bool,
}

// `Debug` is not derived on purpose, here and below: they hold secrets.
#[derive(Deserialize)]
pub struct Session {
    pub token: String,
    pub user: User,
}

#[derive(Serialize, Deserialize)]
pub struct NewUser {
    pub user: User,
    /// Temporary, for the administrator to hand over.
    pub password: String,
}

/// Validates a server address typed by the user. Passwords and tokens travel to
/// it, so unencrypted connections are not accepted.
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

/// A connection to a server, before logging in.
pub struct Server {
    http: reqwest::Client,
    address: Url,
}

impl Server {
    pub fn new(address: Url) -> Result<Self, ClientError> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(redirect::Policy::none())
            .build()
            .map_err(|_| ClientError::Unreachable)?;
        Ok(Self { http, address })
    }

    /// Whether the server is new and still has no administrator.
    pub async fn needs_setup(&self) -> Result<bool, ClientError> {
        #[derive(Deserialize)]
        struct Setup {
            needed: bool,
        }
        let setup: Setup = read(self.request(Method::GET, "api/setup")?).await?;
        Ok(setup.needed)
    }

    /// Creates the administrator and logs in.
    pub async fn set_up(&self, username: &str, password: &str) -> Result<Session, ClientError> {
        self.start_session("api/setup", username, password).await
    }

    pub async fn log_in(&self, username: &str, password: &str) -> Result<Session, ClientError> {
        let session = self.start_session("api/login", username, password).await;
        session.map_err(|error| match error {
            ClientError::Unauthorized => {
                ClientError::Rejected("wrong user name or password".to_owned())
            }
            other => other,
        })
    }

    async fn start_session(
        &self,
        path: &str,
        username: &str,
        password: &str,
    ) -> Result<Session, ClientError> {
        let body = json!({ "username": username, "password": password });
        read(self.request(Method::POST, path)?.json(&body)).await
    }

    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder, ClientError> {
        let url = self.address.join(path);
        let url = url.map_err(|_| ClientError::InvalidAddress)?;
        Ok(self.http.request(method, url))
    }
}

/// A server on which a session is open.
pub struct Client {
    server: Server,
    token: String,
}

impl Client {
    pub fn new(address: Url, token: String) -> Result<Self, ClientError> {
        let server = Server::new(address)?;
        Ok(Self { server, token })
    }

    pub async fn log_out(&self) -> Result<(), ClientError> {
        send(self.request(Method::POST, "api/logout")?).await?;
        Ok(())
    }

    pub async fn change_password(&self, current: &str, new: &str) -> Result<(), ClientError> {
        let request = self.request(Method::PUT, "api/me/password")?;
        send(request.json(&json!({ "current": current, "new": new }))).await?;
        Ok(())
    }

    /// Like the rest about users, only for the administrator.
    pub async fn users(&self) -> Result<Vec<User>, ClientError> {
        read(self.request(Method::GET, "api/users")?).await
    }

    pub async fn create_user(&self, username: &str) -> Result<NewUser, ClientError> {
        let request = self.request(Method::POST, "api/users")?;
        read(request.json(&json!({ "username": username }))).await
    }

    /// Returns the new temporary password.
    pub async fn reset_password(&self, user_id: i64) -> Result<String, ClientError> {
        #[derive(Deserialize)]
        struct Reset {
            password: String,
        }
        let path = format!("api/users/{user_id}/password");
        let reset: Reset = read(self.request(Method::POST, &path)?).await?;
        Ok(reset.password)
    }

    pub async fn set_access(&self, user_id: i64, active: bool) -> Result<(), ClientError> {
        let request = self.request(Method::PUT, &format!("api/users/{user_id}/access"))?;
        send(request.json(&json!({ "active": active }))).await?;
        Ok(())
    }

    pub async fn remove_user(&self, user_id: i64) -> Result<(), ClientError> {
        send(self.request(Method::DELETE, &format!("api/users/{user_id}"))?).await?;
        Ok(())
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
        let request = self.server.request(method, path)?;
        Ok(request.bearer_auth(&self.token))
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
    fn rejects_addresses_that_would_expose_secrets() {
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
