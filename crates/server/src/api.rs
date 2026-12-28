//! HTTP API used by the app. Everything but `/health` needs the API token.

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get},
};
use price_scout_core::{Price, ProductUrl, Store};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;
use tracing::{error, warn};

use crate::{
    db::{Database, PricePoint, TrackedProduct},
    fetch::ProductSource,
    monitor::unix_now,
    notification::Notification,
};

const MAX_BODY_BYTES: usize = 8 * 1024;
/// Longer than visiting a store takes, so it only cuts off stalled clients.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct Api {
    db: Database,
    source: Arc<dyn ProductSource>,
    token: Arc<str>,
}

pub fn router(db: Database, source: Arc<dyn ProductSource>, token: &str) -> Router {
    let api = Api {
        db,
        source,
        token: token.into(),
    };
    Router::new()
        .route("/api/products", get(list_products).post(add_product))
        .route("/api/products/{id}", delete(remove_product))
        .route("/api/products/{id}/history", get(product_history))
        .route("/api/notifications", get(notifications))
        .route_layer(middleware::from_fn_with_state(api.clone(), require_token))
        .route("/health", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn(limit_time))
        .with_state(api)
}

async fn limit_time(request: Request, next: Next) -> Response {
    tokio::time::timeout(REQUEST_TIMEOUT, next.run(request))
        .await
        .unwrap_or_else(|_| {
            ApiError(StatusCode::REQUEST_TIMEOUT, "request timed out".into()).into_response()
        })
}

async fn require_token(State(api): State<Api>, request: Request, next: Next) -> Response {
    let authorized = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.as_bytes().strip_prefix(b"Bearer "))
        // Constant time, so response times reveal nothing about the token.
        .is_some_and(|token| token.ct_eq(api.token.as_bytes()).into());
    if authorized {
        let mut response = next.run(request).await;
        let no_store = HeaderValue::from_static("no-store");
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, no_store);
        response
    } else {
        warn!("rejected a request without a valid token");
        ApiError(StatusCode::UNAUTHORIZED, "missing or wrong token".into()).into_response()
    }
}

#[derive(Serialize)]
struct ProductView {
    id: i64,
    store: Store,
    title: String,
    url: String,
    price_cents: Option<Price>,
    checked_at: i64,
    last_error: Option<String>,
}

impl From<TrackedProduct> for ProductView {
    fn from(product: TrackedProduct) -> Self {
        Self {
            id: product.id,
            store: product.store(),
            url: product.url.as_str().to_owned(),
            title: product.title,
            price_cents: product.price,
            checked_at: product.checked_at,
            last_error: product.last_error,
        }
    }
}

async fn list_products(State(api): State<Api>) -> Result<Json<Vec<ProductView>>, ApiError> {
    let products = api.db.products().await?;
    Ok(Json(products.into_iter().map(Into::into).collect()))
}

#[derive(Deserialize)]
struct NewProduct {
    url: String,
}

/// Tracks a product, answering 201 if it is new and 200 if it already was.
async fn add_product(
    State(api): State<Api>,
    body: Result<Json<NewProduct>, JsonRejection>,
) -> Result<(StatusCode, Json<ProductView>), ApiError> {
    let Json(body) = body.map_err(|error| ApiError(error.status(), error.body_text()))?;
    let url = ProductUrl::parse(&body.url)
        .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    if let Some(product) = api.db.find(&url).await? {
        return Ok((StatusCode::OK, Json(product.into())));
    }

    let product = api
        .source
        .look_up(&url)
        .await
        .map_err(|error| ApiError(StatusCode::BAD_GATEWAY, error.to_string()))?;
    api.db.add(&url, &product, unix_now()).await?;
    let product = api.db.find(&url).await?.ok_or_else(ApiError::not_found)?;
    Ok((StatusCode::CREATED, Json(product.into())))
}

