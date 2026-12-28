//! Bridge between the interface and the Price Scout server.

mod connection;

use connection::{Connection, Status};
use price_scout_client::{ClientError, NewUser, PricePoint, Product, Server, User, parse_address};
use tauri::{
    AppHandle, Manager, Runtime, State,
    plugin::{Builder as PluginBuilder, TauriPlugin},
};

/// Errors reach the interface as text.
type CommandResult<T> = Result<T, String>;

fn text(error: ClientError) -> String {
    error.to_string()
}

impl Connection {
    /// Prepares an answer for the interface. If the server says that the session
    /// is over, it is forgotten here too.
    fn answer<T>(&self, result: Result<T, ClientError>) -> CommandResult<T> {
        if matches!(result, Err(ClientError::Unauthorized)) {
            self.end()?;
        }
        result.map_err(text)
    }
}

/// Address and user, or nothing the first time the app runs.
#[tauri::command]
fn status(connection: State<'_, Connection>) -> Option<Status> {
    connection.status()
}

/// Whether the server is new and has to be given an administrator.
#[tauri::command]
async fn needs_setup(address: String) -> CommandResult<bool> {
    let server = Server::new(parse_address(&address).map_err(text)?).map_err(text)?;
    server.needs_setup().await.map_err(text)
}

#[tauri::command]
async fn set_up(
    connection: State<'_, Connection>,
    address: String,
    username: String,
    password: String,
) -> CommandResult<()> {
    let address = parse_address(&address).map_err(text)?;
    let server = Server::new(address.clone()).map_err(text)?;
    let session = server.set_up(&username, &password).await.map_err(text)?;
    connection.start(&address, session)
}

#[tauri::command]
async fn log_in(
    connection: State<'_, Connection>,
    address: String,
    username: String,
    password: String,
) -> CommandResult<()> {
    let address = parse_address(&address).map_err(text)?;
    let server = Server::new(address.clone()).map_err(text)?;
    let session = server.log_in(&username, &password).await.map_err(text)?;
    connection.start(&address, session)
}

/// Logs out even without connection. The server then closes the session by
/// itself once it has gone unused for long enough.
#[tauri::command]
async fn log_out(connection: State<'_, Connection>) -> CommandResult<()> {
    if let Ok(client) = connection.client() {
        let _ = client.log_out().await;
    }
    connection.end()
}

#[tauri::command]
async fn change_password(
    connection: State<'_, Connection>,
    current: String,
    new: String,
) -> CommandResult<()> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.change_password(&current, &new).await)?;
    connection.password_changed()
}

#[tauri::command]
async fn users(connection: State<'_, Connection>) -> CommandResult<Vec<User>> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.users().await)
}

#[tauri::command]
async fn create_user(
    connection: State<'_, Connection>,
    username: String,
) -> CommandResult<NewUser> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.create_user(&username).await)
}

#[tauri::command]
async fn reset_password(connection: State<'_, Connection>, id: i64) -> CommandResult<String> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.reset_password(id).await)
}

#[tauri::command]
async fn set_access(connection: State<'_, Connection>, id: i64, active: bool) -> CommandResult<()> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.set_access(id, active).await)
}

#[tauri::command]
async fn remove_user(connection: State<'_, Connection>, id: i64) -> CommandResult<()> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.remove_user(id).await)
}

#[tauri::command]
async fn products(connection: State<'_, Connection>) -> CommandResult<Vec<Product>> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.products().await)
}

#[tauri::command]
async fn add_product(connection: State<'_, Connection>, url: String) -> CommandResult<Product> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.add_product(&url).await)
}

#[tauri::command]
async fn remove_product(connection: State<'_, Connection>, id: i64) -> CommandResult<()> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.remove_product(id).await)
}

#[tauri::command]
async fn history(connection: State<'_, Connection>, id: i64) -> CommandResult<Vec<PricePoint>> {
    let client = connection.answer(connection.client())?;
    connection.answer(client.history(id).await)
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
            status,
            needs_setup,
            set_up,
            log_in,
            log_out,
            change_password,
            users,
            create_user,
            reset_password,
            set_access,
            remove_user,
            products,
            add_product,
            remove_product,
            history
        ])
        .run(tauri::generate_context!())
        .expect("the app could not start");
}
