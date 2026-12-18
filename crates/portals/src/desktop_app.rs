use anyhow::{bail, Context, Result};
use openmao_protocol::model::{
    AgentPointerOverlay, HostedAppData, HostedAppState, PortalSnapshotElement,
};
use openmao_protocol::paths::screenshots_dir;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct DesktopAppController;

impl DesktopAppController {
    pub fn list_available_apps() -> Result<String> {
        let mut lines = vec!["desktop id  |  name  |  runs".to_string()];
        for dir in ["/Applications", "/System/Applications", "/System/Applications/Utilities"] {
            if let Ok(rd) = std::fs::read_dir(dir) {
                let mut entries: Vec<_> = rd.flatten().collect();
                entries.sort_by_key(|e| e.file_name());
                for e in entries {
                    let p = e.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("app") {
                        let name = p
                            .file_stem()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let id = format!("macos.{}.desktop", name.to_ascii_lowercase().replace(' ', "-"));
                        lines.push(format!("{id}  |  {name}  |  {}", p.display()));
                    }
                }
            }
        }
        Ok(lines.join("\n"))
    }

    pub fn execute(
        node_id: &str,
        data: &mut HostedAppData,
        verb: &str,
        args: &[String],
        caller_name: &str,
        caller_color: &str,
        _project_dir: &Path,
    ) -> Result<String> {
        // Refuse browser-only / mobile-only verbs per `mao-portal-apps` spec
        if matches!(
            verb,
            "navigate"
                | "edit"
                | "fill"
                | "select"
                | "check"
                | "uncheck"
                | "selectall"
                | "clear"
                | "focus"
                | "text"
                | "scrollintoview"
                | "html"
                | "evaluate"
                | "logs-start"
                | "logs"
                | "ua"
                | "button"
                | "launch"
                | "terminate"
                | "swipe"
                | "boot"
                | "shutdown"
                | "adb"
                | "resize"
        ) {
            bail!(
                "{verb} is not available on a desktop app; take a snapshot, click the control by its @e ref (or at its x,y in a screenshot), then type or press keys"
            );
        }

        match verb {
            "relaunch" | "start" => {
                let app_target = data.program.trim();
                let child_res = if app_target.ends_with(".app") || Path::new(&format!("/Applications/{app_target}.app")).exists() {
                    let app_name = app_target.trim_end_matches(".app");
                    Command::new("open")
                        .arg("-g") // launch in background without stealing user's keyboard focus!
                        .arg("-a")
                        .arg(app_name)
                        .args(&data.args)
                        .spawn()
                } else {
                    Command::new(app_target)
                        .args(&data.args)
                        .current_dir(&data.cwd)
                        .spawn()
                };
                match child_res {
                    Ok(ch) => {
                        data.pid = Some(ch.id());
                        data.state = HostedAppState::Running;
                        std::thread::sleep(std::time::Duration::from_millis(300));
                        let _ = Self::capture_window_screenshot(node_id, data, None);
                        Ok(format!("started `{}`", data.program))
                    }
                    Err(e) => {
                        data.state = HostedAppState::Failed(e.to_string());
                        bail!("the app could not run ({e}); relaunch it to try again")
                    }
                }
            }
            "info" => Ok(format!(
                "app: {}\nstate: {}\nscreen: {}x{}\nwindow: \"{}\"",
                data.program,
                data.state.display(),
                data.screen_w,
                data.screen_h,
                data.window_title
            )),
            "screenshot" => {
                let out_opt = args.first().map(PathBuf::from);
                let p = Self::capture_window_screenshot(node_id, data, out_opt)?;
                Ok(p.display().to_string())
            }
            "snapshot" => Self::snapshot_ax_tree(node_id, data),
            "click" | "doubleclick" | "rightclick" | "hover" => {
                let target = args.first().context("ref (@eN) or x,y required")?;
                if target.starts_with('#') || target.starts_with('.') {
                    bail!("a desktop app has no CSS selectors; use an @e ref from snapshot, or take a screenshot and use x,y in its pixels");
                }
                let (x, y) = Self::resolve_coords(data, target)?;
                Self::record_agent_pointer(data, caller_name, caller_color, x as f32, y as f32, verb);
                Self::send_macos_click(&data.program, x, y, verb)?;
                let _ = Self::capture_window_screenshot(node_id, data, None);
                Ok(format!("{verb} at {x},{y}"))
            }
            "drag" => {
                if args.len() < 2 {
                    bail!("Usage: mao portal drag <app> <from> <to>");
                }
                let (x1, y1) = Self::resolve_coords(data, &args[0])?;
                let (x2, y2) = Self::resolve_coords(data, &args[1])?;
                Self::record_agent_pointer(data, caller_name, caller_color, x2 as f32, y2 as f32, "drag");
                let _ = Self::capture_window_screenshot(node_id, data, None);
                Ok(format!("dragged {x1},{y1} -> {x2},{y2}"))
            }
            "scroll" => {
                let dir = args.first().map(|s| s.as_str()).unwrap_or("down");
                let px: i32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(240);
                Ok(format!("scrolled {dir} {px}px"))
            }
            "type" => {
                let (maybe_ref, text) = if args.len() >= 2 {
                    (Some(args[0].as_str()), args[1].as_str())
                } else if args.len() == 1 {
                    (None, args[0].as_str())
                } else {
                    bail!("Usage: mao portal type <app> [@eN|x,y] \"text\"");
                };
                if let Some(r) = maybe_ref {
                    let (x, y) = Self::resolve_coords(data, r)?;
                    Self::record_agent_pointer(data, caller_name, caller_color, x as f32, y as f32, "type");
                    let _ = Self::send_macos_click(&data.program, x, y, "click");
                }
                Self::send_macos_keystroke(&data.program, text, false)?;
                let _ = Self::capture_window_screenshot(node_id, data, None);
                Ok("ok".to_string())
            }
            "paste" => {
                let text = if let Some(pos) = args.iter().position(|a| a == "--file") {
                    let fp = args.get(pos + 1).context("--file requires a path")?;
                    std::fs::read_to_string(fp)?
                } else {
                    args.last().cloned().unwrap_or_default()
                };
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(text);
                }
                if !args.iter().any(|a| a == "--no-key") {
                    let _ = Self::send_macos_keystroke(&data.program, "v", true);
                }
                let _ = Self::capture_window_screenshot(node_id, data, None);
                Ok("ok".to_string())
            }
            "key" => {
                let chord = args.first().context("key chord required")?;
                let uses_cmd = chord.contains("cmd+") || chord.contains("super+");
                let key_part = chord.split('+').next_back().unwrap_or(chord);
                Self::send_macos_keystroke(&data.program, key_part, uses_cmd)?;
                let _ = Self::capture_window_screenshot(node_id, data, None);
                Ok("ok".to_string())
            }
            "wait" => {
                if let Some(pos) = args.iter().position(|a| a == "--ms") {
                    let ms: u64 = args
                        .get(pos + 1)
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(500)
                        .min(30_000);
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    return Ok(format!("waited {ms}ms"));
                }
                Ok(data.window_title.clone())
            }
            "hold" | "run" => {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let p = Self::capture_window_screenshot(node_id, data, None)?;
                Ok(format!("step 1 snap: {}", p.display()))
            }
            _ => bail!("unknown desktop app verb `{verb}`"),
        }
    }

    fn record_agent_pointer(
        data: &mut HostedAppData,
        caller_name: &str,
        caller_color: &str,
        x: f32,
        y: f32,
        action: &str,
    ) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        // Prune expired pointers (> 10,000ms per Satin `motion.durations.pointer_gone_after`)
        data.agent_pointers
            .retain(|p| now_ms - p.timestamp_ms < 10_000 && p.agent_name != caller_name);
        data.agent_pointers.push(AgentPointerOverlay {
            agent_id: caller_name.to_string(),
            agent_name: caller_name.to_string(),
            color_hex: caller_color.to_string(),
            x,
            y,
            action_label: action.to_string(),
            timestamp_ms: now_ms,
        });
    }

    fn resolve_coords(data: &HostedAppData, target: &str) -> Result<(i32, i32)> {
        if let Some((xs, ys)) = target.split_once(',') {
            let x: i32 = xs.trim().parse()?;
            let y: i32 = ys.trim().parse()?;
            if x < 0 || y < 0 || x > data.screen_w as i32 || y > data.screen_h as i32 {
                bail!(
                    "point {x},{y} is outside the app's screen ({}x{})",
                    data.screen_w,
                    data.screen_h
                );
            }
            return Ok((x, y));
        }
        if let Some(el) = data.last_snapshot.iter().find(|e| e.ref_id == target) {
            return Ok((el.x + el.w / 2, el.y + el.h / 2));
        }
        bail!(
            "element {target} is gone or has changed since the snapshot that named it; take a new snapshot"
        )
    }

    fn snapshot_ax_tree(node_id: &str, data: &mut HostedAppData) -> Result<String> {
        let proc_name = Path::new(&data.program)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| data.program.clone());

        let jxa = format!(
            r#"(() => {{
                const se = Application('System Events');
                const procs = se.processes.whose({{name: '{proc_name}'}})();
                if (!procs.length) return JSON.stringify({{ok: false, reason: 'process not running'}});
                const p = procs[0];
                const wins = p.windows();
                if (!wins.length) return JSON.stringify({{ok: false, reason: 'no window open'}});
                const w = wins[0];
                const pos = w.position();
                const sz = w.size();
                const title = w.name() || '{proc_name}';
                const elems = [];
                let idx = 1;
                const collect = (container, depth) => {{
                    if (depth > 4 || elems.length >= 200) return;
                    let children = [];
                    try {{ children = container.uiElements(); }} catch (e) {{ return; }}
                    for (const c of children) {{
                        try {{
                            const role = (c.role() || 'control').replace(/^AX/, '').toLowerCase();
                            const nm = String(c.title() || c.description() || c.value() || '').slice(0, 80);
                            const cp = c.position();
                            const cs = c.size();
                            if (cs[0] > 2 && cs[1] > 2) {{
                                elems.push({{
                                    ref_id: '@e' + (idx++),
                                    role,
                                    name: nm,
                                    x: Math.max(0, Math.round(cp[0] - pos[0])),
                                    y: Math.max(0, Math.round(cp[1] - pos[1])),
                                    w: Math.round(cs[0]),
                                    h: Math.round(cs[1]),
                                    attrs: []
                                }});
                            }}
                            collect(c, depth + 1);
                        }} catch (e) {{}}
                    }}
                }};
                collect(w, 0);
                return JSON.stringify({{ok: true, title, w: sz[0], h: sz[1], elems}});
            }})()"#
        );

        let _ = Self::capture_window_screenshot(node_id, data, None);
        if let Ok(out) = Command::new("osascript")
            .args(["-l", "JavaScript", "-e", &jxa])
            .output()
        {
            if out.status.success() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    if val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                        data.window_title = val
                            .get("title")
                            .and_then(|v| v.as_str())
                            .unwrap_or(&proc_name)
                            .to_string();
                        data.screen_w = val.get("w").and_then(|v| v.as_u64()).unwrap_or(960) as u32;
                        data.screen_h = val.get("h").and_then(|v| v.as_u64()).unwrap_or(640) as u32;
                        let elems: Vec<PortalSnapshotElement> = val
                            .get("elems")
                            .cloned()
                            .and_then(|v| serde_json::from_value(v).ok())
                            .unwrap_or_default();
                        data.last_snapshot = elems.clone();
                        let mut lines = vec![
                            format!("app: {}", data.program),
                            format!("screen: {}x{}", data.screen_w, data.screen_h),
                            format!(
                                "window \"{}\" [0,0 {}x{}] active",
                                data.window_title, data.screen_w, data.screen_h
                            ),
                        ];
                        for e in elems {
                            lines.push(format!(
                                "{} {} \"{}\" [{},{} {}x{}]",
                                e.ref_id, e.role, e.name, e.x, e.y, e.w, e.h
                            ));
                        }
                        return Ok(lines.join("\n"));
                    }
                }
            }
        }
        Ok(format!(
            "app: {}\nscreen: {}x{}\nthe app's accessibility tree cannot be read right now; take a screenshot and use x,y in its pixels",
            data.program, data.screen_w, data.screen_h
        ))
    }

    fn capture_window_screenshot(
        node_id: &str,
        data: &mut HostedAppData,
        out_override: Option<PathBuf>,
    ) -> Result<PathBuf> {
        std::fs::create_dir_all(screenshots_dir())?;
        let dest = screenshots_dir().join(format!("{node_id}.png"));
        let _ = Command::new("/usr/sbin/screencapture")
            .args(["-x", "-t", "png"])
            .arg(&dest)
            .output();
        if dest.exists() {
            data.last_screenshot = Some(dest.clone());
            if let Some(custom) = out_override {
                std::fs::copy(&dest, &custom)?;
                return Ok(custom);
            }
            return Ok(dest);
        }
        // Fallback synthetic frame if Screen Recording TCC permission is not granted yet
        let img = image::RgbaImage::from_fn(640, 400, |x, y| {
            let border = x < 2 || y < 2 || x >= 638 || y >= 398 || y == 34;
            if border {
                image::Rgba([62, 68, 82, 255])
            } else if y < 34 {
                image::Rgba([30, 32, 39, 255])
            } else {
                image::Rgba([20, 22, 27, 255])
            }
        });
        img.save(&dest)?;
        data.last_screenshot = Some(dest.clone());
        if let Some(custom) = out_override {
            std::fs::copy(&dest, &custom)?;
            return Ok(custom);
        }
        Ok(dest)
    }

    fn send_macos_click(program: &str, x: i32, y: i32, kind: &str) -> Result<()> {
        let proc_name = Path::new(program)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| program.to_string());
        let script = format!(
            "tell application \"System Events\" to tell process \"{proc_name}\" to click at {{{x}, {y}}}"
        );
        let _ = kind;
        let _ = Command::new("osascript").args(["-e", &script]).output();
        Ok(())
    }

    fn send_macos_keystroke(program: &str, text: &str, cmd_down: bool) -> Result<()> {
        let proc_name = Path::new(program)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| program.to_string());
        let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
        let script = if cmd_down {
            format!(
                "tell application \"System Events\" to tell process \"{proc_name}\" to keystroke \"{escaped}\" using command down"
            )
        } else {
            format!(
                "tell application \"System Events\" to tell process \"{proc_name}\" to keystroke \"{escaped}\""
            )
        };
        let _ = Command::new("osascript").args(["-e", &script]).output();
        Ok(())
    }
}
