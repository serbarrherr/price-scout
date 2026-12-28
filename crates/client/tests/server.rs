//! Runs the client against the real server, with a fake store behind it.

use std::sync::Arc;

use async_trait::async_trait;
use price_scout_client::{Client, ClientError};
use price_scout_core::{Price, Product, ProductUrl};
use price_scout_server::{
    api,
    db::Database,
    fetch::{LookupError, ProductSource},
};
use url::Url;

struct FakeStore;

#[async_trait]
impl ProductSource for FakeStore {
    async fn look_up(&self, _: &ProductUrl) -> Result<Product, LookupError> {
        Ok(Product {
            title: "PC".to_owned(),
            price: Some(Price::from_cents(119_890)),
        })
    }
}

async fn start_server() -> Url {
    let db = Database::in_memory().await.unwrap();
    let app = api::router(db, Arc::new(FakeStore), "token");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async { axum::serve(listener, app).await });
    Url::parse(&url).unwrap()
}

#[tokio::test]
async fn manages_products() {
    let client = Client::new(start_server().await, "token").unwrap();
    let added = client
        .add_product("https://www.neobyte.es/pc-1.html")
        .await
        .unwrap();
    assert_eq!(added.store, "neobyte");
    assert_eq!(added.price_cents, Some(119_890));
    assert_eq!(
        client.products().await.unwrap(),
        std::slice::from_ref(&added)
    );

    let history = client.history(added.id).await.unwrap();
    assert_eq!(history.len(), 1);

    client.remove_product(added.id).await.unwrap();
    assert!(client.products().await.unwrap().is_empty());
}

#[tokio::test]
async fn explains_failures() {
    let server = start_server().await;
    let stranger = Client::new(server.clone(), "wrong").unwrap();
    assert!(matches!(
        stranger.products().await,
        Err(ClientError::Unauthorized)
    ));

    let client = Client::new(server, "token").unwrap();
    let error = client.add_product("https://example.com/").await;
    assert!(matches!(error, Err(ClientError::Rejected(reason)) if reason == "store not supported"));

    let nobody = Client::new(Url::parse("http://127.0.0.1:1").unwrap(), "token").unwrap();
    assert!(matches!(
        nobody.products().await,
        Err(ClientError::Unreachable)
    ));
}
