//! Runs the client against the real server, with a fake store behind it.

use std::sync::Arc;

use async_trait::async_trait;
use price_scout_client::{Client, ClientError, Server};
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
    let app = api::router(db, Arc::new(FakeStore));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async { axum::serve(listener, app).await });
    Url::parse(&url).unwrap()
}

const PASSWORD: &str = "a long password";

/// Creates the administrator of a new server.
async fn set_up(address: &Url) -> Client {
    let server = Server::new(address.clone()).unwrap();
    assert!(server.needs_setup().await.unwrap());
    let session = server.set_up("ana", PASSWORD).await.unwrap();
    assert!(session.user.is_admin);
    assert!(!server.needs_setup().await.unwrap());
    Client::new(address.clone(), session.token).unwrap()
}

#[tokio::test]
async fn manages_users() {
    let address = start_server().await;
    let admin = set_up(&address).await;
    let server = Server::new(address.clone()).unwrap();

    let new = admin.create_user("bea").await.unwrap();
    let session = server.log_in("bea", &new.password).await.unwrap();
    assert!(session.user.must_change_password);
    let bea = Client::new(address, session.token).unwrap();
    assert!(matches!(
        bea.products().await,
        Err(ClientError::Rejected(_))
    ));
    bea.change_password(&new.password, PASSWORD).await.unwrap();
    assert!(bea.products().await.unwrap().is_empty());
    assert!(matches!(bea.users().await, Err(ClientError::Rejected(_))));

    admin.set_access(new.user.id, false).await.unwrap();
    assert!(matches!(
        bea.products().await,
        Err(ClientError::Unauthorized)
    ));
    admin.set_access(new.user.id, true).await.unwrap();
    let password = admin.reset_password(new.user.id).await.unwrap();
    assert!(server.log_in("bea", &password).await.is_ok());

    admin.remove_user(new.user.id).await.unwrap();
    assert_eq!(admin.users().await.unwrap().len(), 1);
    let error = server.log_in("bea", &password).await.err().unwrap();
    assert_eq!(error.to_string(), "wrong user name or password");

    admin.log_out().await.unwrap();
    assert!(matches!(
        admin.users().await,
        Err(ClientError::Unauthorized)
    ));
}

#[tokio::test]
async fn manages_products() {
    let client = set_up(&start_server().await).await;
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
    let address = start_server().await;
    let client = set_up(&address).await;
    let stranger = Client::new(address, "wrong".to_owned()).unwrap();
    assert!(matches!(
        stranger.products().await,
        Err(ClientError::Unauthorized)
    ));

    let error = client.add_product("https://example.com/").await;
    assert!(matches!(error, Err(ClientError::Rejected(reason)) if reason == "store not supported"));

    let nobody = Server::new(Url::parse("http://127.0.0.1:1").unwrap()).unwrap();
    assert!(matches!(
        nobody.needs_setup().await,
        Err(ClientError::Unreachable)
    ));
}
