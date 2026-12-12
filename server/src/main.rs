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
    let telegram = alsoran_server::pass::Telegram::from_env().unwrap_or_else(|words| {
        eprintln!("alsoran: {words}; no messages will be sent");
        None
    });
    let own = std::env::var("ALSORAN_OWN_URL")
        .ok()
        .filter(|own| !own.is_empty());
    if let Some(own) = &own {
        let _ = alsoran_server::OWN_URL.set(own.clone());
    }
    match std::env::var("ALSORAN_GRAFANA_URL") {
        Ok(pattern) if pattern.starts_with("http://") || pattern.starts_with("https://") => {
            let _ = alsoran_server::GRAFANA_URL.set(pattern);
        }
        Ok(pattern) if !pattern.is_empty() => {
            eprintln!("alsoran: ALSORAN_GRAFANA_URL is not a web address; runs get no link")
        }
        _ => {}
    }
    if let Ok(asked) = std::env::var("ALSORAN_CURVE_DETAIL") {
        match asked.parse::<i64>() {
            Ok(detail) if (64..=65_536).contains(&detail) => {
                let _ = alsoran_server::lines::DETAIL.set(detail);
            }
            _ => eprintln!(
                "alsoran: ALSORAN_CURVE_DETAIL is not a number from 64 to 65536; curves keep {} stretches a doubling",
                alsoran_server::limits::CURVE_DETAIL
            ),
        }
    }
    let messages = if telegram.is_some() {
        "Telegram on"
    } else {
        "Telegram off"
    };
    eprintln!("alsoran: listening on {listen}, times in {zone}, {files}, {messages}");
    let app = Arc::new(App { db, zone, store });

    // The minute pass runs beside the service. A failure is one line, and the next minute tries again.
    let tended = app.clone();
    tokio::spawn(async move {
        let rules = alsoran_server::pass::Rules::default();
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let pass = alsoran_server::pass::pass(
                &tended.db,
                tended.store.as_ref(),
                telegram.as_ref(),
                own.as_deref(),
                &rules,
            );
            // A pass that panics is caught too, so the next minute still comes.
            match alsoran_server::Caught(Box::pin(pass)).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => eprintln!("alsoran: the minute pass: {error}"),
                Err(_) => eprintln!("alsoran: the minute pass broke; the next minute tries again"),
            }
        }
    });
    axum::serve(listener, alsoran_server::app(app))
        .with_graceful_shutdown(stop())
        .await
        .expect("server");
}

/// Ends on Ctrl-C or on the stop signal that Docker and Kubernetes send. As the first process
/// of a container alsoran gets no default handling, so without this it would be killed late.
async fn stop() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut asked = signal(SignalKind::terminate()).expect("the stop signal");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = asked.recv() => {}
    }
}
