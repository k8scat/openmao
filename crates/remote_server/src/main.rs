use anyhow::{Context, Result};
use base64::Engine;
use clap::Parser;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use openmao_orchestration::driver::{RuntimeDriver, SpawnTerminalSpec};
use openmao_orchestration::hub::OrchestrationHub;
use openmao_orchestration::server::start_unix_bridge_server;
use openmao_protocol::model::CanvasNode;
use openmao_protocol::rpc::{BridgeEnvelope, BridgeResponse};
use openmao_pty::PtyManager;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// Headless OpenMAO Remote Server (`mao-server`) — runs on remote Linux/macOS hosts over SSH stdio or TCP.
#[derive(Parser, Debug)]
#[command(name = "mao-server", version = openmao_protocol::VERSION)]
struct Args {
    /// Run JSON-RPC bridge frames over stdin/stdout (used by SSH transport)
    #[arg(long)]
    stdio: bool,

    /// Listen on a TCP address (e.g. `127.0.0.1:19421`)
    #[arg(long)]
    listen: Option<String>,

    /// Target workspace root directory on the remote host
    #[arg(long)]
    root: Option<PathBuf>,

    /// Generate a detached `.sig.json` signature file for a `mao-server` artifact
    #[arg(long)]
    sign_artifact: Option<PathBuf>,

    /// Verify a `mao-server` artifact against its `.sig.json` signature
    #[arg(long)]
    verify_artifact: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ServerSignatureFile {
    key_id: String,
    public_key: String,
    encoded_signature: String,
}

struct HeadlessPtyDriver {
    pty: Arc<PtyManager>,
}

impl RuntimeDriver for HeadlessPtyDriver {
    fn spawn_terminal(&self, spec: SpawnTerminalSpec) -> Result<()> {
        self.pty.spawn_session(
            &spec.node_id,
            &spec.node_title,
            &spec.workspace_name,
            &spec.canvas_name,
            &spec.layer_name,
            &spec.layer_path,
            spec.port_base,
            &spec.data,
            spec.role_prompt.as_deref(),
            32,
            110,
        )
    }
    fn stop_terminal(&self, node_id: &str) -> Result<()> {
        self.pty.stop_session(node_id)
    }
    fn paste_frame(&self, node_id: &str, text: &str) -> Result<()> {
        self.pty.paste_frame(node_id, text)
    }
    fn write_raw(&self, node_id: &str, bytes: &[u8]) -> Result<()> {
        self.pty.write_bytes(node_id, bytes)
    }
    fn read_screen(&self, node_id: &str) -> Result<String> {
        self.pty.read_plain_screen(node_id)
    }
    fn is_terminal_alive(&self, node_id: &str) -> bool {
        self.pty.is_alive(node_id)
    }
    fn list_devices(&self) -> Result<String> {
        Ok("Remote headless server has no local mobile simulators attached.".to_string())
    }
    fn list_available_apps(&self) -> Result<String> {
        Ok("Remote headless server hosts PTY and orchestration nodes.".to_string())
    }
    fn portal_op(
        &self,
        _verb: &str,
        _node: &mut CanvasNode,
        _args: &[String],
        _caller_name: &str,
        _caller_color: &str,
        _project_dir: &Path,
    ) -> Result<String> {
        anyhow::bail!("GUI portals are not hosted on headless mao-server")
    }
    fn notify_desktop(&self, _title: &str, _body: &str) {}
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    if let Some(ref art) = args.sign_artifact {
        return sign_binary(art);
    }
    if let Some(ref art) = args.verify_artifact {
        return verify_binary(art);
    }

    if let Some(ref root) = args.root {
        let _ = std::env::set_current_dir(root);
    }

    let hub = OrchestrationHub::load_or_create();
    let pty = PtyManager::new();
    hub.set_driver(Arc::new(HeadlessPtyDriver { pty }));
    start_unix_bridge_server(hub.clone()).await?;

    if args.stdio {
        let stdin = tokio::io::stdin();
        let mut stdout = tokio::io::stdout();
        let mut lines = BufReader::new(stdin).lines();
        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            let resp = match serde_json::from_str::<BridgeEnvelope>(&line) {
                Ok(env) => hub.handle_envelope(env).await,
                Err(e) => BridgeResponse::fail("ParseError", e.to_string()),
            };
            let mut out = serde_json::to_vec(&resp)?;
            out.push(b'\n');
            stdout.write_all(&out).await?;
            stdout.flush().await?;
        }
        return Ok(());
    }

    let bind_addr = args
        .listen
        .unwrap_or_else(|| "127.0.0.1:19421".to_string());
    let listener = TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("failed to bind {bind_addr}"))?;
    eprintln!(
        "mao-server {} listening on {bind_addr}",
        openmao_protocol::VERSION
    );

    loop {
        let (socket, _) = listener.accept().await?;
        let h = hub.clone();
        tokio::spawn(async move {
            let (r, mut w) = socket.into_split();
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let resp = match serde_json::from_str::<BridgeEnvelope>(&line) {
                    Ok(env) => h.handle_envelope(env).await,
                    Err(e) => BridgeResponse::fail("ParseError", e.to_string()),
                };
                if let Ok(mut out) = serde_json::to_vec(&resp) {
                    out.push(b'\n');
                    let _ = w.write_all(&out).await;
                }
            }
        });
    }
}

fn sign_binary(path: &Path) -> Result<()> {
    let bytes = std::fs::read(path)?;
    let digest = Sha256::digest(&bytes);
    // Deterministic local release key or generated key stored in ~/.openmao/release.ed25519
    let key_path = openmao_protocol::paths::openmao_home().join("release.ed25519");
    let sk = if let Ok(raw) = std::fs::read(&key_path) {
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&raw[..32]);
        SigningKey::from_bytes(&arr)
    } else {
        let seed = Sha256::digest(b"openmao-release-2026-local-signing-seed");
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&seed);
        SigningKey::from_bytes(&arr)
    };
    let sig = sk.sign(&digest);
    let sig_file = ServerSignatureFile {
        key_id: "openmao-release-2026".to_string(),
        public_key: base64::engine::general_purpose::STANDARD
            .encode(sk.verifying_key().to_bytes()),
        encoded_signature: base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()),
    };
    let out_path = PathBuf::from(format!("{}.sig.json", path.display()));
    std::fs::write(&out_path, serde_json::to_string_pretty(&sig_file)?)?;
    println!("Signed {} -> {}", path.display(), out_path.display());
    Ok(())
}

fn verify_binary(path: &Path) -> Result<()> {
    let bytes = std::fs::read(path)?;
    let digest = Sha256::digest(&bytes);
    let sig_path = PathBuf::from(format!("{}.sig.json", path.display()));
    let sig_file: ServerSignatureFile =
        serde_json::from_str(&std::fs::read_to_string(&sig_path)?)?;
    let pk_bytes = base64::engine::general_purpose::STANDARD.decode(&sig_file.public_key)?;
    let sig_bytes =
        base64::engine::general_purpose::STANDARD.decode(&sig_file.encoded_signature)?;
    let vk = VerifyingKey::from_bytes(pk_bytes.as_slice().try_into()?)?;
    let sig = Signature::from_bytes(sig_bytes.as_slice().try_into()?);
    vk.verify(&digest, &sig)
        .context("mao-server release signature did not verify")?;
    println!(
        "Verified {} (key_id={})",
        path.display(),
        sig_file.key_id
    );
    Ok(())
}
