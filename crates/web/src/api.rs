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

/// POST JSON; returns the status and the response body as text (an error message, usually).
pub async fn post_text<B: Serialize>(url: &str, body: &B) -> (u16, String) {
    let Ok(req) = Request::post(url).json(body) else {
        return (0, "Could not build the request".into());
    };
    match req.send().await {
        Ok(resp) => (resp.status(), resp.text().await.unwrap_or_default()),
        Err(e) => (0, e.to_string()),
    }
}

/// POST JSON and decode a JSON reply; the error carries the status and the server's message.
pub async fn post_for<B: Serialize, T: DeserializeOwned>(url: &str, body: &B) -> Result<T, (u16, String)> {
    let req = Request::post(url).json(body).map_err(|e| (0, e.to_string()))?;
    let resp = req.send().await.map_err(|e| (0, e.to_string()))?;
    let status = resp.status();
    if resp.ok() {
        resp.json::<T>().await.map_err(|e| (status, e.to_string()))
    } else {
        Err((status, resp.text().await.unwrap_or_default()))
    }
}
