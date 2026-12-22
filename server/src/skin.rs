//! Colour skin and typeface chosen by the browser, kept in plain cookies with no script.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

/// Cookie carrying the chosen colour skin.
pub const SKIN_COOKIE: &str = "alsoran-skin";
/// Cookie carrying the chosen typeface.
pub const FONT_COOKIE: &str = "alsoran-font";
/// Cookie carrying the chosen home-board layout.
pub const BOARD_COOKIE: &str = "alsoran-board";
/// One year, in seconds.
pub const MAX_AGE: u64 = 31_536_000;

/// Colour scheme of the screens. `Classic` follows the system (whiteprint/blueprint).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Skin {
    #[default]
    Classic,
    Light,
    Dark,
}

impl Skin {
    pub const ALL: [Self; 3] = [Self::Classic, Self::Light, Self::Dark];

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "classic" => Some(Self::Classic),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Typeface of the screens. `Classic` is Barlow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Font {
    #[default]
    Classic,
    Inter,
    Roboto,
    Plex,
}

impl Font {
    pub const ALL: [Self; 4] = [Self::Classic, Self::Inter, Self::Roboto, Self::Plex];

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "classic" => Some(Self::Classic),
            "inter" => Some(Self::Inter),
            "roboto" => Some(Self::Roboto),
            "plex" => Some(Self::Plex),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Inter => "inter",
            Self::Roboto => "roboto",
            Self::Plex => "plex",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Inter => "Inter",
            Self::Roboto => "Roboto",
            Self::Plex => "IBM Plex",
        }
    }
}

/// How experiments are laid out on the home board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoardView {
    #[default]
    Cards,
    List,
}

impl BoardView {
    pub const ALL: [Self; 2] = [Self::Cards, Self::List];

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "cards" => Some(Self::Cards),
            "list" => Some(Self::List),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cards => "cards",
            Self::List => "list",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Cards => "Cards",
            Self::List => "List",
        }
    }
}

/// The browser's skin, font and board cookies plus the current request's path and query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub skin: Skin,
    pub font: Font,
    pub board: BoardView,
    pub here: String,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            skin: Skin::Classic,
            font: Font::Classic,
            board: BoardView::Cards,
            here: "/".into(),
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Look {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let (skin, font) = read(&parts.headers);
        let board = read_board(&parts.headers);
        let raw = parts
            .uri
            .path_and_query()
            .map(|pq| pq.as_str())
            .unwrap_or("/");
        let here = safe_back(Some(raw)).to_string();
        Ok(Self {
            skin,
            font,
            board,
            here,
        })
    }
}

/// Finds a single cookie's value in request headers.
pub fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for raw in headers.get_all(header::COOKIE) {
        let Ok(text) = raw.to_str() else { continue };
        for pair in text.split(';') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            if key.trim() == name {
                return Some(value.trim());
            }
        }
    }
    None
}

/// Reads skin and font from request cookies, defaulting to classic/classic when absent or unknown.
pub fn read(headers: &HeaderMap) -> (Skin, Font) {
    let skin = cookie_value(headers, SKIN_COOKIE)
        .and_then(Skin::parse)
        .unwrap_or_default();
    let font = cookie_value(headers, FONT_COOKIE)
        .and_then(Font::parse)
        .unwrap_or_default();
    (skin, font)
}

/// Reads the home-board layout from request cookies, defaulting to cards when absent or unknown.
pub fn read_board(headers: &HeaderMap) -> BoardView {
    cookie_value(headers, BOARD_COOKIE)
        .and_then(BoardView::parse)
        .unwrap_or_default()
}

/// Builds a `Set-Cookie` header value with `Path=/`, `SameSite=Lax`, and a long `Max-Age`.
pub fn set_cookie(name: &str, value: &str) -> String {
    format!("{name}={value}; Path=/; Max-Age={MAX_AGE}; SameSite=Lax")
}

pub fn skin_cookie(skin: Skin) -> String {
    set_cookie(SKIN_COOKIE, skin.as_str())
}

pub fn font_cookie(font: Font) -> String {
    set_cookie(FONT_COOKIE, font.as_str())
}

pub fn board_cookie(board: BoardView) -> String {
    set_cookie(BOARD_COOKIE, board.as_str())
}

