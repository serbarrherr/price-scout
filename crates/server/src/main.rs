use std::{env, error::Error, sync::Arc};

use price_scout_server::{
    api,
    auth::{Passwords, temporary_password},
    config::Config,
    db::Database,
    fetch::StoreClient,
    monitor::Monitor,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info"))
        // The HTML parser logs thousands of harmless warnings per page.
        .add_directive("html5ever=error".parse()?);
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let config = Config::from_env()?;
    let db = Database::open(&config.database).await?;
    match env::args().nth(1).as_deref() {
        None => serve(config, db).await,
        Some("reset-admin") => reset_admin(&db).await,
        Some(_) => Err("usage: price-scout-server [reset-admin]".into()),
    }
}

/// For an administrator who forgot the password. Being able to run commands on
/// the server is what proves who they are.
async fn reset_admin(db: &Database) -> Result<(), Box<dyn Error>> {
    let password = temporary_password();
    let hash = Passwords::default().hash(password.clone()).await?;
    let name = db.reset_admin_password(&hash).await?;
    let name = name.ok_or("there is no administrator yet: create it from the app")?;
    println!("User: {name}\nTemporary password: {password}");
    Ok(())
}

async fn serve(config: Config, db: Database) -> Result<(), Box<dyn Error>> {
    if !db.has_admin().await? {
        warn!("no administrator yet: connect with the app now to create it");
    }
    let source = Arc::new(StoreClient::new()?);
    let monitor = Monitor {
        db: db.clone(),
        source: source.clone(),
        interval: config.check_interval,
    };

    let listener = TcpListener::bind(config.bind).await?;
    info!(address = %config.bind, "listening");
    let mut monitor = tokio::spawn(async move { monitor.run().await });

    // Containers are stopped with SIGTERM, terminals with SIGINT.
    let mut terminate = signal(SignalKind::terminate())?;
    let server =
        axum::serve(listener, api::router(db, source)).with_graceful_shutdown(async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        });
    tokio::select! {
        result = server => result?,
        // It never ends on its own. Without it the server would look healthy but
        // check nothing, so exit and let the container restart.
        _ = &mut monitor => return Err("price checks stopped unexpectedly".into()),
    }
    monitor.abort();
    info!("stopped");
    Ok(())
}
