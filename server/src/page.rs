//! Pages: markdown a person or an agent wrote, turned into HTML that cannot do anything.
//! Raw HTML comes out as text. Links go to web addresses or stay inside alsoran. Images are
//! files of the same project or experiment, named by file name.

use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag, TagEnd};

/// `files`: the address the page's own files are served under, ending in a slash.
pub fn render(markdown: &str, files: &str) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut dropped = 0; // links and images left out, so their closing tags are left out too
    let events = Parser::new_ext(markdown, options).filter_map(|event| match event {
        Event::Html(text) | Event::InlineHtml(text) => Some(Event::Text(text)),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => {
            if safe_link(&dest_url) {
                Some(Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    id,
                }))
            } else {
                dropped += 1;
                None
            }
        }
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => {
            if dest_url.contains(':') || dest_url.starts_with('/') {
                dropped += 1; // not one of the page's own files: its words stay, the picture does not
                return None;
            }
            let dest_url = CowStr::from(format!("{files}{}", encode(&dest_url)));
            Some(Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }))
        }
        Event::End(TagEnd::Link | TagEnd::Image) if dropped > 0 => {
            dropped -= 1;
            None
        }
        other => Some(other),
    });
    let mut out = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut out, events);
    // Raw HTML was turned into text above, so every tag here is one the renderer wrote.
    out.replace("<img ", "<img loading=\"lazy\" ")
        .replace("<a href=\"http", "<a rel=\"noreferrer\" href=\"http")
}

/// Web addresses, mail, and addresses inside alsoran. Nothing that runs.
fn safe_link(dest: &str) -> bool {
    let lower = dest.trim_start().to_ascii_lowercase();
    match lower.split_once(':') {
        Some((scheme, _))
            if scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) =>
        {
            matches!(scheme, "http" | "https" | "mailto")
        }
        _ => true,
    }
}

/// Percent-encodes a file name for an address. Slashes stay: a name may hold folders.
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_html_comes_out_as_text() {
        let html = render(
            "Hello <script>alert(1)</script> <b>there</b>\n\n<iframe src=x></iframe>",
            "/f/",
        );
        assert!(!html.contains("<script") && !html.contains("<iframe") && !html.contains("<b>"));
        assert!(
            html.contains("&lt;script&gt;alert(1)&lt;/script&gt;") && html.contains("&lt;iframe")
        );
    }

    #[test]
    fn links_cannot_run_anything() {
        let html = render("[a](javascript:alert(1)) [b](JaVaScRiPt:x) [c](data:text/html,x) [d](https://example.com) [e](/p/brain) [f](other-page)", "/f/");
        assert!(!html.to_lowercase().contains("javascript:") && !html.contains("data:"));
        assert!(html.contains(">a<") || html.contains("a "), "{html}");
        assert!(html.contains("<a rel=\"noreferrer\" href=\"https://example.com\">d</a>"));
        assert!(
            html.contains("<a href=\"/p/brain\">e</a>")
                && html.contains("<a href=\"other-page\">f</a>")
        );
    }

    #[test]
    fn images_are_the_pages_own_files() {
        // A file name with a space goes in angle brackets: that is markdown's own rule.
        let html = render("![By task](<by task.png>) ![loss](loss.svg) ![far](https://example.com/x.png) ![root](/etc/x.png)", "/files/p/brain/sweep/");
        assert!(
            html.contains(
                "<img loading=\"lazy\" src=\"/files/p/brain/sweep/by%20task.png\" alt=\"By task\""
            ),
            "{html}"
        );
        assert!(html.contains("src=\"/files/p/brain/sweep/loss.svg\""));
        assert!(!html.contains("example.com") && !html.contains("/etc/x.png"));
        assert_eq!(html.matches("<img").count(), 2);
    }

    #[test]
    fn the_allowed_kinds_all_render() {
        let html = render("# Title\n\n**bold** *it* `code`\n\n- [x] done\n- [ ] open\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```\nfn x() {}\n```", "/f/");
        for part in [
            "<h1>Title</h1>",
            "<strong>bold</strong>",
            "<em>it</em>",
            "<code>code</code>",
            "type=\"checkbox\"",
            "<table>",
            "<pre><code>",
        ] {
            assert!(html.contains(part), "missing {part} in {html}");
        }
    }
}
