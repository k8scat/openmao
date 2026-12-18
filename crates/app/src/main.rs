mod cli;
mod demo_recorder;
mod gui;
mod skills;

use eframe::egui;
use gui::{DesktopRuntimeDriver, OpenMaoGuiApp};
use openmao_companion::{start_companion_server, CompanionState};
use openmao_orchestration::hub::OrchestrationHub;
use openmao_orchestration::server::start_unix_bridge_server;
use openmao_portals::PortalManager;
use openmao_protocol::paths::{ensure_mao_cli_shim, ensure_runtime_dirs};
use openmao_pty::PtyManager;
use std::sync::Arc;

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();

    // Ignore macOS LaunchServices `-psn_*` flag when launched from Finder / OpenMAO.app bundle
    let cli_args: Vec<String> = raw_args
        .into_iter()
        .filter(|a| !a.starts_with("-psn_"))
        .collect();

    // Single binary dual-role:
    // - With CLI arguments (`mao list`, `mao ask`, `mao flow check`, `mao --version`, ...) -> fast CLI mode
    // - With `--headless-bridge` -> headless background bridge + companion daemon (great for CLI/script testing!)
    // - With no arguments -> launches Pure Rust + Metal (`eframe`/`wgpu`) Spatial Canvas GUI!
    if cli_args.first().map(String::as_str) == Some("--headless-bridge") {
        if let Err(e) = run_headless_bridge() {
            eprintln!("openmao headless bridge error: {e}");
            std::process::exit(1);
        }
        return;
    }

    if cli_args.first().map(String::as_str) == Some("--record-demo") {
        let out = cli_args
            .get(1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("dist/demo-capture"));
        if let Err(e) = demo_recorder::run_demo_recorder(out) {
            eprintln!("openmao demo recorder error: {e}");
            std::process::exit(1);
        }
        return;
    }

    if !cli_args.is_empty() {
        let code = cli::run_cli(cli_args);
        std::process::exit(code);
    }

    if let Err(e) = launch_native_metal_gui() {
        eprintln!("OpenMAO GUI error: {e}");
        std::process::exit(1);
    }
}

fn bootstrap_runtime() -> anyhow::Result<(
    tokio::runtime::Runtime,
    Arc<OrchestrationHub>,
    Arc<PtyManager>,
    Arc<PortalManager>,
    Arc<CompanionState>,
)> {
    ensure_runtime_dirs()?;
    let _ = ensure_mao_cli_shim();
    let _ = skills::materialize_isolated_skills();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let hub = OrchestrationHub::load_or_create();
    let pty = PtyManager::new();
    let portals = PortalManager::new();
    hub.set_driver(Arc::new(DesktopRuntimeDriver {
        pty: pty.clone(),
        portals: portals.clone(),
    }));

    let companion_port = hub.settings.read().unwrap().companion_port;
    let companion = CompanionState::load_or_generate(hub.clone(), companion_port)?;

    rt.block_on(async {
        start_unix_bridge_server(hub.clone()).await?;
        let _ = start_companion_server(companion.clone()).await;
        Ok::<(), anyhow::Error>(())
    })?;

    Ok((rt, hub, pty, portals, companion))
}

fn run_headless_bridge() -> anyhow::Result<()> {
    let (rt, hub, _pty, _portals, companion) = bootstrap_runtime()?;
    // Boot Lead terminal so PTY checks & tasks run live in headless integration mode too!
    {
        let (ws_id, cv_id, ly_name) = {
            let nav = hub.state.read().unwrap();
            (
                nav.active_workspace_id.clone(),
                nav.active_canvas_id.clone(),
                nav.active_layer_name.clone(),
            )
        };
        let _ = hub.boot_terminal_node(&ws_id, &cv_id, &ly_name, "terminal-1");
        let _ = hub.boot_terminal_node(&ws_id, &cv_id, &ly_name, "terminal-2");
    }
    eprintln!(
        "OpenMAO bridge running at {} | Companion: {}",
        openmao_protocol::paths::bridge_socket_path().display(),
        companion.pairing_url()
    );
    rt.block_on(async {
        let _ = tokio::signal::ctrl_c().await;
    });
    Ok(())
}

fn launch_native_metal_gui() -> anyhow::Result<()> {
    let (_rt, hub, pty, portals, companion) = bootstrap_runtime()?;

    let icon_rgba = generate_app_icon_rgba(64);
    let native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu, // Native Apple Metal backend on macOS!
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenMAO — Spatial Multi-Agent Workspace")
            .with_app_id("dev.openmao.spatial")
            .with_inner_size([1480.0, 920.0])
            .with_min_inner_size([960.0, 620.0])
            .with_icon(egui::IconData {
                rgba: icon_rgba,
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };

    eframe::run_native(
        "OpenMAO",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(OpenMaoGuiApp::new(
                cc, hub, pty, portals, companion,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;

    Ok(())
}

fn generate_app_icon_rgba(size: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let center = (size as f32) * 0.5;
    for y in 0..size {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            let fx = x as f32;
            let fy = y as f32;
            let dx = (fx - center).abs();
            let dy = (fy - center).abs();
            let inside_card = dx < center - 3.0 && dy < center - 3.0;
            if inside_card {
                // Satin dark slate icon with glowing spatial node accent
                let dist = ((fx - center * 0.72).powi(2) + (fy - center * 0.72).powi(2)).sqrt();
                let dist2 = ((fx - center * 1.32).powi(2) + (fy - center * 1.28).powi(2)).sqrt();
                if dist < size as f32 * 0.16 {
                    buf[idx] = 255;
                    buf[idx + 1] = 120;
                    buf[idx + 2] = 80;
                    buf[idx + 3] = 255;
                } else if dist2 < size as f32 * 0.15 {
                    buf[idx] = 70;
                    buf[idx + 1] = 133;
                    buf[idx + 2] = 254;
                    buf[idx + 3] = 255;
                } else {
                    buf[idx] = 20;
                    buf[idx + 1] = 22;
                    buf[idx + 2] = 28;
                    buf[idx + 3] = 255;
                }
            }
        }
    }
    buf
}
