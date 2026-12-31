//! HTTP API used by the app. All but logging in and `/health` needs a session.

mod accounts;

use std::{sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use price_scout_core::{Price, ProductUrl, Store};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::error;

use crate::{
    auth::{HashingError, Passwords, Throttle, hash_token},
    db::{Database, PricePoint, TrackedProduct, User},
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
    passwords: Passwords,
    throttle: Arc<Throttle>,
}

pub fn router(db: Database, source: Arc<dyn ProductSource>) -> Router {
    let api = Api {
        db,
        source,
        passwords: Passwords::default(),
        throttle: Arc::default(),
    };
    let products = Router::new()
        .route("/api/products", get(list_products).post(add_product))
        .route("/api/products/{id}", delete(remove_product))
        .route("/api/products/{id}/history", get(product_history))
        .route("/api/notifications", get(notifications));
    let users = Router::new()
        .route(
            "/api/users",
            get(accounts::list_users).post(accounts::create_user),
        )
        .route("/api/users/{id}", delete(accounts::remove_user))
        .route("/api/users/{id}/password", post(accounts::reset_password))
        .route("/api/users/{id}/access", put(accounts::set_access))
        .route_layer(middleware::from_fn(require_admin));

    // Layers run from the last to the first: the session comes before the rest.
    let private = products
        .merge(users)
        .route_layer(middleware::from_fn(require_own_password))
        .route("/api/me", get(accounts::me))
        .route("/api/me/password", put(accounts::change_password))
        .route("/api/logout", post(accounts::log_out))
        .route_layer(middleware::from_fn_with_state(api.clone(), require_session));
    Router::new()
        .route(
            "/api/setup",
            get(accounts::setup_status).post(accounts::setup),
        )
        .route("/api/login", post(accounts::log_in))
        .merge(private)
        .layer(middleware::from_fn(forbid_caching))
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

async fn forbid_caching(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let no_store = HeaderValue::from_static("no-store");
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, no_store);
    response
}

/// Identifies the user, for the handlers and the checks that follow.
async fn require_session(
    State(api): State<Api>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(hash_token);
    let user = match &token {
        Some(token) => api.db.session_user(token, unix_now()).await?,
        None => None,
    };
    let (Some(token), Some(user)) = (token, user) else {
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "the session is over".into(),
        ));
    };
    request.extensions_mut().insert(token);
    request.extensions_mut().insert(user);
    Ok(next.run(request).await)
}

/// A temporary password is only good for choosing another.
async fn require_own_password(
    Extension(user): Extension<User>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if user.must_change_password {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "the temporary password must be changed first".into(),
        ));
    }
    Ok(next.run(request).await)
}

async fn require_admin(
    Extension(user): Extension<User>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if !user.is_admin {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "only for the administrator".into(),
        ));
    }
    Ok(next.run(request).await)
}

fn read_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    body.map(|Json(body)| body)
        .map_err(|error| ApiError(error.status(), error.body_text()))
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
    failing_since: Option<i64>,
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
            failing_since: product.failing_since,
        }
    }
}

async fn list_products(
    State(api): State<Api>,
    Extension(user): Extension<User>,
) -> Result<Json<Vec<ProductView>>, ApiError> {
    let products = api.db.products(user.id).await?;
    Ok(Json(products.into_iter().map(Into::into).collect()))
}

#[derive(Deserialize)]
struct NewProduct {
    url: String,
}

/// Follows a product, answering 201 if it is new to the user and 200 if not.
async fn add_product(
    State(api): State<Api>,
    Extension(user): Extension<User>,
    body: Result<Json<NewProduct>, JsonRejection>,
) -> Result<(StatusCode, Json<ProductView>), ApiError> {
    let url = ProductUrl::parse(&read_body(body)?.url)
        .map_err(|error| ApiError(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    let mut followed = api.db.follow(user.id, &url).await?;
    if followed.is_none() {
        let product = api
            .source
            .look_up(&url)
            .await
            .map_err(|error| ApiError(StatusCode::BAD_GATEWAY, error.to_string()))?;
        api.db.add(&url, &product, unix_now()).await?;
        followed = api.db.follow(user.id, &url).await?;
    }
    let (product, new) = followed.ok_or_else(ApiError::not_found)?;
    let status = if new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(product.into())))
}

