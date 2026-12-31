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
    anyhow::bail!("Model server returned HTTP {}: {}", status.as_u16(), detail);
}

pub async fn compatible_models(cfg: &ByokConfig) -> Result<Vec<ModelInfo>> {
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .build()?;
    let response = request(&http,cfg,Method::GET,"models")?.send().await.context("Cannot reach the model server. Start Ollama or enable your local server, then refresh.")?;
    let data: Value = response_ok(response).await?.json().await?;
    let mut models: Vec<ModelInfo> = data
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .map(|id| ModelInfo {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            supported_efforts: Vec::new(),
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalizes_local_servers_and_rejects_misleading_hosts() {
        for value in [
            "http://127.0.0.1:11434",
            "http://localhost:11434/api",
            "http://127.0.0.1:11434/v1/chat/completions",
        ] {
            assert!(compatible_base(value).unwrap().as_str().ends_with("/v1"));
        }
        assert!(is_loopback(&compatible_base("http://[::1]:1234").unwrap()));
        assert!(compatible_base("http://localhost.evil.example:11434").is_err());
        assert!(compatible_base("https://key@example.com/v1").is_err());
        let http = reqwest::Client::new();
        let local = ByokConfig {
            openai_base_url: "http://127.0.0.1:11434".into(),
            ..Default::default()
        };
        assert!(
            request(&http, &local, Method::GET, "models")
                .unwrap()
                .build()
                .unwrap()
                .headers()
                .get("authorization")
                .is_none()
        );
        assert!(request(&http, &ByokConfig::default(), Method::GET, "models").is_err());
    }
}

/// Offline mode pins the bundled integration's local alias and never falls back.
pub fn validate_offline(cfg: &ByokConfig, model: &str) -> Result<()> {
    if cfg.local_only {
        let url = compatible_base(&cfg.openai_base_url)?;
        ensure!(
            is_loopback(&url) && url.port_or_known_default() == Some(11434),
            "Offline mode requires Ollama on this Mac"
        );
        ensure!(
            model == "anya-local",
            "Offline mode only permits the installed anya-local model"
        );
    }
    Ok(())
}

#[cfg(test)]
mod offline_tests {
    use super::*;
    #[test]
    fn offline_rejects_cloud_aliases_and_remote_endpoints() {
        let mut cfg = ByokConfig {
            local_only: true,
            openai_base_url: "http://127.0.0.1:11434/v1".into(),
            ..Default::default()
        };
        assert!(validate_offline(&cfg, "anya-local").is_ok());
        assert!(validate_offline(&cfg, "kimi-k2.5:cloud").is_err());
        cfg.openai_base_url = "https://api.openai.com/v1".into();
        assert!(validate_offline(&cfg, "anya-local").is_err());
    }
}