async fn remove_product(
    State(api): State<Api>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    if api.db.remove(id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

async fn product_history(
    State(api): State<Api>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<PricePoint>>, ApiError> {
    let history = api.db.history(id).await?;
    history.map(Json).ok_or_else(ApiError::not_found)
}

#[derive(Deserialize)]
struct FeedPosition {
    after: Option<i64>,
}

#[derive(Serialize)]
struct Feed {
    /// Value of `after` for the next request.
    last_id: i64,
    notifications: Vec<Notification>,
}

/// Notifications the app has not seen yet. Each device keeps its own position,
/// so none is lost while a phone is offline and several can follow the feed.
async fn notifications(
    State(api): State<Api>,
    Query(position): Query<FeedPosition>,
) -> Result<Json<Feed>, ApiError> {
    let feed = api.db.changes(position.after).await?;
    Ok(Json(Feed {
        last_id: feed.last_id,
        notifications: feed
            .changes
            .iter()
            .filter_map(Notification::for_change)
            .collect(),
    }))
}

struct ApiError(StatusCode, String);

impl ApiError {
    fn not_found() -> Self {
        Self(StatusCode::NOT_FOUND, "product not found".into())
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        // Details go to the log, not to the client.
        error!(%error, "database error while serving a request");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use axum::body::{Body, to_bytes};
    use price_scout_core::Product;
    use serde_json::Value;
    use tower::ServiceExt;

    use super::*;
    use crate::fetch::LookupError;

    const TOKEN: &str = "test-token";
    const PC: &str = r#"{"url":"https://www.neobyte.es/pc-1.html?utm_source=x"}"#;

    struct FakeStore;

    #[async_trait]
    impl ProductSource for FakeStore {
        async fn look_up(&self, url: &ProductUrl) -> Result<Product, LookupError> {
            if url.as_str().contains("missing") {
                return Err(LookupError::Gone);
            }
            Ok(Product {
                title: "PC".to_owned(),
                price: Some(Price::from_cents(119_890)),
            })
        }
    }

    async fn app() -> Router {
        app_with(Database::in_memory().await.unwrap())
    }

    fn app_with(db: Database) -> Router {
        router(db, Arc::new(FakeStore), TOKEN)
    }

    async fn call(app: &Router, method: &str, path: &str, token: &str, body: &str) -> (u16, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_owned()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    #[tokio::test]
    async fn manages_products() {
        let app = app().await;
        let (status, created) = call(&app, "POST", "/api/products", TOKEN, PC).await;
        assert_eq!(status, 201);
        assert_eq!(created["store"], "neobyte");
        assert_eq!(created["url"], "https://www.neobyte.es/pc-1.html");
        assert_eq!(created["price_cents"], 119_890);

        assert_eq!(call(&app, "POST", "/api/products", TOKEN, PC).await.0, 200);
        let (_, list) = call(&app, "GET", "/api/products", TOKEN, "").await;
        assert_eq!(list, json!([created]));

        let path = format!("/api/products/{}", created["id"]);
        let (_, history) = call(&app, "GET", &format!("{path}/history"), TOKEN, "").await;
        assert_eq!(history[0]["price_cents"], 119_890);

        assert_eq!(call(&app, "DELETE", &path, TOKEN, "").await.0, 204);
        assert_eq!(call(&app, "DELETE", &path, TOKEN, "").await.0, 404);
    }

    #[tokio::test]
    async fn serves_notifications_from_where_the_app_left_off() {
        let db = Database::in_memory().await.unwrap();
        let app = app_with(db.clone());
        call(&app, "POST", "/api/products", TOKEN, PC).await;

        let (_, feed) = call(&app, "GET", "/api/notifications", TOKEN, "").await;
        assert_eq!(feed["notifications"], json!([]));

        let product = &db.products().await.unwrap()[0];
        let price = Some(Price::from_cents(100_000));
        db.record_price(product, price, 0).await.unwrap();

        let path = format!("/api/notifications?after={}", feed["last_id"]);
        let (_, feed) = call(&app, "GET", &path, TOKEN, "").await;
        assert_eq!(
            feed["notifications"][0]["title"],
            "Baja de precio en Neobyte"
        );
        let path = format!("/api/notifications?after={}", feed["last_id"]);
        let (_, feed) = call(&app, "GET", &path, TOKEN, "").await;
        assert_eq!(feed["notifications"], json!([]));
    }

    #[tokio::test]
    async fn requires_the_token() {
        let app = app().await;
        for (method, path) in [
            ("GET", "/api/products"),
            ("POST", "/api/products"),
            ("DELETE", "/api/products/1"),
            ("GET", "/api/products/1/history"),
            ("GET", "/api/notifications"),
        ] {
            for token in ["", "wrong", "test-token-and-more"] {
                assert_eq!(call(&app, method, path, token, PC).await.0, 401, "{path}");
            }
        }
        assert_eq!(call(&app, "GET", "/health", "", "").await.0, 200);
    }

    #[tokio::test]
    async fn explains_why_a_product_cannot_be_added() {
        let app = app().await;
        for (body, expected) in [
            ("{}", 422),
            ("not json", 400),
            (r#"{"url":"http://192.168.1.1/"}"#, 422),
            (r#"{"url":"https://www.pccomponentes.com/x"}"#, 422),
            (r#"{"url":"https://www.neobyte.es/missing.html"}"#, 502),
        ] {
            let (status, answer) = call(&app, "POST", "/api/products", TOKEN, body).await;
            assert_eq!(status, expected, "{body}");
            assert!(answer["error"].is_string(), "{body}");
        }
    }
}
