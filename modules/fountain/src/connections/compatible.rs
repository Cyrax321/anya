use std::time::Duration;

use anyhow::{Context, Result, ensure};
use plate::ByokConfig;
use reqwest::{Method, RequestBuilder, Url};
use serde_json::Value;

use crate::ModelInfo;

pub fn compatible_base(raw: &str) -> Result<Url> {
    let raw = if raw.trim().is_empty() {
        "https://api.openai.com/v1"
    } else {
        raw.trim()
    };
    let mut url = Url::parse(raw).context("Enter a valid server URL")?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Use the server URL only; put credentials in the API key field"
    );
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && is_loopback(&url)),
        "Use HTTPS, or HTTP for a server on this Mac"
    );
    let path = url.path().trim_end_matches('/');
    let path = path
        .strip_suffix("/chat/completions")
        .or_else(|| path.strip_suffix("/models"))
        .unwrap_or(path);
    let path = if path.is_empty() || path == "/api" {
        "/v1"
    } else {
        path
    };
    let path = path.to_owned();
    url.set_path(&path);
    Ok(url)
}

pub fn is_loopback(url: &Url) -> bool {
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_start_matches('[')
        .trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

pub(crate) fn request(
    http: &reqwest::Client,
    cfg: &ByokConfig,
    method: Method,
    path: &str,
) -> Result<RequestBuilder> {
    let base = compatible_base(&cfg.openai_base_url)?;
    let key = cfg.openai_api_key.trim();
    ensure!(
        !key.is_empty() || is_loopback(&base),
        "Enter an API key for this remote provider"
    );
    let mut request = http.request(
        method,
        format!("{}/{}", base.as_str().trim_end_matches('/'), path),
    );
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    Ok(request)
}

pub async fn response_ok(response: reqwest::Response) -> Result<reqwest::Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.get("error"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.chars().take(220).collect());
