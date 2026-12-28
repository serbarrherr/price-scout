use std::{error::Error, sync::Arc};

use price_scout_server::{api, config::Config, db::Database, fetch::StoreClient, monitor::Monitor};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};
use tracing::info;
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
    let server = axum::serve(listener, api::router(db, source, &config.api_token))
        .with_graceful_shutdown(async move {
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
