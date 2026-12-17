use js_sys::Date;
use wasm_bindgen::JsValue;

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
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}
