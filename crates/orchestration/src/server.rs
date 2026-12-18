use crate::hub::OrchestrationHub;
use anyhow::{Context, Result};
use openmao_protocol::paths::{bridge_socket_path, ensure_runtime_dirs};
use openmao_protocol::rpc::{BridgeEnvelope, BridgeRequest, BridgeResponse};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

pub async fn start_unix_bridge_server(hub: Arc<OrchestrationHub>) -> Result<()> {
    ensure_runtime_dirs()?;
    let sock_path = bridge_socket_path();
    if sock_path.exists() {
        let _ = std::fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)
        .with_context(|| format!("failed to bind MAO bridge socket at {}", sock_path.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
    }

    let hub_tick = hub.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
        loop {
            interval.tick().await;
            hub_tick.tick_routines_and_timeouts();
        }
    });

    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let h = hub.clone();
                    tokio::spawn(async move {
                        let _ = handle_client(stream, h).await;
                    });
                }
                Err(_) => break,
            }
        }
    });
    Ok(())
}

async fn handle_client(stream: UnixStream, hub: Arc<OrchestrationHub>) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    if let Some(line) = lines.next_line().await? {
        let resp = match serde_json::from_str::<BridgeEnvelope>(&line) {
            Ok(env) => hub.handle_envelope(env).await,
            Err(e) => BridgeResponse::fail("ParseError", format!("invalid bridge request: {e}")),
        };
        let mut encoded = serde_json::to_vec(&resp)?;
        encoded.push(b'\n');
        writer.write_all(&encoded).await?;
        writer.flush().await?;
    }
    Ok(())
}

pub fn send_bridge_request_blocking(
    socket_override: Option<&Path>,
    request: BridgeRequest,
) -> Result<BridgeResponse> {
    use std::io::{BufRead, Write};
    use std::os::unix::net::UnixStream as StdUnixStream;

    let sock = socket_override
        .map(|p| p.to_path_buf())
        .unwrap_or_else(bridge_socket_path);
    let mut stream = StdUnixStream::connect(&sock).with_context(|| {
        format!(
            "the MAO bridge is not running (socket {} not reachable)",
            sock.display()
        )
    })?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(600)));

    let env = BridgeEnvelope {
        caller_peer_id: std::env::var("MAO_PEER_ID").ok(),
        caller_peer_token: std::env::var("MAO_PEER_TOKEN").ok(),
        request,
    };
    let mut payload = serde_json::to_vec(&env)?;
    payload.push(b'\n');
    stream.write_all(&payload)?;
    stream.flush()?;

    let mut reader = std::io::BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim().is_empty() {
        anyhow::bail!("Connection reset by peer");
    }
    let resp: BridgeResponse = serde_json::from_str(&line)?;
    Ok(resp)
}
