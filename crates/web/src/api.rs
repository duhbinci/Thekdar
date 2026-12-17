use gloo_net::http::Request;
use serde::de::DeserializeOwned;
use serde::Serialize;

pub async fn get_json<T: DeserializeOwned>(url: &str) -> Option<T> {
    let resp = Request::get(url).send().await.ok()?;
    if !resp.ok() {
        return None;
    }
    resp.json().await.ok()
}

/// POST JSON; returns the HTTP status (0 when the request never reached the server).
pub async fn post_json<B: Serialize>(url: &str, body: &B) -> u16 {
    let Ok(req) = Request::post(url).json(body) else { return 0 };
    match req.send().await {
        Ok(resp) => resp.status(),
        Err(_) => 0,
    }
}
