//! Proxy-aware WebSocket upgrade with the shared credential HTTP client.

use anyhow::{bail, Result};
use reqwest::header::{
    CONNECTION, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE,
};
use tokio_tungstenite::tungstenite::{
    handshake::{client::generate_key, derive_accept_key},
    protocol::{Role, WebSocketConfig},
};
use tokio_tungstenite::WebSocketStream;

pub(crate) type Socket = WebSocketStream<reqwest::Upgraded>;
pub(crate) async fn upgrade(request: reqwest::RequestBuilder, name: &str) -> Result<Socket> {
    let nonce = generate_key();
    let response = request
        .version(reqwest::Version::HTTP_11)
        .header(CONNECTION, "Upgrade")
        .header(UPGRADE, "websocket")
        .header(SEC_WEBSOCKET_VERSION, "13")
        .header(SEC_WEBSOCKET_KEY, &nonce)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("{name} connection failed"))?;
    if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        bail!(
            "{name} handshake failed (HTTP {})",
            response.status().as_u16()
        );
    }
    let expected = derive_accept_key(nonce.as_bytes());
    let headers = response.headers();
    let upgraded = headers
        .get(UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let accepted = headers
        .get(SEC_WEBSOCKET_ACCEPT)
        .and_then(|value| value.to_str().ok())
        == Some(expected.as_str());
    let connection = headers
        .get(CONNECTION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
        });
    if !upgraded || !accepted || !connection {
        bail!("invalid {name} WebSocket handshake");
    }
    let stream = response
        .upgrade()
        .await
        .map_err(|_| anyhow::anyhow!("{name} upgrade failed"))?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(4 * 1024 * 1024))
        .max_frame_size(Some(4 * 1024 * 1024));
    Ok(WebSocketStream::from_raw_socket(stream, Role::Client, Some(config)).await)
}
