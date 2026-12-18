use anyhow::Result;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::{get, post},
    Json, Router,
};
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use openmao_orchestration::hub::OrchestrationHub;
use openmao_protocol::model::NodeKind;
use openmao_protocol::paths::companion_dir;
use qrcodegen::{QrCode, QrCodeEcc};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct CompanionState {
    pub hub: Arc<OrchestrationHub>,
    pub pairing_token: String,
    pub public_key_b64: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalAgentAvailability {
    pub name: String,
    pub binary: String,
    pub installed: bool,
    pub path: Option<String>,
    pub config_present: bool,
}

pub fn inspect_local_agent_installs() -> Vec<LocalAgentAvailability> {
    let home = dirs::home_dir().unwrap_or_default();
    let specs = [
        ("Claude Code", "claude", home.join(".claude.json")),
        ("Codex", "codex", home.join(".codex/config.toml")),
        ("OpenCode", "opencode", home.join(".config/opencode")),
        ("Antigravity", "agy", home.join(".gemini")),
        ("Kimi Code", "kimi", home.join(".kimi-code")),
        ("Grok", "grok", home.join(".grok")),
        ("Gemini CLI", "gemini", home.join(".gemini")),
        ("Aider", "aider", home.join(".aider.conf.yml")),
    ];
    specs
        .into_iter()
        .map(|(label, bin, cfg_path)| {
            let found = which::which(bin).ok();
            LocalAgentAvailability {
                name: label.to_string(),
                binary: bin.to_string(),
                installed: found.is_some(),
                path: found.map(|p| p.display().to_string()),
                config_present: cfg_path.exists(),
            }
        })
        .collect()
}

impl CompanionState {
    pub fn load_or_generate(hub: Arc<OrchestrationHub>, port: u16) -> Result<Arc<Self>> {
        std::fs::create_dir_all(companion_dir())?;
        let key_path = companion_dir().join("device.ed25519");
        let signing_key = if let Ok(bytes) = std::fs::read(&key_path) {
            if bytes.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                SigningKey::from_bytes(&arr)
            } else {
                SigningKey::generate(&mut OsRng)
            }
        } else {
            let sk = SigningKey::generate(&mut OsRng);
            let _ = std::fs::write(&key_path, sk.to_bytes());
            sk
        };

        let pub_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(signing_key.verifying_key().to_bytes());
        let sig = signing_key.sign(b"openmao-companion-pairing-v1");
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(&sig.to_bytes()[..18]);

        Ok(Arc::new(Self {
            hub,
            pairing_token: token,
            public_key_b64: pub_b64,
            port,
        }))
    }

    pub fn pairing_url(&self) -> String {
        let host = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
        format!(
            "http://{}:{}/?token={}",
            host, self.port, self.pairing_token
        )
    }

    /// Generates an RGBA pixel buffer `(width, height, rgba_bytes)` of the pairing QR code
    /// for direct upload into the Metal GPU texture atlas!
    pub fn qr_rgba(&self, scale: u32) -> Option<(usize, usize, Vec<u8>)> {
        let qr = QrCode::encode_text(&self.pairing_url(), QrCodeEcc::Medium).ok()?;
        let border = 3i32;
        let size = qr.size();
        let dim = ((size + border * 2) as u32) * scale;
        let mut rgba = vec![255u8; (dim * dim * 4) as usize];
        for y in 0..dim {
            for x in 0..dim {
                let qx = (x / scale) as i32 - border;
                let qy = (y / scale) as i32 - border;
                let dark = qr.get_module(qx, qy);
                let idx = ((y * dim + x) * 4) as usize;
                if dark {
                    rgba[idx] = 18;
                    rgba[idx + 1] = 20;
                    rgba[idx + 2] = 25;
                    rgba[idx + 3] = 255;
                }
            }
        }
        Some((dim as usize, dim as usize, rgba))
    }
}

fn detect_lan_ip() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    Some(sock.local_addr().ok()?.ip().to_string())
}

