use js_sys::Date;
use wasm_bindgen::JsValue;

/// A session counts as active if its transcript changed within this window.
pub const ACTIVE_MS: i64 = 5 * 60_000;

pub fn now_ms() -> i64 {
    Date::now() as i64
}

pub fn is_recent(ms: i64, within: i64) -> bool {
    now_ms() - ms < within
}

pub fn ago(ms: i64) -> String {
    let s = ((now_ms() - ms) / 1000).max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

pub fn clock(ms: Option<i64>) -> String {
    ms.map(|m| {
        Date::new(&JsValue::from_f64(m as f64))
            .to_locale_time_string("en-GB")
            .as_string()
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

pub fn compact(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1_000.0),
        1_000_000..=999_999_999 => format!("{:.1}M", n as f64 / 1_000_000.0),
        _ => format!("{:.2}B", n as f64 / 1_000_000_000.0),
    }
}

/// "Today", "Yesterday" or "Earlier", by local calendar day.
pub fn day_label(ms: i64) -> &'static str {
    let midnight = {
        let d = Date::new_0();
        d.set_hours(0);
        d.set_minutes(0);
        d.set_seconds(0);
        d.set_milliseconds(0);
        d.get_time() as i64
    };
    if ms >= midnight {
        "Today"
    } else if ms >= midnight - 86_400_000 {
        "Yesterday"
    } else {
        "Earlier"
    }
}
