//! Bridge between the interface and the Price Scout server.

mod connection;

use connection::Connection;
use price_scout_client::{Client, ClientError, PricePoint, Product, parse_address};
use tauri::{
    AppHandle, Manager, Runtime, State,
    plugin::{Builder as PluginBuilder, TauriPlugin},
};

/// Errors reach the interface as text.
type CommandResult<T> = Result<T, String>;

fn text(error: ClientError) -> String {
    error.to_string()
}

/// Address of the configured server. The token never goes back to the interface.
#[tauri::command]
fn server_address(connection: State<'_, Connection>) -> Option<String> {
    connection.address()
}

/// Saves the connection, but only once the server has accepted it.
#[tauri::command]
async fn connect(
    connection: State<'_, Connection>,
    address: String,
    token: String,
) -> CommandResult<()> {
    let address = parse_address(&address).map_err(text)?;
    let client = Client::new(address.clone(), &token).map_err(text)?;
    client.products().await.map_err(text)?;
    connection.save(&address, token.trim())
}

#[tauri::command]
fn disconnect(connection: State<'_, Connection>) -> CommandResult<()> {
    connection.forget()
}

#[tauri::command]
async fn products(connection: State<'_, Connection>) -> CommandResult<Vec<Product>> {
    connection.client()?.products().await.map_err(text)
}

#[tauri::command]
async fn add_product(connection: State<'_, Connection>, url: String) -> CommandResult<Product> {
    connection.client()?.add_product(&url).await.map_err(text)
}

#[tauri::command]
async fn remove_product(connection: State<'_, Connection>, id: i64) -> CommandResult<()> {
    connection.client()?.remove_product(id).await.map_err(text)
}

#[tauri::command]
async fn history(connection: State<'_, Connection>, id: i64) -> CommandResult<Vec<PricePoint>> {
    connection.client()?.history(id).await.map_err(text)
}

fn load_connection<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let folder = app.path().app_data_dir()?;
    app.manage(Connection::load(folder.join("connection.json")));
    Ok(())
}

/// Keeps the web view on the app's own pages, as they can reach its commands.
fn stay_in_app<R: Runtime>() -> TauriPlugin<R> {
    PluginBuilder::new("stay-in-app")
        .on_navigation(|_, url| {
            url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost")
        })
        .build()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(stay_in_app())
        .setup(|app| Ok(load_connection(app.handle())?))
        .invoke_handler(tauri::generate_handler![
            server_address,
            connect,
            disconnect,
            products,
            add_product,
            remove_product,
            history
        ])
        .run(tauri::generate_context!())
        .expect("the app could not start");
}
