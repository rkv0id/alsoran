//! A request whose code panics answers 500 and the service goes on.

use axum::routing::get;
use axum::Router;
use std::io::{Read, Write};

/// A handler with a made-up bug.
async fn boom() -> &'static str {
    if "made up".len() > 1 {
        panic!("a made-up bug");
    }
    "never"
}

fn ask(address: std::net::SocketAddr, path: &str) -> String {
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

#[tokio::test]
async fn a_page_that_panics_answers_500_and_the_rest_goes_on() {
    let app = Router::new()
        .route("/boom", get(boom))
        .route("/api/boom", get(boom))
        .route("/ok", get(|| async { "ok" }))
        .layer(axum::middleware::from_fn(alsoran_server::mend));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let answers = tokio::task::spawn_blocking(move || {
        ["/boom", "/api/boom", "/ok", "/boom", "/ok"].map(|path| ask(address, path))
    })
    .await
    .unwrap();
    assert!(answers[0].starts_with("HTTP/1.1 500") && answers[0].contains("This page broke"));
    assert!(
        answers[1].starts_with("HTTP/1.1 500")
            && answers[1].contains(r#"{"error":"Something broke here"#)
    );
    assert!(answers[2].starts_with("HTTP/1.1 200") && answers[2].ends_with("ok"));
    // Again, and still up.
    assert!(answers[3].starts_with("HTTP/1.1 500") && answers[4].starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn a_caught_future_hands_back_its_value_or_its_panic() {
    let fine = alsoran_server::Caught(Box::pin(async { 7 })).await;
    assert_eq!(fine.unwrap(), 7);
    let broken = alsoran_server::Caught(Box::pin(boom())).await;
    assert!(broken.is_err());
}