pub async fn start_companion_server(state: Arc<CompanionState>) -> Result<()> {
    let app = Router::new()
        .route("/", get(companion_index_html))
        .route("/api/state", get(api_state))
        .route("/api/prompt", post(api_send_prompt))
        .route("/api/answer", post(api_answer_ask))
        .with_state(state.clone());

    let addr = format!("0.0.0.0:{}", state.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(())
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

fn check_token(state: &CompanionState, q: &TokenQuery) -> bool {
    q.token.as_deref() == Some(state.pairing_token.as_str())
}

async fn companion_index_html(
    State(state): State<Arc<CompanionState>>,
    Query(q): Query<TokenQuery>,
) -> impl IntoResponse {
    if !check_token(&state, &q) {
        return (
            StatusCode::UNAUTHORIZED,
            Html("<h3>OpenMAO Companion: scan the pairing QR code inside OpenMAO Settings &gt; Companion.</h3>".to_string()),
        );
    }
    (StatusCode::OK, Html(COMPANION_HTML.to_string()))
}

async fn api_state(
    State(state): State<Arc<CompanionState>>,
    Query(q): Query<TokenQuery>,
) -> impl IntoResponse {
    if !check_token(&state, &q) {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({"error": "unauthorized"})));
    }
    let nav = state.hub.state.read().unwrap();
    let mut terminals = Vec::new();
    let mut pending_asks = Vec::new();
    let mut workstreams = Vec::new();

    if let Some(ws) = nav
        .workspaces
        .iter()
        .find(|w| w.id == nav.active_workspace_id)
    {
        if let Some(cv) = ws.canvases.iter().find(|c| c.id == nav.active_canvas_id) {
            pending_asks = cv.pending_asks.clone();
            workstreams = cv.workstreams.clone();
            if let Some(ly) = cv.layers.iter().find(|l| l.name == nav.active_layer_name) {
                for n in &ly.nodes {
                    if let NodeKind::Terminal(ref t) = n.kind {
                        let screen = state
                            .hub
                            .driver()
                            .read_screen(&n.id)
                            .unwrap_or_default();
                        terminals.push(serde_json::json!({
                            "id": n.id,
                            "title": n.title,
                            "preset": t.preset.label(),
                            "role": t.role,
                            "orchestrator": t.orchestrator,
                            "lifecycle": t.lifecycle,
                            "turn_state": t.turn_state,
                            "chat_mode": t.chat_mode,
                            "active_thread": t.active_thread.as_str(),
                            "screen": screen,
                        }));
                    }
                }
            }
        }
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "version": openmao_protocol::VERSION,
            "public_key": state.public_key_b64,
            "terminals": terminals,
            "pending_asks": pending_asks,
            "workstreams": workstreams,
        })),
    )
}

#[derive(Deserialize)]
struct PromptReq {
    node_id: String,
    message: String,
}

async fn api_send_prompt(
    State(state): State<Arc<CompanionState>>,
    Query(q): Query<TokenQuery>,
    Json(body): Json<PromptReq>,
) -> impl IntoResponse {
    if !check_token(&state, &q) {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({"ok": false})));
    }
    match state
        .hub
        .send_person_message_to_terminal(&body.node_id, &body.message, None)
    {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({"ok": true}))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": e.to_string()})),
        ),
    }
}

#[derive(Deserialize)]
struct AnswerReq {
    ask_id: String,
    answer: Option<String>,
    dismissed: bool,
}

async fn api_answer_ask(
    State(state): State<Arc<CompanionState>>,
    Query(q): Query<TokenQuery>,
    Json(body): Json<AnswerReq>,
) -> impl IntoResponse {
    if !check_token(&state, &q) {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({"ok": false})));
    }
    match state
        .hub
        .answer_pending_ask_from_person(&body.ask_id, body.answer, body.dismissed)
    {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({"ok": true}))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": e.to_string()})),
        ),
    }
}

