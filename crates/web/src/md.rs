//! Markdown to HTML for chat bubbles. Raw HTML in the source is shown as text, and only
//! http(s)/mailto/anchor links survive, so agent output can never inject markup or scripts.

use pulldown_cmark::{html, CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd};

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
    // Fenced code blocks are highlighted (every character escaped); everything else is plain markdown.
    let mut lang: Option<String> = None;
    let mut code = String::new();
    let events = events.filter_map(|e| match e {
        Event::Start(Tag::CodeBlock(kind)) => {
            lang = Some(match kind {
                CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(),
                CodeBlockKind::Indented => String::new(),
            });
            code.clear();
            None
        }
        Event::End(TagEnd::CodeBlock) => {
            let l = lang.take().unwrap_or_default();
            let cls: String = l.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
            let h = crate::highlight::highlight(&code, &l);
            Some(Event::Html(CowStr::from(format!(
                "<pre class=\"hl\"><code class=\"language-{cls}\">{h}</code></pre>\n"
            ))))
        }
        Event::Text(t) if lang.is_some() => {
            code.push_str(&t);
            None
        }
        other => Some(other),
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}
