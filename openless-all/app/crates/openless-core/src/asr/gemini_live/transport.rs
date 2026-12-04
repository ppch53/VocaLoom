//! Gemini Live endpoint and authentication.

use anyhow::{bail, Result};
use reqwest::header::HeaderValue;

pub(super) use crate::asr::websocket::Socket;
const LIVE_PATH: &str =
    "ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

/// Accept the existing Gemini API root or an explicit Live URL, preserving gateway prefixes.
pub(crate) fn endpoint(base: &str) -> Result<url::Url> {
    let base = if base.trim().is_empty() {
        crate::asr::gemini::DEFAULT_ENDPOINT
    } else {
        base.trim()
    };
    let mut url =
        url::Url::parse(base).map_err(|_| anyhow::anyhow!("invalid Gemini Live endpoint"))?;
    let scheme = match url.scheme() {
        "https" | "wss" => "https",
        "http" | "ws" => "http",
        _ => bail!("Gemini Live endpoint must use HTTP(S) or WS(S)"),
    };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("invalid Gemini Live endpoint"))?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("Gemini Live endpoint must not contain credentials");
    }
    url.set_fragment(None);
    crate::endpoint_security::validate_http_endpoint(url.as_str())
        .map_err(|_| anyhow::anyhow!("invalid Gemini Live endpoint"))?;
    let path = url.path().trim_end_matches('/');
    if !path.ends_with(".BidiGenerateContent") {
        let root = path.strip_suffix("/interactions").unwrap_or(path);
        let root = root
            .strip_suffix("/v1beta")
            .or_else(|| root.strip_suffix("/v1alpha"))
            .unwrap_or(root);
        url.set_path(&format!("{root}/{LIVE_PATH}"));
    }
    let query = url
        .query_pairs()
        .filter(|(name, _)| name != "key" && name != "access_token")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    url.set_query(None);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Ok(url)
}

/// Preserve proxy settings, loopback bypass, TLS, and the no-redirect credential policy.
pub(super) async fn connect(config: &super::GeminiLiveConfig) -> Result<Socket> {
    let url = endpoint(&config.base_url)?;
    let mut auth = HeaderValue::from_str(config.api_key.trim())
        .map_err(|_| anyhow::anyhow!("invalid Gemini API key"))?;
    auth.set_sensitive(true);
    let mut request = crate::net::credential_http_for_url(url.as_str()).get(url);
    for (name, value) in &config.extra_headers {
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "x-goog-api-key"
                | "connection"
                | "upgrade"
                | "host"
                | "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-protocol"
                | "sec-websocket-extensions"
        ) {
            request = request.header(name, value);
        }
    }
    crate::asr::websocket::upgrade(request.header("x-goog-api-key", auth), "Gemini Live").await
}
