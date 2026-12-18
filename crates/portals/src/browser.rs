use anyhow::{bail, Context, Result};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use openmao_protocol::model::{BrowserPortalData, PortalSnapshotElement};
use openmao_protocol::paths::{openmao_home, screenshots_dir};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

struct BrowserInstance {
    port: u16,
    child: Child,
}

#[derive(Default)]
pub struct BrowserController {
    instances: Mutex<HashMap<String, BrowserInstance>>,
}

impl Drop for BrowserController {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.instances.lock() {
            for (_, mut inst) in guard.drain() {
                let _ = inst.child.kill();
                let _ = inst.child.wait();
            }
        }
    }
}

impl BrowserController {
    pub fn new() -> Self {
        Self::default()
    }

    fn find_chrome_binary() -> Option<PathBuf> {
        if let Ok(custom) = std::env::var("MAO_BROWSER_PATH") {
            let p = PathBuf::from(custom);
            if p.exists() {
                return Some(p);
            }
        }
        let candidates = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ];
        for c in candidates {
            let p = PathBuf::from(c);
            if p.exists() {
                return Some(p);
            }
        }
        for bin in ["google-chrome", "chromium", "chromium-browser"] {
            if let Ok(p) = which::which(bin) {
                return Some(p);
            }
        }
        None
    }

    fn ensure_instance(&self, node_id: &str, data: &BrowserPortalData) -> Result<u16> {
        let mut guard = self.instances.lock().unwrap();
        if let Some(inst) = guard.get_mut(node_id) {
            if inst.child.try_wait().ok().flatten().is_none() {
                return Ok(inst.port);
            }
            guard.remove(node_id);
        }

        let chrome = Self::find_chrome_binary().context(
            "no Chromium/Chrome browser found (set MAO_BROWSER_PATH or install Google Chrome)",
        )?;
        let port = TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let profile_dir = openmao_home().join("browser-profiles").join(node_id);
        std::fs::create_dir_all(&profile_dir)?;

        let url = if data.url.is_empty() {
            "about:blank"
        } else {
            data.url.as_str()
        };
        let child = Command::new(chrome)
            .arg("--headless=new")
            .arg(format!("--remote-debugging-port={port}"))
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .arg(format!(
                "--window-size={},{}",
                data.viewport_w.max(320),
                data.viewport_h.max(240)
            ))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-gpu-sandbox",
                "--password-store=basic",
                "--use-mock-keychain",
            ])
            .arg(url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to launch headless browser for portal")?;

        // Wait up to 4s for CDP endpoint to come up
        for _ in 0..40 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }

        guard.insert(node_id.to_string(), BrowserInstance { port, child });
        Ok(port)
    }

    fn cdp_call(port: u16, method: &str, params: Value) -> Result<Value> {
        let method_owned = method.to_string();
        std::thread::spawn(move || -> Result<Value> {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(async move {
                let list_url = format!("http://127.0.0.1:{port}/json");
                let mut targets: Vec<Value> = Vec::new();
                let mut last_err = None;
                for _ in 0..30 {
                    match reqwest::get(&list_url).await {
                        Ok(resp) => match resp.json::<Vec<Value>>().await {
                            Ok(v) if !v.is_empty() => {
                                targets = v;
                                break;
                            }
                            Ok(_) => {}
                            Err(e) => last_err = Some(anyhow::Error::from(e)),
                        },
                        Err(e) => last_err = Some(anyhow::Error::from(e)),
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                if targets.is_empty() {
                    if let Some(e) = last_err {
                        return Err(e.context("failed connecting to headless browser CDP endpoint"));
                    }
                    bail!("no CDP page target available on port {port}");
                }
                let ws_url = targets
                    .iter()
                    .find(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
                    .or_else(|| targets.first())
                    .and_then(|t| t.get("webSocketDebuggerUrl"))
                    .and_then(|v| v.as_str())
                    .context("no CDP page target available")?
                    .to_string();

                let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await?;
                let req = json!({
                    "id": 1,
                    "method": method_owned,
                    "params": params,
                });
                ws.send(tokio_tungstenite::tungstenite::Message::Text(
                    req.to_string().into(),
                ))
                .await?;

                while let Some(msg) = ws.next().await {
                    let msg = msg?;
                    if msg.is_text() {
                        let v: Value = serde_json::from_str(msg.to_text()?)?;
                        if v.get("id").and_then(|i| i.as_i64()) == Some(1) {
                            if let Some(err) = v.get("error") {
                                bail!("CDP error: {err}");
                            }
                            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                        }
                    }
                }
                bail!("CDP WebSocket closed before response")
            })
        })
        .join()
        .map_err(|_| anyhow::anyhow!("CDP worker thread panicked"))?
    }

    fn eval_js(port: u16, expr: &str) -> Result<Value> {
        let res = Self::cdp_call(
            port,
            "Runtime.evaluate",
            json!({
                "expression": expr,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )?;
        if let Some(exc) = res.get("exceptionDetails") {
            bail!("JS evaluation error: {exc}");
        }
        Ok(res
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    pub fn execute(
        &self,
        node_id: &str,
        data: &mut BrowserPortalData,
        verb: &str,
        args: &[String],
    ) -> Result<String> {
        // Reject mobile-only / desktop-only verbs cleanly
        if matches!(
            verb,
            "adb" | "boot" | "shutdown" | "swipe" | "button" | "launch" | "terminate" | "rotate" | "relaunch"
        ) {
            bail!("{verb} is not available on a browser portal");
        }

        let port = self.ensure_instance(node_id, data)?;

        match verb {
            "navigate" | "edit" => {
                let raw_url = if verb == "edit" {
                    args.iter()
                        .skip_while(|a| *a != "--url")
                        .nth(1)
                        .cloned()
                        .unwrap_or_else(|| args.first().cloned().unwrap_or_default())
                } else {
                    args.first().cloned().unwrap_or_default()
                };
                if raw_url.trim().is_empty() {
                    bail!("Usage: mao portal navigate <portal> <url>");
                }
                if raw_url.trim().to_ascii_lowercase().starts_with("file://") {
                    bail!("The browser does not open local files (file:// is not allowed).");
                }
                Self::cdp_call(port, "Page.navigate", json!({ "url": raw_url }))?;
                std::thread::sleep(std::time::Duration::from_millis(350));
                data.url = Self::eval_js(port, "location.href")?
                    .as_str()
                    .unwrap_or(&raw_url)
                    .to_string();
                data.title = Self::eval_js(port, "document.title")?
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let _ = self.capture_png(port, node_id, data, None);
                Ok(format!("url: {}\ntitle: {}", data.url, data.title))
            }
            "info" => {
                if let Ok(u) = Self::eval_js(port, "location.href") {
                    if let Some(s) = u.as_str() {
                        data.url = s.to_string();
                    }
                }
                if let Ok(t) = Self::eval_js(port, "document.title") {
                    if let Some(s) = t.as_str() {
                        data.title = s.to_string();
                    }
                }
                Ok(format!(
                    "url: {}\ntitle: {}\nviewport: {}x{}",
                    data.url, data.title, data.viewport_w, data.viewport_h
                ))
            }
            "screenshot" => {
                let out_opt = args.first().map(PathBuf::from);
                let path = self.capture_png(port, node_id, data, out_opt)?;
                Ok(path.display().to_string())
            }
            "snapshot" => self.take_snapshot(port, node_id, data),
            "click" | "hover" | "focus" | "check" | "uncheck" | "scrollintoview" => {
                let sel = args
                    .first()
                    .context("selector (@eN, CSS selector, or x,y) required")?;
                let out = self.act_on_selector(port, data, verb, sel, None)?;
                let _ = self.capture_png(port, node_id, data, None);
                Ok(out)
            }
            "fill" => {
                if args.len() < 2 {
                    bail!("Usage: mao portal fill <portal> <selector> <value>");
                }
                let out = self.act_on_selector(port, data, "fill", &args[0], Some(&args[1]))?;
                let _ = self.capture_png(port, node_id, data, None);
                Ok(out)
            }
            "type" => {
                let (sel, text) = if args.len() >= 2 {
                    (Some(args[0].as_str()), args[1].as_str())
                } else if args.len() == 1 {
                    (None, args[0].as_str())
                } else {
                    bail!("Usage: mao portal type <portal> [selector] <text>");
                };
                if let Some(s) = sel {
                    let _ = self.act_on_selector(port, data, "focus", s, None);
                }
                Self::cdp_call(port, "Input.insertText", json!({ "text": text }))?;
                let _ = self.capture_png(port, node_id, data, None);
                Ok("ok".to_string())
            }
            "clear" | "selectall" => {
                if let Some(s) = args.first() {
                    let _ = self.act_on_selector(port, data, "focus", s, None)?;
                }
                let js = if verb == "clear" {
                    "(() => { const el = document.activeElement; if (el && 'value' in el) { el.value = ''; el.dispatchEvent(new Event('input',{bubbles:true})); return 'cleared'; } return 'no input focused'; })()"
                } else {
                    "(() => { const el = document.activeElement; if (el && el.select) { el.select(); return 'selected'; } document.execCommand('selectAll'); return 'selected'; })()"
                };
                let r = Self::eval_js(port, js)?;
                Ok(r.as_str().unwrap_or("ok").to_string())
            }
            "select" => {
                if args.len() < 2 {
                    bail!("Usage: mao portal select <portal> <selector> <option>");
                }
                let out = self.act_on_selector(port, data, "select", &args[0], Some(&args[1]))?;
                let _ = self.capture_png(port, node_id, data, None);
                Ok(out)
            }
            "key" => {
                let chord = args.first().context("key name required")?;
                let key_name = chord.split('+').next_back().unwrap_or(chord);
                Self::cdp_call(
                    port,
                    "Input.dispatchKeyEvent",
                    json!({ "type": "keyDown", "key": key_name }),
                )?;
                Self::cdp_call(
                    port,
                    "Input.dispatchKeyEvent",
                    json!({ "type": "keyUp", "key": key_name }),
                )?;
                let _ = self.capture_png(port, node_id, data, None);
                Ok("ok".to_string())
            }
            "scroll" => {
                let dir = args.first().map(|s| s.as_str()).unwrap_or("down");
                let px: i32 = args
                    .get(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(300);
                let (dx, dy) = match dir {
                    "up" => (0, -px),
                    "down" => (0, px),
                    "left" => (-px, 0),
                    "right" => (px, 0),
                    _ => bail!("scroll direction must be up, down, left or right"),
                };
                Self::eval_js(port, &format!("window.scrollBy({dx}, {dy}); 'ok'"))?;
                let _ = self.capture_png(port, node_id, data, None);
                Ok(format!("scrolled {dir} {px}px"))
            }
            "drag" => {
                if args.len() < 2 {
                    bail!("Usage: mao portal drag <portal> <from> <to>");
                }
                let (x1, y1) = self.resolve_point(data, &args[0])?;
                let (x2, y2) = self.resolve_point(data, &args[1])?;
                Self::cdp_call(
                    port,
                    "Input.dispatchMouseEvent",
                    json!({"type": "mousePressed", "x": x1, "y": y1, "button": "left", "clickCount": 1}),
                )?;
                for step in 1..=12 {
                    let t = (step as f32) / 12.0;
                    let mx = (x1 as f32) + ((x2 - x1) as f32) * t;
                    let my = (y1 as f32) + ((y2 - y1) as f32) * t;
                    Self::cdp_call(
                        port,
                        "Input.dispatchMouseEvent",
                        json!({"type": "mouseMoved", "x": mx, "y": my, "button": "left"}),
                    )?;
                }
                Self::cdp_call(
                    port,
                    "Input.dispatchMouseEvent",
                    json!({"type": "mouseReleased", "x": x2, "y": y2, "button": "left", "clickCount": 1}),
                )?;
                let _ = self.capture_png(port, node_id, data, None);
                Ok("ok".to_string())
            }
            "wait" => self.wait_condition(port, node_id, data, args),
            "text" => {
                let sel = args.first().context("selector required")?;
                self.act_on_selector(port, data, "text", sel, None)
            }
            "html" => {
                let v = Self::eval_js(port, "document.documentElement.outerHTML")?;
                Ok(v.as_str().unwrap_or("").to_string())
            }
            "evaluate" => {
                let expr = args.first().context("JavaScript expression required")?;
                let v = Self::eval_js(port, expr)?;
                Ok(if let Some(s) = v.as_str() {
                    s.to_string()
                } else {
                    serde_json::to_string_pretty(&v).unwrap_or_default()
                })
            }
            "logs-start" => {
                data.logs_capturing = true;
                Self::eval_js(
                    port,
                    "(() => { window.__maoLogs = []; ['log','warn','error','info'].forEach(k => { const orig = console[k]; console[k] = (...a) => { window.__maoLogs.push(`[${k}] ` + a.map(String).join(' ')); orig.apply(console, a); }; }); return 'capturing'; })()",
                )?;
                Ok("console capture started".to_string())
            }
            "logs" => {
                let v = Self::eval_js(
                    port,
                    "(() => { const l = window.__maoLogs || []; window.__maoLogs = []; return l.join('\\n'); })()",
                )?;
                let s = v.as_str().unwrap_or("").to_string();
                Ok(if s.is_empty() {
                    "(no console logs)".to_string()
                } else {
                    s
                })
            }
            "resize" => {
                if args.len() < 2 {
                    bail!("Usage: mao portal resize <portal> <width> <height>");
                }
                let w: u32 = args[0].parse()?;
                let h: u32 = args[1].parse()?;
                Self::cdp_call(
                    port,
                    "Emulation.setDeviceMetricsOverride",
                    json!({
                        "width": w,
                        "height": h,
                        "deviceScaleFactor": 1,
                        "mobile": w <= 500,
                    }),
                )?;
                data.viewport_w = w;
                data.viewport_h = h;
                let _ = self.capture_png(port, node_id, data, None);
                Ok(format!("viewport: {w}x{h}"))
            }
            "ua" => {
                let Some(preset) = args.first() else {
                    return Ok(format!(
                        "current: {}\npresets: ios, android, firefox-android, edge-android, chrome, firefox, edge, desktop",
                        data.ua_preset
                    ));
                };
                let ua_str = match preset.as_str() {
                    "ios" => "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
                    "android" => "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Mobile Safari/537.36",
                    "firefox-android" => "Mozilla/5.0 (Android 15; Mobile; rv:135.0) Gecko/135.0 Firefox/135.0",
                    "edge-android" => "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Mobile Safari/537.36 EdgA/134.0.0.0",
                    "chrome" | "desktop" => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36",
                    "firefox" => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:135.0) Gecko/20100101 Firefox/135.0",
                    "edge" => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36 Edg/134.0.0.0",
                    _ => bail!("unknown user agent preset `{preset}`; presets: ios, android, firefox-android, edge-android, chrome, firefox, edge, desktop"),
                };
                Self::cdp_call(
                    port,
                    "Emulation.setUserAgentOverride",
                    json!({ "userAgent": ua_str }),
                )?;
                Self::cdp_call(port, "Page.reload", json!({}))?;
                data.ua_preset = preset.clone();
                Ok(format!("ua: {preset}"))
            }
            _ => bail!("unknown browser portal verb `{verb}`"),
        }
    }

    fn capture_png(
        &self,
        port: u16,
        node_id: &str,
        data: &mut BrowserPortalData,
        out_override: Option<PathBuf>,
    ) -> Result<PathBuf> {
        let res = Self::cdp_call(
            port,
            "Page.captureScreenshot",
            json!({ "format": "png" }),
        )?;
        let b64 = res
            .get("data")
            .and_then(|v| v.as_str())
            .context("missing screenshot data")?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64)?;
        std::fs::create_dir_all(screenshots_dir())?;
        let internal_path = screenshots_dir().join(format!("{node_id}.png"));
        std::fs::write(&internal_path, &bytes)?;
        data.last_screenshot = Some(internal_path.clone());
        if let Some(dest) = out_override {
            std::fs::write(&dest, &bytes)?;
            return Ok(dest);
        }
        Ok(internal_path)
    }

    fn take_snapshot(
        &self,
        port: u16,
        node_id: &str,
        data: &mut BrowserPortalData,
    ) -> Result<String> {
        let js = r#"(() => {
            window.__maoRefs = {};
            const out = [];
            let idx = 1;
            const sel = 'a,button,input,textarea,select,[role="button"],[role="link"],[role="tab"],[role="checkbox"],[role="menuitem"],h1,h2,h3,label';
            for (const el of document.querySelectorAll(sel)) {
                const r = el.getBoundingClientRect();
                if (r.width < 2 || r.height < 2) continue;
                const style = getComputedStyle(el);
                if (style.visibility === 'hidden' || style.display === 'none') continue;
                const ref = '@e' + (idx++);
                window.__maoRefs[ref] = el;
                const tag = el.tagName.toLowerCase();
                const isSecret = (tag === 'input' && (el.type === 'password' || /otp|code|secret/i.test(el.autocomplete || '')));
                let label = (el.getAttribute('aria-label') || el.placeholder || el.innerText || el.value || '').replace(/\s+/g, ' ').trim().slice(0, 80);
                const attrs = [];
                if (tag === 'input' && el.type) attrs.push('type=' + el.type);
                if (tag === 'a' && el.href) attrs.push('href=' + el.href);
                if (isSecret) {
                    label = '';
                    attrs.push(el.value ? 'secret filled' : 'secret empty');
                }
                if (document.activeElement === el) attrs.push('*focused*');
                if (el.disabled) attrs.push('disabled');
                if (el.checked) attrs.push('checked');
                out.push({
                    ref_id: ref,
                    role: tag,
                    name: label,
                    x: Math.round(r.left),
                    y: Math.round(r.top),
                    w: Math.round(r.width),
                    h: Math.round(r.height),
                    attrs
                });
                if (out.length >= 300) break;
            }
            return {
                url: location.href,
                title: document.title,
                vw: window.innerWidth,
                vh: window.innerHeight,
                elements: out
            };
        })()"#;

        let val = Self::eval_js(port, js)?;
        data.url = val
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or(&data.url)
            .to_string();
        data.title = val
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let elems: Vec<PortalSnapshotElement> = val
            .get("elements")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        data.last_snapshot = elems.clone();
        let _ = self.capture_png(port, node_id, data, None);

        let mut lines = vec![format!(
            "viewport: {}x{}  url: {}  title: {}",
            data.viewport_w, data.viewport_h, data.url, data.title
        )];
        for e in elems {
            let attr_str = if e.attrs.is_empty() {
                String::new()
            } else {
                format!(" {}", e.attrs.join(" "))
            };
            lines.push(format!(
                "{} {} \"{}\" [{},{} {}x{}]{attr_str}",
                e.ref_id, e.role, e.name, e.x, e.y, e.w, e.h
            ));
        }
        Ok(lines.join("\n"))
    }

    fn resolve_point(&self, data: &BrowserPortalData, sel: &str) -> Result<(i32, i32)> {
        if let Some((xs, ys)) = sel.split_once(',') {
            if let (Ok(x), Ok(y)) = (xs.trim().parse::<i32>(), ys.trim().parse::<i32>()) {
                return Ok((x, y));
            }
        }
        if let Some(el) = data.last_snapshot.iter().find(|e| e.ref_id == sel) {
            return Ok((el.x + el.w / 2, el.y + el.h / 2));
        }
        bail!("selector `{sel}` not found in latest snapshot; run `mao portal snapshot` first")
    }

    fn act_on_selector(
        &self,
        port: u16,
        data: &BrowserPortalData,
        verb: &str,
        sel: &str,
        val: Option<&str>,
    ) -> Result<String> {
        if let Some((xs, ys)) = sel.split_once(',') {
            if let (Ok(x), Ok(y)) = (xs.trim().parse::<i32>(), ys.trim().parse::<i32>()) {
                if verb == "click" {
                    Self::cdp_call(
                        port,
                        "Input.dispatchMouseEvent",
                        json!({"type":"mousePressed","x":x,"y":y,"button":"left","clickCount":1}),
                    )?;
                    Self::cdp_call(
                        port,
                        "Input.dispatchMouseEvent",
                        json!({"type":"mouseReleased","x":x,"y":y,"button":"left","clickCount":1}),
                    )?;
                    return Ok(format!("clicked at {x},{y}"));
                }
            }
        }
        let _ = data;
        let sel_json = serde_json::to_string(sel)?;
        let val_json = serde_json::to_string(&val.unwrap_or(""))?;
        let verb_json = serde_json::to_string(verb)?;

        let js = format!(
            r#"(() => {{
                const sel = {sel_json};
                const verb = {verb_json};
                const val = {val_json};
                let el = (window.__maoRefs && window.__maoRefs[sel]) || (!sel.startsWith('@e') ? document.querySelector(sel) : null);
                if (!el) throw new Error(`element ${{sel}} not found; take a fresh snapshot`);
                el.scrollIntoView({{block: 'center', inline: 'center'}});
                const r = el.getBoundingClientRect();
                if (verb === 'scrollintoview') return `in view at [${{Math.round(r.left)}},${{Math.round(r.top)}} ${{Math.round(r.width)}}x${{Math.round(r.height)}}]`;
                if (verb === 'focus') {{ el.focus(); return 'focused'; }}
                if (verb === 'hover') {{ el.dispatchEvent(new MouseEvent('mouseover', {{bubbles:true}})); return 'hovered'; }}
                if (verb === 'click') {{ el.click(); return 'clicked'; }}
                if (verb === 'check') {{ el.checked = true; el.dispatchEvent(new Event('change', {{bubbles:true}})); return 'checked'; }}
                if (verb === 'uncheck') {{ el.checked = false; el.dispatchEvent(new Event('change', {{bubbles:true}})); return 'unchecked'; }}
                if (verb === 'fill') {{
                    el.focus();
                    el.value = val;
                    el.dispatchEvent(new Event('input', {{bubbles:true}}));
                    el.dispatchEvent(new Event('change', {{bubbles:true}}));
                    return 'filled';
                }}
                if (verb === 'select') {{
                    for (const opt of el.options || []) {{
                        if (opt.text === val || opt.value === val) {{
                            el.value = opt.value;
                            el.dispatchEvent(new Event('change', {{bubbles:true}}));
                            return 'selected ' + opt.text;
                        }}
                    }}
                    throw new Error(`option "${{val}}" not found`);
                }}
                if (verb === 'text') {{
                    if (el.tagName === 'INPUT' && el.type === 'password') {{
                        return el.value ? 'secret filled' : 'secret empty';
                    }}
                    return (el.innerText || el.textContent || el.value || '').trim();
                }}
                return 'ok';
            }})()"#
        );
        let res = Self::eval_js(port, &js)?;
        Ok(res.as_str().unwrap_or("ok").to_string())
    }

    fn wait_condition(
        &self,
        port: u16,
        node_id: &str,
        data: &mut BrowserPortalData,
        args: &[String],
    ) -> Result<String> {
        let mut timeout_ms: u64 = 30_000;
        let mut mode = ("selector", String::new());
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--text" if i + 1 < args.len() => {
                    mode = ("text", args[i + 1].clone());
                    i += 2;
                }
                "--url" if i + 1 < args.len() => {
                    mode = ("url", args[i + 1].clone());
                    i += 2;
                }
                "--gone" if i + 1 < args.len() => {
                    mode = ("gone", args[i + 1].clone());
                    i += 2;
                }
                "--timeout" if i + 1 < args.len() => {
                    let t = &args[i + 1];
                    if let Some(ms) = t.strip_suffix("ms") {
                        timeout_ms = ms.parse().unwrap_or(30_000);
                    } else if let Some(s) = t.strip_suffix('s') {
                        timeout_ms = s.parse::<u64>().unwrap_or(30) * 1000;
                    } else if let Some(m) = t.strip_suffix('m') {
                        timeout_ms = m.parse::<u64>().unwrap_or(1) * 60_000;
                    }
                    i += 2;
                }
                other => {
                    mode = ("selector", other.to_string());
                    i += 1;
                }
            }
        }

        let start = std::time::Instant::now();
        let needle_json = serde_json::to_string(&mode.1)?;
        while start.elapsed().as_millis() < timeout_ms as u128 {
            match mode.0 {
                "url" => {
                    let u = Self::eval_js(port, "location.href")?
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    if u.starts_with(&mode.1) {
                        let title = Self::eval_js(port, "document.title")?
                            .as_str()
                            .unwrap_or("")
                            .to_string();
                        data.url = u.clone();
                        data.title = title.clone();
                        let _ = self.capture_png(port, node_id, data, None);
                        return Ok(format!("url: {u}\ntitle: {title}"));
                    }
                }
                "text" => {
                    let js = format!(
                        "document.body && document.body.innerText.toLowerCase().includes({needle_json}.toLowerCase())"
                    );
                    if Self::eval_js(port, &js)?.as_bool() == Some(true) {
                        let _ = self.take_snapshot(port, node_id, data);
                        return Ok(format!("found text \"{}\"", mode.1));
                    }
                }
                "gone" => {
                    let js = format!(
                        "(() => {{ const el = document.querySelector({needle_json}); return !el || el.getBoundingClientRect().width === 0; }})()"
                    );
                    if Self::eval_js(port, &js)?.as_bool() == Some(true) {
                        return Ok("gone".to_string());
                    }
                }
                _ => {
                    let js = format!(
                        "(() => {{ const el = (window.__maoRefs && window.__maoRefs[{needle_json}]) || document.querySelector({needle_json}); return !!(el && el.getBoundingClientRect().width > 0); }})()"
                    );
                    if Self::eval_js(port, &js)?.as_bool() == Some(true) {
                        let _ = self.take_snapshot(port, node_id, data);
                        return Ok(format!("visible: {}", mode.1));
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        bail!(
            "timed out after {}ms waiting for {} `{}`; page {}",
            timeout_ms,
            mode.0,
            mode.1,
            data.url
        )
    }
}