async fn remove_product(
    State(api): State<Api>,
    Extension(user): Extension<User>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    if api.db.unfollow(user.id, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

async fn product_history(
    State(api): State<Api>,
    Extension(user): Extension<User>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<PricePoint>>, ApiError> {
    let history = api.db.history(user.id, id).await?;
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
    Extension(user): Extension<User>,
    Query(position): Query<FeedPosition>,
) -> Result<Json<Feed>, ApiError> {
    let feed = api.db.changes(user.id, position.after).await?;
    let mut notifications: Vec<_> = feed
        .changes
        .iter()
        .filter_map(Notification::for_change)
        .collect();
    notifications.extend(Notification::for_outages(&feed.outages));
    Ok(Json(Feed {
        last_id: feed.last_id,
        notifications,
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

impl From<HashingError> for ApiError {
    fn from(error: HashingError) -> Self {
        error!(%error, "could not serve a request");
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

    const PASSWORD: &str = "a long password";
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

    fn credentials(name: &str, password: &str) -> String {
        json!({ "username": name, "password": password }).to_string()
    }

    /// A server with its administrator, called ana, and her session.
    async fn app() -> (Router, Database, String) {
        let db = Database::in_memory().await.unwrap();
        let app = router(db.clone(), Arc::new(FakeStore));
        let body = credentials("Ana", PASSWORD);
        let (status, session) = call(&app, "POST", "/api/setup", "", &body).await;
        assert_eq!(status, 201);
        (app, db, text(&session["token"]))
    }

    /// Creates a user, who still has the temporary password. Returns their id,
    /// that password and a session.
    async fn new_user(app: &Router, admin: &str, name: &str) -> (i64, String, String) {
        let body = json!({ "username": name }).to_string();
        let (status, created) = call(app, "POST", "/api/users", admin, &body).await;
        assert_eq!(status, 201);
        let password = text(&created["password"]);
        let token = log_in(app, name, &password).await.unwrap();
        (created["user"]["id"].as_i64().unwrap(), password, token)
    }

    async fn log_in(app: &Router, name: &str, password: &str) -> Result<String, u16> {
        let body = credentials(name, password);
        let (status, session) = call(app, "POST", "/api/login", "", &body).await;
        (status == 200)
            .then(|| text(&session["token"]))
            .ok_or(status)
    }

    async fn change_password(app: &Router, token: &str, current: &str, new: &str) -> u16 {
        let body = json!({ "current": current, "new": new }).to_string();
        call(app, "PUT", "/api/me/password", token, &body).await.0
    }

    fn text(value: &Value) -> String {
        value.as_str().unwrap().to_owned()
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
        let (app, _, token) = app().await;
        let (status, created) = call(&app, "POST", "/api/products", &token, PC).await;
        assert_eq!(status, 201);
        assert_eq!(created["store"], "neobyte");
        assert_eq!(created["url"], "https://www.neobyte.es/pc-1.html");
        assert_eq!(created["price_cents"], 119_890);

        assert_eq!(call(&app, "POST", "/api/products", &token, PC).await.0, 200);
        let (_, list) = call(&app, "GET", "/api/products", &token, "").await;
        assert_eq!(list, json!([created]));

        let path = format!("/api/products/{}", created["id"]);
        let (_, history) = call(&app, "GET", &format!("{path}/history"), &token, "").await;
        assert_eq!(history[0]["price_cents"], 119_890);

        assert_eq!(call(&app, "DELETE", &path, &token, "").await.0, 204);
        assert_eq!(call(&app, "DELETE", &path, &token, "").await.0, 404);
    }

    #[tokio::test]
    async fn serves_notifications_from_where_the_app_left_off() {
        let (app, db, token) = app().await;
        call(&app, "POST", "/api/products", &token, PC).await;

        let (_, feed) = call(&app, "GET", "/api/notifications", &token, "").await;
        assert_eq!(feed["notifications"], json!([]));

        let product = &db.products(1).await.unwrap()[0];
        let price = Some(Price::from_cents(100_000));
        db.record_price(product, price, 0).await.unwrap();

        let path = format!("/api/notifications?after={}", feed["last_id"]);
        let (_, feed) = call(&app, "GET", &path, &token, "").await;
        assert_eq!(
            feed["notifications"][0]["title"],
            "Baja de precio en Neobyte"
        );
        let path = format!("/api/notifications?after={}", feed["last_id"]);
        let (_, feed) = call(&app, "GET", &path, &token, "").await;
        assert_eq!(feed["notifications"], json!([]));
    }

    const PRODUCT_ROUTES: [(&str, &str); 5] = [
        ("GET", "/api/products"),
        ("POST", "/api/products"),
        ("DELETE", "/api/products/1"),
        ("GET", "/api/products/1/history"),
        ("GET", "/api/notifications"),
    ];
    const ADMIN_ROUTES: [(&str, &str); 5] = [
        ("GET", "/api/users"),
        ("POST", "/api/users"),
        ("DELETE", "/api/users/1"),
        ("POST", "/api/users/1/password"),
        ("PUT", "/api/users/1/access"),
    ];
    const OWN_ROUTES: [(&str, &str); 3] = [
        ("GET", "/api/me"),
        ("PUT", "/api/me/password"),
        ("POST", "/api/logout"),
    ];

    #[tokio::test]
    async fn requires_a_session() {
        let (app, _, token) = app().await;
        let routes = PRODUCT_ROUTES
            .iter()
            .chain(&ADMIN_ROUTES)
            .chain(&OWN_ROUTES);
        for (method, path) in routes {
            for wrong in ["", "wrong", &token[1..], &format!("{token}0")] {
                assert_eq!(call(&app, method, path, wrong, PC).await.0, 401, "{path}");
            }
        }
        assert_eq!(call(&app, "GET", "/health", "", "").await.0, 200);
    }

    #[tokio::test]
    async fn the_administrator_is_created_only_once() {
        let app = router(Database::in_memory().await.unwrap(), Arc::new(FakeStore));
        let (_, status) = call(&app, "GET", "/api/setup", "", "").await;
        assert_eq!(status, json!({ "needed": true }));
        for (name, password) in [("ana", "short"), ("a b", PASSWORD), ("", PASSWORD)] {
            let body = credentials(name, password);
            assert_eq!(call(&app, "POST", "/api/setup", "", &body).await.0, 422);
        }

        // Two people at once: only one can win.
        let (ana, eve) = (credentials("ana", PASSWORD), credentials("eve", PASSWORD));
        let (first, second) = tokio::join!(
            call(&app, "POST", "/api/setup", "", &ana),
            call(&app, "POST", "/api/setup", "", &eve),
        );
        let mut statuses = [first.0, second.0];
        statuses.sort_unstable();
        assert_eq!(statuses, [201, 409]);
        assert_eq!(call(&app, "POST", "/api/setup", "", &eve).await.0, 409);
        let (_, status) = call(&app, "GET", "/api/setup", "", "").await;
        assert_eq!(status, json!({ "needed": false }));
    }

    #[tokio::test]
    async fn logs_in_and_out() {
        let (app, _, setup) = app().await;
        let token = log_in(&app, " ANA ", PASSWORD).await.unwrap();
        let (_, me) = call(&app, "GET", "/api/me", &token, "").await;
        assert_eq!(
            (&me["name"], &me["is_admin"]),
            (&json!("ana"), &json!(true))
        );
        assert_eq!(me.get("password_hash"), None);

        assert_eq!(call(&app, "POST", "/api/logout", &token, "").await.0, 204);
        assert_eq!(call(&app, "GET", "/api/me", &token, "").await.0, 401);
        assert_eq!(call(&app, "GET", "/api/me", &setup, "").await.0, 200);
    }

    #[tokio::test]
    async fn wrong_logins_look_alike_and_are_slowed_down() {
        let (app, _, _) = app().await;
        let answer = |name| {
            let (app, body) = (app.clone(), credentials(name, "wrong password"));
            async move { call(&app, "POST", "/api/login", "", &body).await }
        };
        let wrong_password = answer("ana").await;
        assert_eq!(wrong_password.0, 401);
        assert_eq!(wrong_password, answer("nobody").await);
        assert_eq!(wrong_password, answer("' OR 1=1 --").await);

        // One attempt was used above. All at once, so none has time to recover.
        let attempts = tokio::join!(
            answer("ana"),
            answer("ana"),
            answer("ana"),
            answer("ana"),
            answer("ana"),
        );
        assert_eq!(attempts.3.0, 401);
        assert_eq!(attempts.4.0, 429);
    }

    #[tokio::test]
    async fn temporary_passwords_must_be_changed() {
        let (app, _, admin) = app().await;
        let (_, temporary, token) = new_user(&app, &admin, "bea").await;
        for (method, path) in PRODUCT_ROUTES {
            assert_eq!(call(&app, method, path, &token, PC).await.0, 403, "{path}");
        }

        let other_device = log_in(&app, "bea", &temporary).await.unwrap();
        for (current, new) in [
            ("wrong password", PASSWORD),
            (temporary.as_str(), "short"),
            (temporary.as_str(), temporary.as_str()),
        ] {
            assert_eq!(change_password(&app, &token, current, new).await, 422);
        }
        assert_eq!(
            change_password(&app, &token, &temporary, PASSWORD).await,
            204
        );

        assert_eq!(call(&app, "GET", "/api/products", &token, "").await.0, 200);
        assert_eq!(call(&app, "GET", "/api/me", &other_device, "").await.0, 401);
        assert_eq!(log_in(&app, "bea", &temporary).await, Err(401));
        assert!(log_in(&app, "bea", PASSWORD).await.is_ok());
    }

    #[tokio::test]
    async fn only_the_administrator_manages_users() {
        let (app, _, admin) = app().await;
        let (id, temporary, token) = new_user(&app, &admin, "bea").await;
        change_password(&app, &token, &temporary, PASSWORD).await;
        for (method, path) in ADMIN_ROUTES {
            assert_eq!(
                call(&app, method, path, &token, "{}").await.0,
                403,
                "{path}"
            );
        }

        let (_, users) = call(&app, "GET", "/api/users", &admin, "").await;
        assert_eq!(users[1]["name"], "bea");
        let taken = r#"{"username":"BEA"}"#;
        assert_eq!(call(&app, "POST", "/api/users", &admin, taken).await.0, 409);
        // Nor can the administrator lock themselves out.
        assert_eq!(
            call(&app, "DELETE", "/api/users/1", &admin, "").await.0,
            404
        );

        // Blocking closes the session and prevents another.
        let access = format!("/api/users/{id}/access");
        for (body, status) in [
            (r#"{"active":false}"#, Err(401)),
            (r#"{"active":true}"#, Ok(())),
        ] {
            assert_eq!(call(&app, "PUT", &access, &admin, body).await.0, 204);
            assert_eq!(call(&app, "GET", "/api/me", &token, "").await.0, 401);
            assert_eq!(log_in(&app, "bea", PASSWORD).await.map(|_| ()), status);
        }

        let path = format!("/api/users/{id}/password");
        let (_, reset) = call(&app, "POST", &path, &admin, "").await;
        assert_eq!(log_in(&app, "bea", PASSWORD).await, Err(401));
        let token = log_in(&app, "bea", &text(&reset["password"]))
            .await
            .unwrap();

        let path = format!("/api/users/{id}");
        assert_eq!(call(&app, "DELETE", &path, &admin, "").await.0, 204);
        assert_eq!(call(&app, "GET", "/api/me", &token, "").await.0, 401);
    }

    #[tokio::test]
    async fn users_cannot_reach_each_other_s_products() {
        let (app, _, admin) = app().await;
        let (_, temporary, bea) = new_user(&app, &admin, "bea").await;
        change_password(&app, &bea, &temporary, PASSWORD).await;
        let (_, product) = call(&app, "POST", "/api/products", &admin, PC).await;
        let path = format!("/api/products/{}", product["id"]);

        let (_, list) = call(&app, "GET", "/api/products", &bea, "").await;
        assert_eq!(list, json!([]));
        assert_eq!(call(&app, "DELETE", &path, &bea, "").await.0, 404);
        let history = format!("{path}/history");
        assert_eq!(call(&app, "GET", &history, &bea, "").await.0, 404);

        assert_eq!(call(&app, "POST", "/api/products", &bea, PC).await.0, 201);
        assert_eq!(call(&app, "DELETE", &path, &admin, "").await.0, 204);
        assert_eq!(call(&app, "GET", &history, &bea, "").await.0, 200);
    }

    #[tokio::test]
    async fn explains_why_a_product_cannot_be_added() {
        let (app, _, token) = app().await;
        for (body, expected) in [
            ("{}", 422),
            ("not json", 400),
            (r#"{"url":"http://192.168.1.1/"}"#, 422),
            (r#"{"url":"https://www.pccomponentes.com/x"}"#, 422),
            (r#"{"url":"https://www.neobyte.es/missing.html"}"#, 502),
        ] {
            let (status, answer) = call(&app, "POST", "/api/products", &token, body).await;
            assert_eq!(status, expected, "{body}");
            assert!(answer["error"].is_string(), "{body}");
        }
    }
}
