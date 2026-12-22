//! HTTP round-trip tests for the /skin route and look cookies (no Postgres needed).

use alsoran_server::db::Db;
use alsoran_server::App;
use std::io::{Read, Write};
use std::sync::Arc;

fn request(address: std::net::SocketAddr, path: &str, cookie: Option<&str>) -> String {
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    let cookie_line = cookie
        .map(|c| format!("Cookie: {c}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: x\r\n{cookie_line}Connection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

fn header_values<'a>(response: &'a str, name: &str) -> Vec<&'a str> {
    let head = response.split("\r\n\r\n").next().unwrap_or("");
    let prefix = format!("{}:", name.to_ascii_lowercase());
    head.lines()
        .skip(1)
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            (k.to_ascii_lowercase() + ":" == prefix).then_some(v.trim())
        })
        .collect()
}

#[tokio::test]
async fn skin_route_round_trip_and_back_url_rejection() {
    let router = alsoran_server::app(Arc::new(App {
        db: Db::new("postgres://unused"),
        zone: "UTC".into(),
        store: None,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let (set_res, page_res, default_res, bad_board_res, bad_responses) =
        tokio::task::spawn_blocking(move || {
            let set_res = request(
                address,
                "/skin?skin=dark&font=plex&board=list&back=%2Fp%2Fproj%2Fexp%3Fsort%3Dloss",
                None,
            );
            let cookies: Vec<String> = header_values(&set_res, "set-cookie")
                .into_iter()
                .map(|c| c.split(';').next().unwrap().to_string())
                .collect();
            let cookie_header = cookies.join("; ");
            // Fallback 404 renders through view::page with the request's cookies and path.
            let page_res = request(address, "/no-such-page?x=1", Some(&cookie_header));
            let default_res = request(address, "/no-such-page", None);
            let bad_board_res = request(address, "/skin?board=masonry&back=%2F", None);
            let bad_responses = [
                "/skin?skin=light&back=https%3A%2F%2Fevil.example",
                "/skin?skin=light&back=%2F%2Fevil.example",
                "/skin?skin=light&back=%2F%5Cevil.example",
                "/skin?skin=light&back=javascript%3Aalert(1)",
                "/skin?skin=light&back=evil.example%2Ffoo",
                "/skin?skin=light",
            ]
            .map(|url| request(address, url, None));
            (set_res, page_res, default_res, bad_board_res, bad_responses)
        })
        .await
        .unwrap();

    assert!(set_res.starts_with("HTTP/1.1 303"));
    assert_eq!(
        header_values(&set_res, "location"),
        vec!["/p/proj/exp?sort=loss"]
    );
    let set_cookies = header_values(&set_res, "set-cookie");
    assert_eq!(set_cookies.len(), 3);
    assert!(set_cookies
        .iter()
        .any(|c| c.starts_with("alsoran-skin=dark;")
            && c.contains("Path=/")
            && c.contains("SameSite=Lax")));
    assert!(set_cookies
        .iter()
        .any(|c| c.starts_with("alsoran-font=plex;")
            && c.contains("Path=/")
            && c.contains("SameSite=Lax")));
    assert!(set_cookies
        .iter()
        .any(|c| c.starts_with("alsoran-board=list;")
            && c.contains("Path=/")
            && c.contains("SameSite=Lax")));

    assert!(page_res.contains(r#"<html lang="en" data-skin="dark" data-font="plex">"#));
    assert!(page_res.contains(r##"<meta name="theme-color" content="#161616">"##));
    assert!(page_res.contains(r#"href="/skin?skin=light&amp;back=%2Fno-such-page%3Fx%3D1""#));
    assert!(page_res.contains(
        r#"<a class="tog on" href="/skin?board=list&amp;back=%2Fno-such-page%3Fx%3D1" aria-current="true">"#
    ));

    assert!(default_res.contains(r#"<html lang="en" data-skin="classic" data-font="classic">"#));
    assert!(default_res.contains(
        r#"<a class="tog on" href="/skin?board=cards&amp;back=%2Fno-such-page" aria-current="true">"#
    ));

    assert!(bad_board_res.starts_with("HTTP/1.1 303"));
    assert!(header_values(&bad_board_res, "set-cookie").is_empty());

    for bad in bad_responses {
        assert!(bad.starts_with("HTTP/1.1 303"));
        assert_eq!(header_values(&bad, "location"), vec!["/"]);
    }
}
