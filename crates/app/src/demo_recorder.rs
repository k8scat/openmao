use crate::gui::{ActiveModal, DesktopRuntimeDriver, OpenMaoGuiApp};
use crate::skills;
use anyhow::Result;
use eframe::egui;
use openmao_companion::{start_companion_server, CompanionState};
use openmao_orchestration::hub::OrchestrationHub;
use openmao_orchestration::server::start_unix_bridge_server;
use openmao_portals::PortalManager;
use openmao_protocol::model::*;
use openmao_protocol::paths::{ensure_mao_cli_shim, ensure_runtime_dirs};
use openmao_protocol::theme::{RoomMode, ThreadColor};
use openmao_pty::PtyManager;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

const TOTAL_FRAMES: usize = 192;

pub fn run_demo_recorder(out_dir: PathBuf) -> Result<()> {
    std::fs::create_dir_all(&out_dir)?;
    let frames_dir = out_dir.join("frames");
    if frames_dir.exists() {
        std::fs::remove_dir_all(&frames_dir)?;
    }
    std::fs::create_dir_all(&frames_dir)?;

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

    stage_live_showcase_workspace(&hub, &pty, &portals)?;

    let native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenMAO — Spatial Multi-Agent Workspace")
            .with_app_id("dev.openmao.spatial")
            .with_inner_size([1520.0, 900.0])
            .with_active(false),
        ..Default::default()
    };

    let out_clone = out_dir.clone();
    eframe::run_native(
        "OpenMAO Showcase",
        native_options,
        Box::new(move |cc| {
            let mut inner = OpenMaoGuiApp::new(cc, hub, pty, portals, companion);
            inner.open_portal_snapshots.insert("portal-web".to_string());
            inner.composer_target_id = Some("terminal-2".to_string());
            inner.composer_workstream = "W1".to_string();
            inner.composer_text =
                "Click @e2 \"Run Smoke Suite\" on Preview Portal and report test metrics".to_string();
            Ok(Box::new(DemoRecorderApp {
                inner,
                out_dir: out_clone,
                warmup_ticks: 0,
                frame_idx: Arc::new(AtomicUsize::new(0)),
                inflight: Arc::new(AtomicBool::new(false)),
                finished: false,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;

    Ok(())
}

fn stage_live_showcase_workspace(
    hub: &Arc<OrchestrationHub>,
    _pty: &Arc<PtyManager>,
    portals: &Arc<PortalManager>,
) -> Result<()> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let now = chrono::Utc::now().timestamp();

    let flow_md = r#"# Release Pipeline

```flow
name: release-check

on error -> escalate
on abort -> cancelled

build: Builder -> verify
verify: Reviewer (within 20m) -> approved: land | changes: build (at most 3 times, then escalate)
land: ask the person -> ship: done | revise: build (at most 2 times, then cancelled)
escalate: notify the person -> cancelled
done: end
cancelled: end
```

## build
Implement {{input}} and run workspace checks.

## verify
Verify Builder changes ({{build.output}}) and test suite.

## land
Reviewer approved release cut v0.18.26. Ready to ship?
"#;

    let mut reviewer_threads = BTreeMap::new();
    reviewer_threads.insert(
        ThreadColor::Blue,
        vec![
            ChatMessageEntry {
                id: "msg-1".to_string(),
                from_user: true,
                text: "Audit Flow engine cycle detector and Browser CDP @e snapshot safety.".to_string(),
                workstream_id: Some("W1".to_string()),
                trace_steps: Vec::new(),
                attachments: Vec::new(),
                turn_open: false,
                timestamp: now - 42,
            },
            ChatMessageEntry {
                id: "msg-2".to_string(),
                from_user: false,
                text: "Verified static cycle bounds (`at most 3 times`), password field masking on `@e` snapshots, and zero-warning release build. Marked stage `verify` -> **approved**.".to_string(),
                workstream_id: Some("W1".to_string()),
                trace_steps: vec![
                    ChatTraceStep {
                        kind: ChatProgressKind::Read {
                            path: "crates/orchestration/src/flow.rs".to_string(),
                        },
                        text: "crates/orchestration/src/flow.rs".to_string(),
                        timestamp: now - 35,
                    },
                    ChatTraceStep {
                        kind: ChatProgressKind::Read {
                            path: "crates/portals/src/browser.rs".to_string(),
                        },
                        text: "crates/portals/src/browser.rs".to_string(),
                        timestamp: now - 28,
                    },
                    ChatTraceStep {
                        kind: ChatProgressKind::Ran {
                            command: "cargo test --workspace".to_string(),
                            failed: None,
                        },
                        text: "6 passed; 0 failed".to_string(),
                        timestamp: now - 15,
                    },
                ],
                attachments: Vec::new(),
                turn_open: false,
                timestamp: now - 8,
            },
        ],
    );

    let html_file = openmao_protocol::paths::openmao_home().join("portal-preview.html");
    let raw_html = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<title>OpenMAO Spatial Portal</title>
<style>
  body { margin: 0; padding: 24px; background: #0f131c; color: #f0f4f8; font-family: -apple-system, BlinkMacSystemFont, sans-serif; }
  .badge { display: inline-block; padding: 5px 11px; border-radius: 999px; background: #163059; color: #69adff; font-size: 12px; font-weight: 700; letter-spacing: 0.04em; }
  h1 { margin: 14px 0 6px; font-size: 26px; color: #ffffff; }
  p { margin: 0 0 18px; color: #9da8b8; font-size: 14px; line-height: 1.45; }
  .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; margin-bottom: 18px; }
  .card { background: #181e2c; border: 1px solid #2b354d; border-radius: 12px; padding: 14px; }
  .k { font-size: 11px; color: #8c97a8; text-transform: uppercase; letter-spacing: 0.05em; }
  .v { font-size: 22px; font-weight: 700; margin-top: 6px; color: #31ef54; }
  .v.blue { color: #5ca4ff; }
  .actions { display: flex; gap: 10px; }
  button { background: #4685fe; color: #ffffff; border: none; border-radius: 8px; padding: 11px 18px; font-size: 14px; font-weight: 600; }
  button.sec { background: #232a3b; color: #dce3ee; border: 1px solid #39445e; }
</style>
</head>
<body>
  <span class="badge">LIVE CHROME CDP PORTAL</span>
  <h1>OpenMAO v0.18.26 Release Gate</h1>
  <p>Unified @e accessibility snapshot &amp; Grab-to-Composer visual inspection.</p>
  <div class="grid">
    <div class="card"><div class="k">Workspace Suite</div><div class="v">6 / 6 PASS</div></div>
    <div class="card"><div class="k">GPU Backend</div><div class="v blue">Apple Metal</div></div>
  </div>
  <div class="actions">
    <button>Run Smoke Suite</button>
    <button class="sec">Export @e Snapshot</button>
  </div>
</body>
</html>"#;
    std::fs::write(&html_file, raw_html)?;
    let portal_url = format!("file://{}", html_file.display());

    let mut portal_node = CanvasNode {
        id: "portal-web".to_string(),
        title: "Preview Portal (CDP)".to_string(),
        x: 990.0,
        y: 36.0,
        width: 415.0,
        height: 615.0,
        color_hex: "#20c6eb".to_string(),
        z_index: 14,
        kind: NodeKind::Portal(BrowserPortalData {
            url: portal_url.clone(),
            title: "OpenMAO Spatial Portal".to_string(),
            viewport_w: 760,
            viewport_h: 500,
            ua_preset: "desktop".to_string(),
            logs_capturing: false,
            console_logs: Vec::new(),
            last_snapshot: Vec::new(),
            last_screenshot: None,
            placed_by: Some("Lead".to_string()),
        }),
    };

    // Drive real Headless Chrome CDP to capture live webpage screenshot + @e DOM accessibility refs!
    let _ = portals.execute_portal_op(
        "navigate",
        &mut portal_node,
        &[portal_url],
        "Lead",
        "#ff7850",
        &cwd,
    );
    std::thread::sleep(std::time::Duration::from_millis(250));
    let _ = portals.execute_portal_op("snapshot", &mut portal_node, &[], "Lead", "#ff7850", &cwd);
    let _ = portals.execute_portal_op("screenshot", &mut portal_node, &[], "Lead", "#ff7850", &cwd);

    let (ws_id, cv_id) = {
        let mut nav = hub.state.write().unwrap();
        let ws = &mut nav.workspaces[0];
        ws.name = "OpenMAO Core".to_string();
        ws.folders = vec!["Platform".to_string(), "Experiments".to_string()];

        let cv = &mut ws.canvases[0];
        cv.name = "openmao".to_string();
        cv.folder = Some("Platform".to_string());
        cv.project_dir = cwd.clone();

        cv.workstreams = vec![
            Workstream {
                id: "W1".to_string(),
                title: "Spatial Metal Canvas & Flow Engine".to_string(),
                owner_agent_id: Some("terminal-2".to_string()),
                status: WorkstreamStatus::InProgress,
                summary: "All 7 crates compiled cleanly; CDP @e portal verified".to_string(),
                done_note: None,
                task_ids: vec![1],
                decisions: Vec::new(),
                created_at: now - 300,
                updated_at: now - 5,
            },
            Workstream {
                id: "W2".to_string(),
                title: "macOS Bundle & Ed25519 Artifact Signing".to_string(),
                owner_agent_id: Some("terminal-3".to_string()),
                status: WorkstreamStatus::WaitingOnYou,
                summary: "dist/OpenMAO.app signed and ready for v0.18.26 cut".to_string(),
                done_note: None,
                task_ids: Vec::new(),
                decisions: Vec::new(),
                created_at: now - 240,
                updated_at: now - 10,
            },
        ];

        cv.pending_asks = vec![PendingAsk {
            id: "P1".to_string(),
            agent_id: "terminal-1".to_string(),
            agent_name: "Lead".to_string(),
            workstream_id: Some("W2".to_string()),
            question: "Approve OpenMAO v0.18.26 macOS Metal release bundle?".to_string(),
            options: vec!["Ship v0.18.26".to_string(), "Run Extra Audit".to_string()],
            is_decision: true,
            is_blocking: false,
            state: PendingAskState::Open,
            created_at: now - 20,
            updated_at: now - 20,
        }];

        let mut stage_outputs = BTreeMap::new();
        stage_outputs.insert(
            "build".to_string(),
            "Compiled 7 workspace crates with 0 warnings.".to_string(),
        );
        stage_outputs.insert(
            "verify".to_string(),
            "6/6 unit & flow guard tests passed.".to_string(),
        );
        let mut stage_outcomes = BTreeMap::new();
        stage_outcomes.insert("verify".to_string(), "approved".to_string());

        cv.flow_runs.insert(
            "release-check".to_string(),
            vec![FlowRunRecord {
                run_id: "run-1".to_string(),
                flow_name: "release-check".to_string(),
                note_id: "note-flow".to_string(),
                input: Some("v0.18.26 Apple Metal release".to_string()),
                current_stage: "land".to_string(),
                current_task_id: None,
                state: FlowRunState::NeedsPerson,
                error_message: None,
                person_prompt: Some("Reviewer approved v0.18.26. Ship release?".to_string()),
                person_outcomes: vec!["ship".to_string(), "revise".to_string()],
                arrow_counts: BTreeMap::new(),
                stage_outputs,
                stage_outcomes,
                history: Vec::new(),
                snapshot_markdown: flow_md.to_string(),
                started_by_person: true,
                started_at: now - 60,
                finished_at: None,
            }],
        );

        let ly = &mut cv.layers[0];
        ly.status_line = Some(LayerStatusLine {
            text: "Verifying v0.18.26 release pipeline".to_string(),
            state: LayerWorkState::Working,
            progress: Some((4, 5)),
            updated_at: now,
        });
        ly.camera = CameraState {
            pan_x: 18.0,
            pan_y: 16.0,
            zoom: 0.66,
        };

        ly.nodes = vec![
            CanvasNode {
                id: "zone-core".to_string(),
                title: "MULTI-AGENT ORCHESTRATION CLUSTER".to_string(),
                x: 16.0,
                y: 14.0,
                width: 948.0,
                height: 655.0,
                color_hex: "#4685fe".to_string(),
                z_index: 0,
                kind: NodeKind::Rectangle(RectNodeData {
                    subtitle: "Graph-scoped RPC · Git Worktree Layer: Main".to_string(),
                    fill_alpha: 0.06,
                }),
            },
            CanvasNode {
                id: "terminal-1".to_string(),
                title: "Lead".to_string(),
                x: 34.0,
                y: 44.0,
                width: 435.0,
                height: 292.0,
                color_hex: "#ff7850".to_string(),
                z_index: 10,
                kind: NodeKind::Terminal(TerminalNodeData {
                    preset: AgentPreset::Custom(
                        "printf '\\033[1;36m$ mao list\\033[0m\\nYou: \\033[1;33mLead\\033[0m [Orchestrator] on openmao/Main\\n\\nConnected agents:\\n  \\033[1;34mBuilder\\033[0m  — Codex · working (3/4)\\n  \\033[1;32mReviewer\\033[0m — Claude Code · Chat (approved)\\n\\nFlow:   \\033[1;35mrelease-check\\033[0m [land -> ship|revise]\\nPortal: \\033[1;36mPreview Portal\\033[0m [@e1..@e4 ready]\\n\\n\\033[1;32mlead@openmao\\033[0m $ '; exec sleep 120"
                            .to_string(),
                    ),
                    role: Some("Orchestrator".to_string()),
                    model: Some("claude-opus-4-6".to_string()),
                    effort: Some("high".to_string()),
                    account_label: None,
                    cwd: cwd.clone(),
                    orchestrator: true,
                    lead: true,
                    lifecycle: AgentLifecycle::Running,
                    turn_state: TurnState::Working,
                    chat_mode: false,
                    active_thread: ThreadColor::Blue,
                    last_answered_thread: None,
                    threads: BTreeMap::new(),
                    acp_mode: false,
                    acp_steps: Vec::new(),
                    changed_files: Vec::new(),
                    recruited_by: None,
                    peer_token: "tok-lead-demo".to_string(),
                    provider_session_id: None,
                    active_workstream: Some("W1".to_string()),
                }),
            },
            CanvasNode {
                id: "terminal-2".to_string(),
                title: "Builder".to_string(),
                x: 515.0,
                y: 44.0,
                width: 430.0,
                height: 292.0,
                color_hex: "#4685fe".to_string(),
                z_index: 11,
                kind: NodeKind::Terminal(TerminalNodeData {
                    preset: AgentPreset::Custom(
                        "printf '\\033[1;34m$ cargo test --workspace\\033[0m\\nrunning 6 tests\\ntest flow_starter_template ... \\033[1;32mok\\033[0m\\ntest flow_cycle_bounds     ... \\033[1;32mok\\033[0m\\ntest flow_output_reach     ... \\033[1;32mok\\033[0m\\ntest flow_script_guardrail ... \\033[1;32mok\\033[0m\\ntest pack_backup_roundtrip ... \\033[1;32mok\\033[0m\\ntest satin_wcag_contrast   ... \\033[1;32mok\\033[0m\\n\\n\\033[1;32mtest result: ok. 6 passed; 0 failed\\033[0m\\n\\033[1;34mbuilder@openmao\\033[0m $ '; exec sleep 120"
                            .to_string(),
                    ),
                    role: Some("Builder".to_string()),
                    model: Some("gpt-5.3-codex".to_string()),
                    effort: Some("high".to_string()),
                    account_label: None,
                    cwd: cwd.clone(),
                    orchestrator: false,
                    lead: false,
                    lifecycle: AgentLifecycle::Running,
                    turn_state: TurnState::Working,
                    chat_mode: false,
                    active_thread: ThreadColor::Green,
                    last_answered_thread: None,
                    threads: BTreeMap::new(),
                    acp_mode: false,
                    acp_steps: Vec::new(),
                    changed_files: vec![
                        "crates/orchestration/src/flow.rs".to_string(),
                        "crates/portals/src/browser.rs".to_string(),
                    ],
                    recruited_by: Some("Lead".to_string()),
                    peer_token: "tok-builder-demo".to_string(),
                    provider_session_id: None,
                    active_workstream: Some("W1".to_string()),
                }),
            },
            CanvasNode {
                id: "terminal-3".to_string(),
                title: "Reviewer".to_string(),
                x: 34.0,
                y: 365.0,
                width: 435.0,
                height: 288.0,
                color_hex: "#31ef54".to_string(),
                z_index: 12,
                kind: NodeKind::Terminal(TerminalNodeData {
                    preset: AgentPreset::ClaudeCode,
                    role: Some("Reviewer".to_string()),
                    model: Some("claude-sonnet-4-6".to_string()),
                    effort: None,
                    account_label: None,
                    cwd: cwd.clone(),
                    orchestrator: false,
                    lead: false,
                    lifecycle: AgentLifecycle::Running,
                    turn_state: TurnState::Done,
                    chat_mode: true,
                    active_thread: ThreadColor::Blue,
                    last_answered_thread: Some(ThreadColor::Blue),
                    threads: reviewer_threads,
                    acp_mode: false,
                    acp_steps: Vec::new(),
                    changed_files: Vec::new(),
                    recruited_by: Some("Lead".to_string()),
                    peer_token: "tok-reviewer-demo".to_string(),
                    provider_session_id: None,
                    active_workstream: Some("W1".to_string()),
                }),
            },
            CanvasNode {
                id: "note-flow".to_string(),
                title: "Release Pipeline".to_string(),
                x: 515.0,
                y: 365.0,
                width: 430.0,
                height: 288.0,
                color_hex: "#8351fc".to_string(),
                z_index: 13,
                kind: NodeKind::Note(NoteNodeData {
                    content: flow_md.to_string(),
                    locked: true,
                    binder_id: None,
                }),
            },
            portal_node,
        ];

        ly.edges = vec![
            CanvasEdge {
                id: "e-1".to_string(),
                from_id: "terminal-1".to_string(),
                to_id: "terminal-2".to_string(),
                cross_target: None,
            },
            CanvasEdge {
                id: "e-2".to_string(),
                from_id: "terminal-1".to_string(),
                to_id: "terminal-3".to_string(),
                cross_target: None,
            },
            CanvasEdge {
                id: "e-3".to_string(),
                from_id: "terminal-2".to_string(),
                to_id: "note-flow".to_string(),
                cross_target: None,
            },
            CanvasEdge {
                id: "e-4".to_string(),
                from_id: "terminal-2".to_string(),
                to_id: "portal-web".to_string(),
                cross_target: None,
            },
        ];

        // Extra Git Worktree feature layers in the Left Navigator tree
        let mut feat_layer = ly.clone();
        feat_layer.id = "layer-feat-portals".to_string();
        feat_layer.name = "feat-portals".to_string();
        feat_layer.branch = "feat/cdp-portals".to_string();
        feat_layer.status_line = Some(LayerStatusLine {
            text: "CDP + iOS Simulator @e refs".to_string(),
            state: LayerWorkState::Review,
            progress: Some((5, 5)),
            updated_at: now,
        });
        cv.layers.push(feat_layer);

        (ws.id.clone(), cv.id.clone())
    };

    // Active delivered task so Lead -> Builder cubic Bezier wire visibly animates task pulses!
    hub.tasks.write().unwrap().insert(
        1,
        TaskRecord {
            id: 1,
            canvas_id: cv_id.clone(),
            layer_name: "Main".to_string(),
            sender_id: "terminal-1".to_string(),
            sender_name: "Lead".to_string(),
            recipient_id: "terminal-2".to_string(),
            recipient_name: "Builder".to_string(),
            workstream_id: Some("W1".to_string()),
            prompt: "Run workspace unit suite & verify Browser CDP @e snapshot".to_string(),
            state: TaskState::Delivered,
            waiting_for_wake: false,
            progress: Some(TaskProgress {
                done: 3,
                total: 4,
                title: Some("Verify Portal & Flow".to_string()),
                now: Some("Checking @e2 button".to_string()),
            }),
            allowed_outcomes: Vec::new(),
            chosen_outcome: None,
            flow_name: None,
            flow_run_id: None,
            flow_stage: None,
            result: None,
            result_unread: false,
            pasted_to_pty: true,
            created_at: now - 30,
            updated_at: now - 2,
        },
    );

    // Boot live PTY terminals for Lead and Builder!
    let _ = hub.boot_terminal_node(&ws_id, &cv_id, "Main", "terminal-1");
    let _ = hub.boot_terminal_node(&ws_id, &cv_id, "Main", "terminal-2");
    std::thread::sleep(std::time::Duration::from_millis(500));

    Ok(())
}

struct DemoRecorderApp {
    inner: OpenMaoGuiApp,
    out_dir: PathBuf,
    warmup_ticks: usize,
    frame_idx: Arc<AtomicUsize>,
    inflight: Arc<AtomicBool>,
    finished: bool,
}

fn smoothstep(t: f32) -> f32 {
    let c = t.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * smoothstep(t)
}

impl DemoRecorderApp {
    fn apply_choreography(&mut self, f: usize) {
        let zoom: f32;
        let pan_x: f32;
        let pan_y: f32;
        let mut theme = RoomMode::Dark;

        if f < 48 {
            // Scene 1 (0.0s - 2.0s): Full Spatial Multi-Agent Canvas (Satin Dark)
            let t = f as f32 / 47.0;
            zoom = lerp(0.65, 0.70, t);
            pan_x = lerp(18.0, -32.0, t);
            pan_y = lerp(14.0, 8.0, t);
            self.inner.modal = ActiveModal::None;
            self.inner.selected_node_id = Some("terminal-1".to_string());
            if f == 4 {
                self.inner.toast(
                    "Orchestrator active · 3 connected agents · Flow `release-check` awaiting approval",
                );
            }
        } else if f < 96 {
            // Scene 2 (2.0s - 4.0s): Focus on Flow Pipeline & Live Chrome CDP @e Portal
            let t = (f - 48) as f32 / 47.0;
            zoom = lerp(0.70, 0.86, (t * 1.5).min(1.0));
            pan_x = lerp(-32.0, -390.0, (t * 1.4).min(1.0));
            pan_y = lerp(8.0, -18.0, (t * 1.4).min(1.0));
            self.inner.modal = ActiveModal::None;
            self.inner.selected_node_id = Some("portal-web".to_string());
            if f == 50 {
                self.inner.toast(
                    "Live Chrome CDP Portal: @e1..@e5 accessibility refs + Release Flow Gate",
                );
            }
        } else if f < 114 {
            // Scene 3a (4.0s - 4.75s): Command Palette (Cmd+K)
            zoom = 0.72;
            pan_x = -80.0;
            pan_y = 10.0;
            self.inner.notice_banner = None;
            self.inner.modal = ActiveModal::CommandPalette;
            self.inner.palette_query = "layer".to_string();
        } else if f < 132 {
            // Scene 3b (4.75s - 5.5s): Mobile Companion Ed25519 QR Pairing Modal
            zoom = 0.72;
            pan_x = -80.0;
            pan_y = 10.0;
            self.inner.modal = ActiveModal::CompanionQr;
        } else if f < 162 {
            // Scene 4 (5.5s - 6.75s): Semantic Bird's-Eye Architectural Zoom (< 0.42x)
            self.inner.modal = ActiveModal::None;
            let t = (f - 132) as f32 / 29.0;
            if t < 0.65 {
                let k = t / 0.65;
                zoom = lerp(0.72, 0.36, k);
                pan_x = lerp(-80.0, 190.0, k);
                pan_y = lerp(10.0, 120.0, k);
            } else {
                let k = (t - 0.65) / 0.35;
                zoom = lerp(0.36, 0.68, k);
                pan_x = lerp(190.0, 12.0, k);
                pan_y = lerp(120.0, 14.0, k);
            }
            if f == 134 {
                self.inner
                    .toast("Semantic Bird's-Eye Overview (< 0.42x) + Spatial Minimap HUD");
            }
        } else {
            // Scene 5 (6.75s - 8.0s): Satin Light Room Theme (WCAG 4.5:1 AA)
            self.inner.modal = ActiveModal::None;
            theme = RoomMode::Light;
            let t = (f - 162) as f32 / 29.0;
            zoom = lerp(0.68, 0.70, t);
            pan_x = lerp(12.0, -24.0, t);
            pan_y = 14.0;
            if f == 163 {
                self.inner
                    .toast("Satin Light Room · WCAG AA 4.5:1 contrast across all 14 node kinds");
            }
        }

        self.inner.hub.settings.write().unwrap().theme_mode = theme;
        {
            let mut nav = self.inner.hub.state.write().unwrap();
            if let Some(ly) = nav
                .workspaces
                .get_mut(0)
                .and_then(|w| w.canvases.get_mut(0))
                .and_then(|c| c.layers.get_mut(0))
            {
                ly.camera.zoom = zoom;
                ly.camera.pan_x = pan_x;
                ly.camera.pan_y = pan_y;
            }
        }
    }
}

impl eframe::App for DemoRecorderApp {
    fn ui(&mut self, root_ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = root_ui.ctx().clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();

        if self.finished {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        let current_f = self.frame_idx.load(Ordering::SeqCst);
        if current_f >= TOTAL_FRAMES {
            self.finished = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.apply_choreography(current_f);
        self.inner.ui(root_ui, frame);

        // Allow 6 initial warmup frames for textures & fonts to settle on Metal GPU
        if self.warmup_ticks < 6 {
            self.warmup_ticks += 1;
            return;
        }

        if !self.inflight.swap(true, Ordering::SeqCst) {
            let out_dir = self.out_dir.clone();
            let idx_cell = self.frame_idx.clone();
            let inflight_cell = self.inflight.clone();
            ctx.request_screenshot(move |color_img| {
                let f = idx_cell.load(Ordering::SeqCst);
                if f < TOTAL_FRAMES {
                    let frame_path = out_dir.join("frames").join(format!("frame_{f:04}.png"));
                    let _ = save_color_image_png(&color_img, &frame_path);

                    // Save crisp named hero screenshots at peak frames of each scene!
                    let hero_name = match f {
                        24 => Some("01-spatial-canvas-dark.png"),
                        78 => Some("02-flow-and-cdp-portal.png"),
                        106 => Some("03-command-palette.png"),
                        124 => Some("04-mobile-companion-qr.png"),
                        146 => Some("05-semantic-zoom-overview.png"),
                        180 => Some("06-satin-light-theme.png"),
                        _ => None,
                    };
                    if let Some(name) = hero_name {
                        let _ = std::fs::copy(&frame_path, out_dir.join(name));
                    }
                    idx_cell.store(f + 1, Ordering::SeqCst);
                }
                inflight_cell.store(false, Ordering::SeqCst);
            });
        }
    }
}

fn save_color_image_png(img: &egui::ColorImage, path: &Path) -> Result<()> {
    let w = img.width() as u32;
    let h = img.height() as u32;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for px in img.pixels() {
        let [r, g, b, a] = px.to_srgba_unmultiplied();
        rgba.push(r);
        rgba.push(g);
        rgba.push(b);
        rgba.push(a);
    }
    let buf: image::RgbaImage = image::ImageBuffer::from_raw(w, h, rgba)
        .ok_or_else(|| anyhow::anyhow!("invalid screenshot dimensions"))?;
    buf.save(path)?;
    Ok(())
}
