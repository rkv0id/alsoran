use alsoran_server::db::Db;
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let url = std::env::var("ALSORAN_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://alsoran@localhost/alsoran".into());
    let listen = std::env::var("ALSORAN_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".into());

    let db = Db::new(url);
    // The database may come up after the service. Keep trying; never crash-loop.
    while let Err(error) = db.init().await {
        eprintln!("alsoran: waiting for the database: {error}");
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .unwrap_or_else(|error| panic!("cannot listen on {listen}: {error}"));
    eprintln!("alsoran: listening on {listen}");
    axum::serve(listener, alsoran_server::app(db))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .expect("server");
}