/// Keeps `back` only when it starts with a single `/` (never `//`, `/\`, a scheme, or
/// whitespace/control/non-ASCII bytes); otherwise falls back to `/`.
pub fn safe_back(back: Option<&str>) -> &str {
    match back {
        Some(path)
            if path.starts_with('/')
                && !path.starts_with("//")
                && !path.starts_with("/\\")
                && path.bytes().all(|b| (0x21..0x7f).contains(&b)) =>
        {
            path
        }
        _ => "/",
    }
}

#[derive(Deserialize)]
pub struct Choice {
    pub skin: Option<String>,
    pub font: Option<String>,
    pub board: Option<String>,
    pub back: Option<String>,
}

/// Builds the 303 redirect response for `GET /skin?skin=...&font=...&board=...&back=/path`.
pub fn respond(choice: &Choice) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(skin) = choice.skin.as_deref().and_then(Skin::parse) {
        if let Ok(value) = HeaderValue::from_str(&skin_cookie(skin)) {
            headers.append(header::SET_COOKIE, value);
        }
    }
    if let Some(font) = choice.font.as_deref().and_then(Font::parse) {
        if let Ok(value) = HeaderValue::from_str(&font_cookie(font)) {
            headers.append(header::SET_COOKIE, value);
        }
    }
    if let Some(board) = choice.board.as_deref().and_then(BoardView::parse) {
        if let Ok(value) = HeaderValue::from_str(&board_cookie(board)) {
            headers.append(header::SET_COOKIE, value);
        }
    }
    let back = safe_back(choice.back.as_deref());
    (headers, Redirect::to(back)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn defaults_when_cookies_absent_or_unknown() {
        let headers = HeaderMap::new();
        assert_eq!(read(&headers), (Skin::Classic, Font::Classic));
        assert_eq!(read_board(&headers), BoardView::Cards);

        let mut bad = HeaderMap::new();
        bad.insert(
            header::COOKIE,
            HeaderValue::from_static(
                "alsoran-skin=neon; alsoran-font=comic-sans; alsoran-board=masonry",
            ),
        );
        assert_eq!(read(&bad), (Skin::Classic, Font::Classic));
        assert_eq!(read_board(&bad), BoardView::Cards);
    }

    #[test]
    fn reads_valid_cookies_across_headers() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("other=1; alsoran-skin=dark"),
        );
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("alsoran-font=plex; alsoran-board=list; tail=2"),
        );
        assert_eq!(read(&headers), (Skin::Dark, Font::Plex));
        assert_eq!(read_board(&headers), BoardView::List);
    }

    #[test]
    fn board_view_parse_validation() {
        assert_eq!(BoardView::parse("cards"), Some(BoardView::Cards));
        assert_eq!(BoardView::parse("list"), Some(BoardView::List));
        for bad in ["", "CARDS", "List", "grid", "cards; Path=/", "list\r\n"] {
            assert_eq!(BoardView::parse(bad), None, "expected None for {bad:?}");
        }
    }

    #[test]
    fn cookie_round_trip_for_every_skin_font_and_board() {
        for skin in Skin::ALL {
            for font in Font::ALL {
                for board in BoardView::ALL {
                    let response = respond(&Choice {
                        skin: Some(skin.as_str().into()),
                        font: Some(font.as_str().into()),
                        board: Some(board.as_str().into()),
                        back: Some("/p/proj/exp?sort=loss".into()),
                    });
                    assert_eq!(response.status(), StatusCode::SEE_OTHER);
                    assert_eq!(
                        response.headers().get(header::LOCATION).unwrap(),
                        "/p/proj/exp?sort=loss"
                    );
                    let set_cookies: Vec<&str> = response
                        .headers()
                        .get_all(header::SET_COOKIE)
                        .iter()
                        .map(|v| v.to_str().unwrap())
                        .collect();
                    assert_eq!(set_cookies.len(), 3);
                    for cookie in &set_cookies {
                        assert!(cookie.contains("Path=/"));
                        assert!(cookie.contains("SameSite=Lax"));
                        assert!(cookie.contains(&format!("Max-Age={MAX_AGE}")));
                    }
                    // Feed the name=value pairs back as a browser Cookie header.
                    let sent = set_cookies
                        .iter()
                        .map(|c| c.split(';').next().unwrap())
                        .collect::<Vec<_>>()
                        .join("; ");
                    let mut req_headers = HeaderMap::new();
                    req_headers.insert(header::COOKIE, HeaderValue::from_str(&sent).unwrap());
                    assert_eq!(read(&req_headers), (skin, font));
                    assert_eq!(read_board(&req_headers), board);
                }
            }
        }
    }

    #[test]
    fn ignores_unknown_query_values_without_setting_cookies() {
        let response = respond(&Choice {
            skin: Some("sepia".into()),
            font: Some("papyrus".into()),
            board: Some("masonry".into()),
            back: Some("/storage".into()),
        });
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers().get(header::LOCATION).unwrap(),
            "/storage"
        );
        assert!(response.headers().get(header::SET_COOKIE).is_none());
    }

    #[test]
    fn rejects_unsafe_back_urls() {
        for bad in [
            "",
            "//evil.example",
            "///evil.example/path",
            "/\\evil.example",
            "https://evil.example",
            "http://evil.example/p/foo",
            "javascript:alert(1)",
            "evil.example/path",
            " /p/foo",
            "/p/foo\r\nSet-Cookie: x=1",
            "/p/foo\nbar",
            "/p/foo bar",
            "/p/caf\u{e9}",
        ] {
            assert_eq!(safe_back(Some(bad)), "/", "expected rejection for {bad:?}");
            let response = respond(&Choice {
                skin: Some("light".into()),
                font: None,
                board: None,
                back: Some(bad.into()),
            });
            assert_eq!(response.headers().get(header::LOCATION).unwrap(), "/");
        }
        assert_eq!(safe_back(None), "/");

        for good in [
            "/",
            "/storage",
            "/p/proj/exp?sort=loss&dir=down",
            "/compare?r=a&r=b",
            "/p/my%20proj#files",
        ] {
            assert_eq!(safe_back(Some(good)), good, "expected accept for {good:?}");
        }
    }

    #[test]
    fn page_emits_skin_font_attrs_theme_color_and_look_menu() {
        let render = |skin: Skin, font: Font, board: BoardView, here: &str| {
            let frame = crate::view::Frame {
                title: "Test".into(),
                path: Vec::new(),
                live: (0, 0),
                refresh: false,
                hover: false,
                skin,
                font,
                board,
                here: here.into(),
            };
            crate::view::page(&frame, maud::html! { main {} }).into_string()
        };

        let classic = render(
            Skin::Classic,
            Font::Classic,
            BoardView::Cards,
            "/p/proj/exp?sort=loss",
        );
        assert!(classic.contains(r#"<html lang="en" data-skin="classic" data-font="classic">"#));
        assert!(classic.contains(
            r##"<meta name="theme-color" content="#f9fbfe" media="(prefers-color-scheme: light)">"##
        ));
        assert!(classic.contains(
            r##"<meta name="theme-color" content="#12436f" media="(prefers-color-scheme: dark)">"##
        ));
        assert!(classic.contains(r#"<details class="menu icon">"#));
        assert!(classic.contains(r#"stroke-width="2""#));
        assert!(
            classic.contains(r#"href="/skin?skin=dark&amp;back=%2Fp%2Fproj%2Fexp%3Fsort%3Dloss""#)
        );
        assert!(
            classic.contains(r#"href="/skin?font=plex&amp;back=%2Fp%2Fproj%2Fexp%3Fsort%3Dloss""#)
        );
        assert!(classic
            .contains(r#"href="/skin?board=cards&amp;back=%2Fp%2Fproj%2Fexp%3Fsort%3Dloss""#));
        assert!(
            classic.contains(r#"href="/skin?board=list&amp;back=%2Fp%2Fproj%2Fexp%3Fsort%3Dloss""#)
        );

        let light = render(Skin::Light, Font::Inter, BoardView::List, "/");
        assert!(light.contains(r#"<html lang="en" data-skin="light" data-font="inter">"#));
        assert!(light.contains(r##"<meta name="theme-color" content="#f5f5f5">"##));
        assert!(!light.contains("prefers-color-scheme"));
        assert!(light.contains(
            r#"<a class="tog on" href="/skin?board=list&amp;back=%2F" aria-current="true">"#
        ));

        let dark = render(Skin::Dark, Font::Roboto, BoardView::Cards, "/storage");
        assert!(dark.contains(r#"<html lang="en" data-skin="dark" data-font="roboto">"#));
        assert!(dark.contains(r##"<meta name="theme-color" content="#161616">"##));
        assert!(!dark.contains("prefers-color-scheme"));
    }
}