const COMPANION_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1"/>
<title>OpenMAO Companion</title>
<style>
  body { background:#0d0e11; color:#f3f4f6; font-family:-apple-system,BlinkMacSystemFont,sans-serif; margin:0; padding:16px; }
  h1 { font-size:18px; margin:0 0 12px; display:flex; align-items:center; gap:8px; }
  .badge { font-size:11px; background:#23262f; padding:3px 8px; border-radius:99px; color:#a8adb8; }
  .card { background:#18191e; border:1px solid rgba(255,255,255,0.09); border-radius:12px; padding:12px; margin-bottom:12px; }
  pre { background:#0b0c0f; padding:10px; border-radius:8px; overflow-x:auto; font-size:11px; max-height:180px; color:#d1d5db; }
  input, button { border-radius:10px; border:1px solid rgba(255,255,255,0.14); padding:8px 12px; font-size:13px; }
  input { background:#101115; color:#fff; flex:1; }
  button { background:#fff; color:#141414; font-weight:600; cursor:pointer; }
  .row { display:flex; gap:8px; margin-top:8px; flex-wrap:wrap; }
</style>
</head>
<body>
  <h1>OpenMAO Companion <span class="badge" id="ver">connected</span></h1>
  <div id="asks"></div>
  <div id="terms"></div>
<script>
const token = new URLSearchParams(location.search).get('token');
async function refresh() {
  const r = await fetch(`/api/state?token=${encodeURIComponent(token)}`);
  if (!r.ok) return;
  const d = await r.json();
  document.getElementById('ver').textContent = 'v' + d.version;
  const asksEl = document.getElementById('asks');
  asksEl.innerHTML = '';
  for (const a of (d.pending_asks || []).filter(x => x.state && x.state.kind === 'open')) {
    const div = document.createElement('div');
    div.className = 'card';
    div.innerHTML = `<strong>${a.id} · ${a.agent_name} asks you</strong><p>${a.question}</p><div class="row" id="opts-${a.id}"></div>`;
    asksEl.appendChild(div);
    const row = div.querySelector(`#opts-${a.id}`);
    for (const opt of (a.options || [])) {
      const b = document.createElement('button');
      b.textContent = opt;
      b.onclick = () => answer(a.id, opt, false);
      row.appendChild(b);
    }
    const inp = document.createElement('input');
    inp.placeholder = 'Reply in words...';
    const send = document.createElement('button');
    send.textContent = 'Answer';
    send.onclick = () => answer(a.id, inp.value, false);
    row.appendChild(inp);
    row.appendChild(send);
  }
  const termsEl = document.getElementById('terms');
  termsEl.innerHTML = '';
  for (const t of (d.terminals || [])) {
    const div = document.createElement('div');
    div.className = 'card';
    div.innerHTML = `<div><strong>${t.title}</strong> <span class="badge">${t.preset}</span></div><pre></pre><div class="row"><input placeholder="Send prompt to ${t.title}..."/><button>Send</button></div>`;
    div.querySelector('pre').textContent = (t.screen || '(empty)').slice(-1500);
    const inp = div.querySelector('input');
    div.querySelector('button').onclick = async () => {
      if (!inp.value.trim()) return;
      await fetch(`/api/prompt?token=${encodeURIComponent(token)}`, {
        method:'POST', headers:{'Content-Type':'application/json'},
        body: JSON.stringify({node_id: t.id, message: inp.value})
      });
      inp.value = '';
      setTimeout(refresh, 300);
    };
    termsEl.appendChild(div);
  }
}
async function answer(ask_id, ans, dismissed) {
  await fetch(`/api/answer?token=${encodeURIComponent(token)}`, {
    method:'POST', headers:{'Content-Type':'application/json'},
    body: JSON.stringify({ask_id, answer: ans, dismissed})
  });
  refresh();
}
refresh();
setInterval(refresh, 2500);
</script>
</body>
</html>"#;

pub type UnusedMap = BTreeMap<String, String>;
