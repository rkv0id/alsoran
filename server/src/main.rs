use alsoran_server::db::Db;
use alsoran_server::App;
use std::sync::Arc;
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let setting =
        |name: &str, otherwise: &str| std::env::var(name).unwrap_or_else(|_| otherwise.into());
    let url = setting(
        "ALSORAN_DATABASE_URL",
        "postgres://alsoran@localhost/alsoran",
    );
    let listen = setting("ALSORAN_LISTEN", "0.0.0.0:8080");
    let mut zone = setting("ALSORAN_TIMEZONE", "UTC");

    // Take the port first: a second copy on the same port stops here, with one plain line.
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("alsoran: cannot listen on {listen}: {error}");
            std::process::exit(1);
        }
    };

    let db = Db::new(url);
    // The database may come up after the service. Keep trying; never crash-loop.
    while let Err(error) = db.init().await {
        eprintln!("alsoran: waiting for the database: {error}");
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    if !db.knows_zone(&zone).await {
        eprintln!("alsoran: Postgres does not know the time zone {zone:?}; times are shown in UTC");
        zone = "UTC".into();
    }

    // Files need an object store. Without one, or with one that is wrongly set, the rest works.
    let store = match alsoran_server::files::Store::from_env() {
        Ok(Some(store)) => match store.check().await {
            Ok(()) => Some(store),
            Err(words) => {
                eprintln!("alsoran: {words}; files will fail until it answers");
                Some(store)
            }
        },
        Ok(None) => None,
        Err(words) => {
            eprintln!("alsoran: {words}; files are off");
            None
        }
    };
    let files = if store.is_some() {
        "files on"
    } else {
        "files off: no ALSORAN_S3_URL"
    };
    eprintln!("alsoran: listening on {listen}, times in {zone}, {files}");
    axum::serve(
        listener,
        alsoran_server::app(Arc::new(App { db, zone, store })),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .expect("server");
}
