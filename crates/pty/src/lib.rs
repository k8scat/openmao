use anyhow::{Context, Result};
use openmao_protocol::model::{AcpTraceStep, AgentPreset, TerminalNodeData};
use openmao_protocol::paths::{bin_shim_dir, bridge_socket_path, ensure_mao_cli_shim};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Debug, Clone, Copy)]
pub struct TerminalCellView {
    pub ch: char,
    pub fg: [u8; 3],
    pub bg: Option<[u8; 3]>,
    pub bold: bool,
    pub underline: bool,
}

#[derive(Debug, Clone)]
pub struct TerminalGridSnapshot {
    pub rows: u16,
    pub cols: u16,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub lines: Vec<Vec<TerminalCellView>>,
    pub alive: bool,
}

struct LivePtyInstance {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
    parser: Arc<Mutex<vt100::Parser>>,
    alive: Arc<std::sync::atomic::AtomicBool>,
    acp_steps: Arc<Mutex<Vec<AcpTraceStep>>>,
}

#[derive(Default)]
pub struct PtyManager {
    sessions: RwLock<HashMap<String, Arc<LivePtyInstance>>>,
}

impl PtyManager {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            sessions: RwLock::new(HashMap::new()),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_session(
        &self,
        node_id: &str,
        node_title: &str,
        workspace_name: &str,
        canvas_name: &str,
        layer_name: &str,
        layer_path: &PathBuf,
        port_base: u16,
        data: &TerminalNodeData,
        role_prompt: Option<&str>,
        rows: u16,
        cols: u16,
    ) -> Result<()> {
        let _ = self.stop_session(node_id);
        let shim_exe = ensure_mao_cli_shim().unwrap_or_else(|_| bin_shim_dir().join("mao"));

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.max(12),
                cols: cols.max(40),
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("failed to allocate PTY")?;

        let argv = data
            .preset
            .default_command(data.model.as_deref(), data.effort.as_deref());
        let prog = &argv[0];
        let resolved_prog = if which::which(prog).is_ok() || std::path::Path::new(prog).exists() {
            prog.clone()
        } else {
            // Graceful fallback to interactive user shell with banner when an agent CLI is not installed yet
            std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string())
        };

        let mut cmd = CommandBuilder::new(&resolved_prog);
        if resolved_prog == *prog {
            for arg in &argv[1..] {
                cmd.arg(arg);
            }
        }
        let cwd = if data.cwd.is_dir() {
            data.cwd.clone()
        } else if layer_path.is_dir() {
            layer_path.clone()
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/tmp"))
        };
        cmd.cwd(&cwd);

        // Prepend `~/.openmao/bin` so bare `mao` resolves to this exact build first on PATH!
        let old_path = std::env::var("PATH").unwrap_or_default();
        let new_path = format!(
            "{}:/opt/homebrew/bin:/usr/local/bin:{}/.local/bin:{}/.cargo/bin:{}",
            bin_shim_dir().display(),
            dirs::home_dir().unwrap_or_default().display(),
            dirs::home_dir().unwrap_or_default().display(),
            old_path
        );
        cmd.env("PATH", new_path);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("MAO_CLI", &shim_exe);
        cmd.env("MAO_BRIDGE_CLI", &shim_exe);
        cmd.env("MAO_SOCKET", bridge_socket_path());
        cmd.env("MAO_PEER_ID", node_id);
        cmd.env("MAO_PEER_TOKEN", &data.peer_token);
        cmd.env("MAO_WORKSPACE_NAME", workspace_name);
        cmd.env("MAO_WORKSPACE_DIR", layer_path);
        cmd.env("MAO_WORKSPACE_ROOT", layer_path);
        cmd.env("MAO_CANVAS_NAME", canvas_name);
        cmd.env("MAO_TERMINAL_NAME", node_title);
        cmd.env("MAO_LAYER_NAME", layer_name);
        cmd.env("MAO_LAYER_PATH", layer_path);
        cmd.env("MAO_PORT_BASE", port_base.to_string());
        if let Some(rp) = role_prompt {
            cmd.env("MAO_ROLE_PROMPT", rp);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("failed to spawn `{resolved_prog}` in PTY"))?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let parser = Arc::new(Mutex::new(vt100::Parser::new(
            std::num::NonZeroU16::new(rows.max(12)).unwrap(),
            std::num::NonZeroU16::new(cols.max(40)).unwrap(),
            5000,
        )));

