//! Markdown to HTML for chat bubbles. Raw HTML in the source is shown as text, and only
//! http(s)/mailto/anchor links survive, so agent output can never inject markup or scripts.

use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag};

fn safe_url(url: CowStr<'_>) -> CowStr<'_> {
    let ok = ["http://", "https://", "mailto:", "#"].iter().any(|p| url.starts_with(p));
    if ok {
        url
    } else {
        CowStr::from("#")
    }
}

pub fn render(src: &str) -> String {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events = Parser::new_ext(src, opts).map(|e| match e {
        Event::Html(t) | Event::InlineHtml(t) => Event::Text(t),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: safe_url(dest_url),
            title,
            id,
        }),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Image {
            link_type,
            dest_url: safe_url(dest_url),
            title,
            id,
        }),
        other => other,
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}