        // Seed helpful MAO role / fallback banner at top of buffer if preset binary wasn't on PATH
        if resolved_prog != *prog && data.preset != AgentPreset::Shell {
            let banner = format!(
                "\x1b[38;5;214m[OpenMAO]\x1b[0m `{prog}` is not on PATH yet; started `{resolved_prog}` with `mao` CLI ready.\r\n"
            );
            parser.lock().unwrap().process(banner.as_bytes());
        } else if let Some(rp) = role_prompt {
            let role_banner = format!(
                "\x1b[38;5;75m[Role: {}]\x1b[0m {}\r\n",
                data.role.as_deref().unwrap_or("Agent"),
                rp.lines().next().unwrap_or("")
            );
            parser.lock().unwrap().process(role_banner.as_bytes());
        }

        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let acp_steps = Arc::new(Mutex::new(Vec::new()));

        let parser_bg = parser.clone();
        let alive_bg = alive.clone();
        let acp_bg = acp_steps.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Ok(mut p) = parser_bg.lock() {
                            p.process(&buf[..n]);
                        }
                        // Opportunistic ACP JSON-RPC / tool-step trace observer
                        if let Ok(chunk_str) = std::str::from_utf8(&buf[..n]) {
                            for line in chunk_str.lines() {
                                let trimmed = line.trim();
                                if trimmed.starts_with("{\"jsonrpc\"")
                                    || trimmed.contains("\"acp\"")
                                {
                                    if let Ok(val) =
                                        serde_json::from_str::<serde_json::Value>(trimmed)
                                    {
                                        if let Some(method) =
                                            val.get("method").and_then(|v| v.as_str())
                                        {
                                            if let Ok(mut steps) = acp_bg.lock() {
                                                steps.push(AcpTraceStep {
                                                    kind: "acp".to_string(),
                                                    label: method.to_string(),
                                                    detail: val
                                                        .get("params")
                                                        .map(|p| p.to_string()),
                                                    timestamp: chrono::Utc::now().timestamp(),
                                                });
                                                if steps.len() > 100 {
                                                    steps.remove(0);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            alive_bg.store(false, std::sync::atomic::Ordering::Relaxed);
        });

        let inst = Arc::new(LivePtyInstance {
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            child: Mutex::new(child),
            parser,
            alive,
            acp_steps,
        });
        self.sessions
            .write()
            .unwrap()
            .insert(node_id.to_string(), inst);
        Ok(())
    }

    pub fn stop_session(&self, node_id: &str) -> Result<()> {
        if let Some(inst) = self.sessions.write().unwrap().remove(node_id) {
            inst.alive
                .store(false, std::sync::atomic::Ordering::Relaxed);
            if let Ok(mut ch) = inst.child.lock() {
                let _ = ch.kill();
            }
        }
        Ok(())
    }

    pub fn is_alive(&self, node_id: &str) -> bool {
        self.sessions
            .read()
            .unwrap()
            .get(node_id)
            .map(|i| i.alive.load(std::sync::atomic::Ordering::Relaxed))
            .unwrap_or(false)
    }

    pub fn write_bytes(&self, node_id: &str, bytes: &[u8]) -> Result<()> {
        let inst = self
            .sessions
            .read()
            .unwrap()
            .get(node_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("terminal `{node_id}` is not running"))?;
        let mut w = inst.writer.lock().unwrap();
        w.write_all(bytes)?;
        w.flush()?;
        Ok(())
    }

    pub fn paste_frame(&self, node_id: &str, frame_text: &str) -> Result<()> {
        self.write_bytes(node_id, frame_text.as_bytes())
    }

    pub fn resize(&self, node_id: &str, rows: u16, cols: u16) -> Result<()> {
        let Some(inst) = self.sessions.read().unwrap().get(node_id).cloned() else {
            return Ok(());
        };
        let r = rows.max(8);
        let c = cols.max(24);
        if let Ok(m) = inst.master.lock() {
            let _ = m.resize(PtySize {
                rows: r,
                cols: c,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        if let Ok(mut p) = inst.parser.lock() {
            p.set_size(
                std::num::NonZeroU16::new(r).unwrap(),
                std::num::NonZeroU16::new(c).unwrap(),
            );
        }
        Ok(())
    }

    pub fn read_plain_screen(&self, node_id: &str) -> Result<String> {
        let inst = self
            .sessions
            .read()
            .unwrap()
            .get(node_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("terminal `{node_id}` is not running"))?;
        let p = inst.parser.lock().unwrap();
        Ok(p.screen().contents())
    }

    pub fn acp_trace_steps(&self, node_id: &str) -> Vec<AcpTraceStep> {
        self.sessions
            .read()
            .unwrap()
            .get(node_id)
            .and_then(|i| i.acp_steps.lock().ok().map(|v| v.clone()))
            .unwrap_or_default()
    }

    pub fn snapshot_grid(&self, node_id: &str) -> Option<TerminalGridSnapshot> {
        let inst = self.sessions.read().unwrap().get(node_id).cloned()?;
        let alive = inst.alive.load(std::sync::atomic::Ordering::Relaxed);
        let p = inst.parser.lock().ok()?;
        let screen = p.screen();
        let (rows_nz, cols_nz) = screen.size();
        let rows: u16 = rows_nz.get();
        let cols: u16 = cols_nz.get();
        let (cursor_row, cursor_col) = screen.cursor_position();

        let mut lines = Vec::with_capacity(rows as usize);
        for r in 0..rows {
            let mut row_cells = Vec::with_capacity(cols as usize);
            for c in 0..cols {
                if let Some(cell) = screen.cell(r, c) {
                    let s = cell.contents();
                    let ch = s.chars().next().unwrap_or(' ');
                    let fg = vt_color_to_rgb(cell.fgcolor(), true);
                    let bg = match cell.bgcolor() {
                        vt100::Color::Default => None,
                        other => Some(vt_color_to_rgb(other, false)),
                    };
                    row_cells.push(TerminalCellView {
                        ch,
                        fg,
                        bg,
                        bold: cell.bold(),
                        underline: cell.underline(),
                    });
                } else {
                    row_cells.push(TerminalCellView {
                        ch: ' ',
                        fg: [228, 231, 236],
                        bg: None,
                        bold: false,
                        underline: false,
                    });
                }
            }
            lines.push(row_cells);
        }

        Some(TerminalGridSnapshot {
            rows,
            cols,
            cursor_row,
            cursor_col,
            lines,
            alive,
        })
    }
}

fn vt_color_to_rgb(c: vt100::Color, is_fg: bool) -> [u8; 3] {
    match c {
        vt100::Color::Default => {
            if is_fg {
                [229, 232, 238]
            } else {
                [11, 12, 15]
            }
        }
        vt100::Color::Rgb(r, g, b) => [r, g, b],
        vt100::Color::Idx(i) => ansi_256_to_rgb(i),
    }
}

fn ansi_256_to_rgb(idx: u8) -> [u8; 3] {
    const ANSI16: [[u8; 3]; 16] = [
        [24, 26, 31],
        [255, 92, 106],
        [49, 239, 84],
        [254, 187, 52],
        [70, 133, 254],
        [179, 108, 255],
        [32, 198, 235],
        [214, 215, 217],
        [104, 110, 122],
        [255, 122, 133],
        [92, 245, 120],
        [255, 210, 96],
        [110, 165, 255],
        [204, 148, 255],
        [90, 224, 248],
        [255, 255, 255],
    ];
    if idx < 16 {
        return ANSI16[idx as usize];
    }
    if idx < 232 {
        let n = idx - 16;
        let r = (n / 36) % 6;
        let g = (n / 6) % 6;
        let b = n % 6;
        let conv = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        return [conv(r), conv(g), conv(b)];
    }
    let gray = 8 + (idx - 232) * 10;
    [gray, gray, gray]
}
