use crate::gui::{ActiveModal, CanvasTool, OpenMaoGuiApp};
use eframe::egui;
use openmao_orchestration::flow::starter_flow_markdown;
use openmao_orchestration::layer::{create_git_worktree, merge_layer_branch, slugify_branch};
use openmao_orchestration::pack::{
    create_workspace_backup, list_workspace_backups, restore_workspace_backup,
};
use openmao_orchestration::routine::{compute_next_fire_timestamp, parse_interval_seconds};
use openmao_protocol::model::*;
use openmao_protocol::paths::expand_tilde;
use openmao_protocol::theme::{RoomMode, SatinRoomColors, ThreadColor};
use std::collections::BTreeMap;
use std::path::PathBuf;

impl OpenMaoGuiApp {
    pub fn spawn_canvas_node(&mut self, title: &str, w: f32, h: f32, color: &str, kind: NodeKind) {
        let mut boot_info = None;
        let new_id = {
            let mut nav = self.hub.state.write().unwrap();
            let seq = nav.next_node_seq;
            nav.next_node_seq += 1;
            let prefix = match &kind {
                NodeKind::Terminal(_) => "terminal",
                NodeKind::Note(_) => "note",
                NodeKind::Binder(_) => "binder",
                NodeKind::Portal(_) | NodeKind::HostedApp(_) | NodeKind::Device(_) => "portal",
                NodeKind::Changes(_) => "changes",
                NodeKind::FileTree(_) => "tree",
                NodeKind::ProjectFile(_) => "file",
                NodeKind::Team(_) => "team",
                _ => "shape",
            };
            let id = format!("{prefix}-{seq}");
            let wid = nav.active_workspace_id.clone();
            let cid = nav.active_canvas_id.clone();
            let lname = nav.active_layer_name.clone();
            if let Some(ly) = nav
                .workspaces
                .iter_mut()
                .find(|ws| ws.id == wid)
                .and_then(|ws| ws.canvases.iter_mut().find(|cv| cv.id == cid))
                .and_then(|cv| cv.layers.iter_mut().find(|l| l.name == lname))
            {
                let idx = ly.nodes.len() as f32;
                let world_x = (-ly.camera.pan_x / ly.camera.zoom) + 120.0 + (idx % 4.0) * 60.0;
                let world_y = (-ly.camera.pan_y / ly.camera.zoom) + 100.0 + (idx % 4.0) * 50.0;
                if matches!(kind, NodeKind::Terminal(_)) {
                    boot_info = Some((wid, cid, lname, id.clone()));
                }
                ly.nodes.push(CanvasNode {
                    id: id.clone(),
                    title: title.to_string(),
                    x: world_x,
                    y: world_y,
                    width: w,
                    height: h,
                    color_hex: color.to_string(),
                    z_index: 30 + (seq as i32),
                    kind,
                });
            }
            id
        };
        if let Some((wid, cid, lname, tid)) = boot_info {
            let _ = self.hub.boot_terminal_node(&wid, &cid, &lname, &tid);
            self.focused_terminal_id = Some(tid.clone());
            self.composer_target_id = Some(tid);
        }
        self.selected_node_id = Some(new_id);
        self.hub.persist();
    }

    pub fn add_quick_terminal(&mut self, preset: AgentPreset, role: Option<&str>) {
        let cwd = {
            let nav = self.hub.state.read().unwrap();
            nav.workspaces
                .iter()
                .find(|w| w.id == nav.active_workspace_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == nav.active_canvas_id))
                .and_then(|c| c.layers.iter().find(|l| l.name == nav.active_layer_name))
                .map(|l| l.worktree_path.clone())
                .unwrap_or_else(|| PathBuf::from("."))
        };
        let mut threads = BTreeMap::new();
        for c in ThreadColor::ALL {
            threads.insert(c, Vec::new());
        }
        let label = preset.label();
        let color = preset.accent_hex().to_string();
        self.spawn_canvas_node(
            &label,
            550.0,
            380.0,
            &color,
            NodeKind::Terminal(TerminalNodeData {
                preset,
                role: role.map(|s| s.to_string()),
                model: None,
                effort: None,
                account_label: None,
                cwd,
                orchestrator: false,
                lead: false,
                lifecycle: AgentLifecycle::Running,
                turn_state: TurnState::Idle,
                chat_mode: false,
                active_thread: ThreadColor::Blue,
                last_answered_thread: None,
                threads,
                acp_mode: false,
                acp_steps: Vec::new(),
                changed_files: Vec::new(),
                recruited_by: None,
                peer_token: uuid::Uuid::new_v4().to_string(),
                provider_session_id: None,
                active_workstream: None,
            }),
        );
    }

    pub fn render_top_spatial_bar(
        &mut self,
        root_ui: &mut egui::Ui,
        _ctx: &egui::Context,
        c: &SatinRoomColors,
    ) {
        let bar_bg = egui::Color32::from_rgb(c.surface_bar[0], c.surface_bar[1], c.surface_bar[2]);
        let border = egui::Color32::from_rgba_unmultiplied(
            c.border_subtle[0],
            c.border_subtle[1],
            c.border_subtle[2],
            c.border_subtle[3],
        );

        let (breadcrumb, open_asks_count, zoom) = {
            let nav = self.hub.state.read().unwrap();
            let ws = nav
                .workspaces
                .iter()
                .find(|w| w.id == nav.active_workspace_id);
            let cv = ws.and_then(|w| w.canvases.iter().find(|c| c.id == nav.active_canvas_id));
            let ly = cv.and_then(|c| c.layers.iter().find(|l| l.name == nav.active_layer_name));
            let bc = format!(
                "{}  /  {}  /  {}",
                ws.map(|w| w.name.as_str()).unwrap_or("Workspace"),
                cv.map(|c| c.name.as_str()).unwrap_or("Canvas"),
                ly.map(|l| l.name.as_str()).unwrap_or("Main")
            );
            let asks = cv
                .map(|c| c.pending_asks.iter().filter(|a| a.state.is_open()).count())
                .unwrap_or(0);
            let z = ly.map(|l| l.camera.zoom).unwrap_or(1.0);
            (bc, asks, z)
        };

        egui::Panel::top("openmao_top_bar")
            .exact_size(46.0)
            .frame(
                egui::Frame::NONE
                    .fill(bar_bg)
                    .inner_margin(egui::Margin::symmetric(14, 7))
                    .stroke(egui::Stroke::new(1.0, border)),
            )
            .show(root_ui, |ui| {
                ui.horizontal_centered(|ui| {
                    if ui
                        .selectable_label(self.show_left_sidebar, "☰")
                        .on_hover_text("Toggle Navigator Sidebar (⌘B)")
                        .clicked()
                    {
                        self.show_left_sidebar = !self.show_left_sidebar;
                    }
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("OpenMAO")
                            .strong()
                            .size(15.0)
                            .color(egui::Color32::from_rgb(
                                c.accent_blue[0],
                                c.accent_blue[1],
                                c.accent_blue[2],
                            )),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(&breadcrumb)
                            .size(12.5)
                            .color(egui::Color32::from_rgb(
                                c.ink_secondary[0],
                                c.ink_secondary[1],
                                c.ink_secondary[2],
                            )),
                    );
                    ui.separator();

                    // Tool mode pills
                    for (t, label) in [
                        (CanvasTool::Select, "↖ Select"),
                        (CanvasTool::Pan, "Pan"),
                        (CanvasTool::Connect, "Wire"),
                        (CanvasTool::DrawStroke, "Draw"),
                        (CanvasTool::GrabPortal, "Grab"),
                    ] {
                        if ui.selectable_label(self.tool == t, label).clicked() {
                            self.tool = t;
                        }
                    }

                    ui.separator();

                    // Add Agent Menu
                    ui.menu_button("+ Agent", |ui| {
                        for preset_label in AgentPreset::BUILTIN_LABELS {
                            if ui.button(*preset_label).clicked() {
                                if let Some(ap) = AgentPreset::from_label(preset_label) {
                                    self.add_quick_terminal(ap, Some("Builder"));
                                }
                                ui.close();
                            }
                        }
                    });

                    // Add Node Menu (All 14 Node Kinds!)
                    ui.menu_button("+ Node", |ui| {
                        if ui.button("📝 Markdown Note").clicked() {
                            self.spawn_canvas_node(
                                "Scratchpad",
                                400.0,
                                280.0,
                                "#4685fe",
                                NodeKind::Note(NoteNodeData {
                                    content: "# Notes\n\nWrite shared context here.\n".to_string(),
                                    locked: false,
                                    binder_id: None,
                                }),
                            );
                            ui.close();
                        }
                        if ui.button("🔀 Flow Pipeline Note").clicked() {
                            self.spawn_canvas_node(
                                "Pipeline Flow",
                                440.0,
                                300.0,
                                "#8351fc",
                                NodeKind::Note(NoteNodeData {
                                    content: starter_flow_markdown(Some("Pipeline Flow")),
                                    locked: false,
                                    binder_id: None,
                                }),
                            );
                            ui.close();
                        }
                        if ui.button("🗂 Note Binder Stack").clicked() {
                            self.spawn_canvas_node(
                                "Specs Binder",
                                430.0,
                                300.0,
                                "#4685fe",
                                NodeKind::Binder(BinderNodeData {
                                    note_ids: Vec::new(),
                                    active_note_id: None,
                                }),
                            );
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("🌐 Browser Portal (CDP)").clicked() {
                            self.spawn_canvas_node(
                                "Preview",
                                540.0,
                                390.0,
                                "#20c6eb",
                                NodeKind::Portal(BrowserPortalData {
                                    url: "https://example.com".to_string(),
                                    title: "Example".to_string(),
                                    viewport_w: 1280,
                                    viewport_h: 800,
                                    ua_preset: "desktop".to_string(),
                                    logs_capturing: false,
                                    console_logs: Vec::new(),
                                    last_snapshot: Vec::new(),
                                    last_screenshot: None,
                                    placed_by: None,
                                }),
                            );
                            ui.close();
                        }
                        if ui.button("🖥 Hosted Desktop App").clicked() {
                            self.spawn_canvas_node(
                                "Calculator",
                                500.0,
                                370.0,
                                "#febb34",
                                NodeKind::HostedApp(HostedAppData {
                                    program: "Calculator.app".to_string(),
                                    args: Vec::new(),
                                    desktop_id: Some("macos.calculator.desktop".to_string()),
                                    cwd: PathBuf::from("/Applications"),
                                    window_title: "Calculator".to_string(),
                                    screen_w: 800,
                                    screen_h: 600,
                                    state: HostedAppState::NotStarted,
                                    pid: None,
                                    last_snapshot: Vec::new(),
                                    last_screenshot: None,
                                    agent_pointers: Vec::new(),
                                    placed_by: None,
                                }),
                            );
                            ui.close();
                        }
                        if ui.button("📱 Mobile Device / Simulator").clicked() {
                            self.spawn_canvas_node(
                                "Simulator",
                                330.0,
                                600.0,
                                "#0df1b7",
                                NodeKind::Device(DevicePortalData {
                                    device_id: "booted".to_string(),
                                    platform: DevicePlatform::IosSimulator,
                                    model_name: "iPhone Simulator".to_string(),
                                    os_version: "iOS".to_string(),
                                    screen_w: 1179,
                                    screen_h: 2556,
                                    booted: true,
                                    booted_by_mao: false,
                                    orientation: "portrait".to_string(),
                                    active_app: None,
                                    ax_agent_port: None,
                                    last_snapshot: Vec::new(),
                                    last_screenshot: None,
                                    placed_by: None,
                                }),
                            );
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("🌲 Project File Tree").clicked() {
                            self.spawn_canvas_node(
                                "Project Files",
                                340.0,
                                400.0,
                                "#b6e833",
                                NodeKind::FileTree(FileTreeNodeData {
                                    root_subpath: String::new(),
                                    show_hidden: false,
                                    filter: String::new(),
                                }),
                            );
                            ui.close();
                        }
                        if ui.button("🔀 Git Changes & Diff").clicked() {
                            self.spawn_canvas_node(
                                "Git Changes",
                                480.0,
                                350.0,
                                "#20c6eb",
                                NodeKind::Changes(ChangesNodeData {
                                    selected_file: None,
                                    commit_message: String::new(),
                                    review_comments: Vec::new(),
                                }),
                            );
                            ui.close();
                        }
                        if ui.button("👥 Team & Workstreams").clicked() {
                            self.spawn_canvas_node(
                                "Team Matrix",
                                460.0,
                                310.0,
                                "#e043e3",
                                NodeKind::Team(TeamNodeData {
                                    filter_workstream: None,
                                }),
                            );
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("▭ Spatial Zone Frame").clicked() {
                            self.spawn_canvas_node(
                                "Backend Zone",
                                680.0,
                                460.0,
                                "#4685fe",
                                NodeKind::Rectangle(RectNodeData {
                                    subtitle: "Core services & reviewers".to_string(),
                                    fill_alpha: 0.08,
                                }),
                            );
                            ui.close();
                        }
                        if ui.button("🔤 Section Label").clicked() {
                            self.spawn_canvas_node(
                                "Architecture Stage",
                                280.0,
                                64.0,
                                "#ffffff",
                                NodeKind::Label(LabelNodeData { font_size: 24.0 }),
                            );
                            ui.close();
                        }
                        if ui.button("💬 Text Block").clicked() {
                            self.spawn_canvas_node(
                                "Callout",
                                300.0,
                                120.0,
                                "#febb34",
                                NodeKind::TextBlock(TextBlockNodeData {
                                    text: "Spatial canvas annotation".to_string(),
                                }),
                            );
                            ui.close();
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let asks_label = if open_asks_count > 0 {
                            format!("Needs You ({open_asks_count})")
                        } else {
                            "Rail".to_string()
                        };
                        if ui
                            .selectable_label(self.show_right_rail, asks_label)
                            .on_hover_text("Toggle Attention Rail (⌘J)")
                            .clicked()
                        {
                            self.show_right_rail = !self.show_right_rail;
                        }
                        if ui.button("Settings").on_hover_text("Settings & Theme (⌘,)").clicked() {
                            self.modal = ActiveModal::Settings;
                        }
                        if ui.button("Companion").clicked() {
                            self.modal = ActiveModal::CompanionQr;
                        }
                        if ui.button("Packs").clicked() {
                            self.modal = ActiveModal::Packs;
                        }
                        if ui.button("Routines").clicked() {
                            self.modal = ActiveModal::Routines;
                        }
                        if ui.button("Agents").clicked() {
                            self.modal = ActiveModal::AgentAccounts;
                        }
                        if ui.button("⌘K").on_hover_text("Command Palette").clicked() {
                            self.palette_query.clear();
                            self.modal = ActiveModal::CommandPalette;
                        }
                        ui.separator();
                        if ui.small_button("+").on_hover_text("Zoom in (⌘+)").clicked() {
                            self.set_active_zoom((zoom * 1.18).clamp(0.18, 2.5));
                        }
                        if ui
                            .small_button(format!("{:.0}%", zoom * 100.0))
                            .on_hover_text("Click to reset zoom to 100% (⌘0); < 42% enters Semantic Overview")
                            .clicked()
                        {
                            self.set_active_zoom(1.0);
                        }
                        if ui.small_button("−").on_hover_text("Zoom out (⌘-)").clicked() {
                            self.set_active_zoom((zoom / 1.18).clamp(0.18, 2.5));
                        }
                    });
                });
            });
    }

    pub fn render_left_navigator_sidebar(
        &mut self,
        root_ui: &mut egui::Ui,
        _ctx: &egui::Context,
        c: &SatinRoomColors,
    ) {
        let bg = egui::Color32::from_rgb(
            c.surface_sidebar[0],
            c.surface_sidebar[1],
            c.surface_sidebar[2],
        );
        let border = egui::Color32::from_rgba_unmultiplied(
            c.border_subtle[0],
            c.border_subtle[1],
            c.border_subtle[2],
            c.border_subtle[3],
        );

        let nav_snapshot = self.hub.state.read().unwrap().clone();
        let mut switch_target: Option<(String, String, String)> = None;
        let mut merge_layer_req: Option<(PathBuf, PathBuf, String, String, bool)> = None;

        egui::Panel::left("openmao_navigator_sidebar")
            .default_size(245.0)
            .min_size(200.0)
            .frame(
                egui::Frame::NONE
                    .fill(bg)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .stroke(egui::Stroke::new(1.0, border)),
            )
            .show(root_ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("TREE").size(11.0).strong().color(
                        egui::Color32::from_rgb(
                            c.ink_tertiary[0],
                            c.ink_tertiary[1],
                            c.ink_tertiary[2],
                        ),
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("+Layer").clicked() {
                            self.modal = ActiveModal::NewLayer;
                        }
                        if ui.small_button("+Canvas").clicked() {
                            self.modal = ActiveModal::NewCanvas;
                        }
                        if ui.small_button("+WS").on_hover_text("New Workspace").clicked() {
                            self.modal = ActiveModal::NewWorkspace;
                        }
                    });
                });
                ui.add_space(6.0);

                let ink_primary =
                    egui::Color32::from_rgb(c.ink_primary[0], c.ink_primary[1], c.ink_primary[2]);
                let ink_sec = egui::Color32::from_rgb(
                    c.ink_secondary[0],
                    c.ink_secondary[1],
                    c.ink_secondary[2],
                );
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for ws in &nav_snapshot.workspaces {
                        egui::CollapsingHeader::new(
                            egui::RichText::new(&ws.name)
                                .strong()
                                .size(13.0)
                                .color(ink_primary),
                        )
                        .default_open(true)
                        .show(ui, |ui| {
                            for cv in &ws.canvases {
                                let is_active_cv = cv.id == nav_snapshot.active_canvas_id;
                                let folder_tag = cv
                                    .folder
                                    .as_ref()
                                    .map(|f| format!("{f} / "))
                                    .unwrap_or_default();
                                ui.label(
                                    egui::RichText::new(format!("▸ {folder_tag}{}", cv.name))
                                        .size(12.0)
                                        .strong()
                                        .color(ink_sec),
                                );
                                ui.indent(&cv.id, |ui| {
                                    for ly in &cv.layers {
                                        let selected =
                                            is_active_cv && ly.name == nav_snapshot.active_layer_name;
                                        let badge = match ly.lifecycle {
                                            LayerLifecycle::Available => "●",
                                            LayerLifecycle::Merged => "✓",
                                            LayerLifecycle::Archived => "◌",
                                            LayerLifecycle::Failed => "✕",
                                            LayerLifecycle::Provisioning => "…",
                                        };
                                        ui.horizontal(|ui| {
                                            if ui
                                                .selectable_label(
                                                    selected,
                                                    format!(
                                                        "{badge} {} ({})",
                                                        ly.name, ly.branch
                                                    ),
                                                )
                                                .clicked()
                                            {
                                                switch_target = Some((
                                                    ws.id.clone(),
                                                    cv.id.clone(),
                                                    ly.name.clone(),
                                                ));
                                            }
                                            if ly.name != "Main"
                                                && ly.lifecycle == LayerLifecycle::Available
                                            {
                                                if ui
                                                    .small_button("⤵")
                                                    .on_hover_text("Merge layer into Main")
                                                    .clicked()
                                                {
                                                    merge_layer_req = Some((
                                                        cv.project_dir.clone(),
                                                        ly.worktree_path.clone(),
                                                        ly.branch.clone(),
                                                        ly.name.clone(),
                                                        false,
                                                    ));
                                                }
                                            }
                                        });
                                        if let Some(ref st) = ly.status_line {
                                            let prog = st
                                                .progress
                                                .map(|(a, b)| format!(" {a}/{b}"))
                                                .unwrap_or_default();
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "   [{}]{prog} {}",
                                                    st.state.as_str(),
                                                    st.text
                                                ))
                                                .size(11.0)
                                                .color(egui::Color32::from_rgb(
                                                    c.ink_secondary[0],
                                                    c.ink_secondary[1],
                                                    c.ink_secondary[2],
                                                )),
                                            );
                                        }
                                    }
                                });
                                ui.add_space(4.0);
                            }
                        });
                    }
                });

                ui.separator();
                ui.horizontal(|ui| {
                    if ui.small_button("😴 Sleep All").clicked() {
                        let cid = nav_snapshot.active_canvas_id.clone();
                        if let Ok(m) = self.hub.set_canvas_agents_sleep(&cid, true, true, None) {
                            self.toast(m);
                        }
                    }
                    if ui.small_button("⚡ Wake All").clicked() {
                        let cid = nav_snapshot.active_canvas_id.clone();
                        if let Ok(m) = self.hub.set_canvas_agents_sleep(&cid, false, false, None) {
                            self.toast(m);
                        }
                    }
                });
            });

        if let Some((wid, cid, lname)) = switch_target {
            let mut nav = self.hub.state.write().unwrap();
            nav.active_workspace_id = wid;
            nav.active_canvas_id = cid.clone();
            nav.active_layer_name = lname.clone();
            for ws in &mut nav.workspaces {
                for cv in &mut ws.canvases {
                    if cv.id == cid {
                        for ly in &mut cv.layers {
                            if ly.name == lname {
                                ly.opened_this_session = true;
                            }
                        }
                    }
                }
            }
            drop(nav);
            self.hub.persist();
        }

        if let Some((main_repo, wt, branch, lname, dry)) = merge_layer_req {
            match merge_layer_branch(&main_repo, &wt, &branch, None, dry) {
                Ok(msg) => self.toast(format!("{lname}: {msg}")),
                Err(e) => self.toast(format!("Merge refused: {e}")),
            }
        }
    }

    pub fn render_right_attention_rail(
        &mut self,
        root_ui: &mut egui::Ui,
        _ctx: &egui::Context,
        c: &SatinRoomColors,
    ) {
        let bg = egui::Color32::from_rgb(c.surface_rail[0], c.surface_rail[1], c.surface_rail[2]);
        let border = egui::Color32::from_rgba_unmultiplied(
            c.border_subtle[0],
            c.border_subtle[1],
            c.border_subtle[2],
            c.border_subtle[3],
        );

        let (pending_asks, workstreams) = {
            let nav = self.hub.state.read().unwrap();
            let cv = nav
                .workspaces
                .iter()
                .find(|w| w.id == nav.active_workspace_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == nav.active_canvas_id));
            (
                cv.map(|c| c.pending_asks.clone()).unwrap_or_default(),
                cv.map(|c| c.workstreams.clone()).unwrap_or_default(),
            )
        };
        let tasks_snapshot: Vec<TaskRecord> = self
            .hub
            .tasks
            .read()
            .unwrap()
            .values()
            .rev()
            .take(15)
            .cloned()
            .collect();

        let mut ask_actions: Vec<(String, Option<String>, bool)> = Vec::new();

        egui::Panel::right("openmao_attention_rail")
            .default_size(275.0)
            .min_size(230.0)
            .frame(
                egui::Frame::NONE
                    .fill(bg)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .stroke(egui::Stroke::new(1.0, border)),
            )
            .show(root_ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.label(egui::RichText::new("NEEDS YOU").size(11.0).strong().color(
                        egui::Color32::from_rgb(
                            c.semantic_waiting[0],
                            c.semantic_waiting[1],
                            c.semantic_waiting[2],
                        ),
                    ));
                    ui.add_space(4.0);

                    let open_asks: Vec<_> = pending_asks
                        .iter()
                        .filter(|a| a.state.is_open())
                        .collect();
                    if open_asks.is_empty() {
                        ui.label(
                            egui::RichText::new("No pending agent questions (`mao ask-person`).")
                                .size(11.5)
                                .color(egui::Color32::from_rgb(
                                    c.ink_tertiary[0],
                                    c.ink_tertiary[1],
                                    c.ink_tertiary[2],
                                )),
                        );
                    } else {
                        for ask in open_asks {
                            egui::Frame::NONE
                                .fill(egui::Color32::from_rgb(
                                    c.surface_card[0],
                                    c.surface_card[1],
                                    c.surface_card[2],
                                ))
                                .corner_radius(egui::CornerRadius::same(12))
                                .inner_margin(egui::Margin::same(10))
                                .stroke(egui::Stroke::new(
                                    1.0,
                                    egui::Color32::from_rgb(
                                        c.semantic_waiting[0],
                                        c.semantic_waiting[1],
                                        c.semantic_waiting[2],
                                    ),
                                ))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.strong(format!("{} · {}", ask.id, ask.agent_name));
                                        if ask.is_decision {
                                            ui.label(
                                                egui::RichText::new("decision")
                                                    .size(10.5)
                                                    .color(egui::Color32::from_rgb(
                                                        c.accent_blue[0],
                                                        c.accent_blue[1],
                                                        c.accent_blue[2],
                                                    )),
                                            );
                                        }
                                    });
                                    ui.label(&ask.question);
                                    if !ask.options.is_empty() {
                                        ui.horizontal_wrapped(|ui| {
                                            for opt in &ask.options {
                                                if ui.button(opt).clicked() {
                                                    ask_actions.push((
                                                        ask.id.clone(),
                                                        Some(opt.clone()),
                                                        false,
                                                    ));
                                                }
                                            }
                                        });
                                    }
                                    let buf = self
                                        .ask_reply_buffers
                                        .entry(ask.id.clone())
                                        .or_default();
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(buf)
                                                .desired_width(140.0)
                                                .hint_text("Reply..."),
                                        );
                                        if ui.small_button("Send").clicked() && !buf.trim().is_empty()
                                        {
                                            ask_actions.push((
                                                ask.id.clone(),
                                                Some(buf.trim().to_string()),
                                                false,
                                            ));
                                        }
                                        if ui.small_button("✕").on_hover_text("Dismiss").clicked() {
                                            ask_actions.push((ask.id.clone(), None, true));
                                        }
                                    });
                                });
                            ui.add_space(6.0);
                        }
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.label(
                        egui::RichText::new("WORKSTREAMS")
                            .size(11.0)
                            .strong()
                            .color(egui::Color32::from_rgb(
                                c.ink_tertiary[0],
                                c.ink_tertiary[1],
                                c.ink_tertiary[2],
                            )),
                    );
                    ui.add_space(4.0);
                    for w in &workstreams {
                        egui::Frame::NONE
                            .fill(egui::Color32::from_rgb(
                                c.surface_card[0],
                                c.surface_card[1],
                                c.surface_card[2],
                            ))
                            .corner_radius(egui::CornerRadius::same(8))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.strong(format!("{} · {}", w.id, w.title));
                                });
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {} task(s)",
                                        w.status.display(),
                                        w.task_ids.len()
                                    ))
                                    .size(11.0)
                                    .color(egui::Color32::from_rgb(
                                        c.ink_secondary[0],
                                        c.ink_secondary[1],
                                        c.ink_secondary[2],
                                    )),
                                );
                                if !w.summary.is_empty() {
                                    ui.label(egui::RichText::new(&w.summary).size(11.5));
                                }
                            });
                        ui.add_space(4.0);
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.label(
                        egui::RichText::new("RECENT TASKS")
                            .size(11.0)
                            .strong()
                            .color(egui::Color32::from_rgb(
                                c.ink_tertiary[0],
                                c.ink_tertiary[1],
                                c.ink_tertiary[2],
                            )),
                    );
                    for t in tasks_snapshot {
                        let prog = t
                            .progress
                            .as_ref()
                            .map(|p| format!(" ({}/{})", p.done, p.total))
                            .unwrap_or_default();
                        ui.label(
                            egui::RichText::new(format!(
                                "#{} {} → {} [{:?}]{prog}",
                                t.id, t.sender_name, t.recipient_name, t.state
                            ))
                            .size(11.5),
                        );
                    }
                });
            });

        for (aid, ans, dism) in ask_actions {
            self.ask_reply_buffers.remove(&aid);
            if let Err(e) = self.hub.answer_pending_ask_from_person(&aid, ans, dism) {
                self.toast(format!("Answer error: {e}"));
            } else {
                self.toast(format!("Delivered answer for {aid}."));
            }
        }
    }

    pub fn render_bottom_composer_slab(
        &mut self,
        root_ui: &mut egui::Ui,
        _ctx: &egui::Context,
        c: &SatinRoomColors,
    ) {
        let slab_bg = egui::Color32::from_rgb(
            c.surface_composer[0],
            c.surface_composer[1],
            c.surface_composer[2],
        );
        let border = egui::Color32::from_rgba_unmultiplied(
            c.border_strong[0],
            c.border_strong[1],
            c.border_strong[2],
            c.border_strong[3],
        );

        let terminals: Vec<(String, String, bool)> = {
            let nav = self.hub.state.read().unwrap();
            nav.workspaces
                .iter()
                .find(|w| w.id == nav.active_workspace_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == nav.active_canvas_id))
                .and_then(|c| c.layers.iter().find(|l| l.name == nav.active_layer_name))
                .map(|l| {
                    l.nodes
                        .iter()
                        .filter_map(|n| match &n.kind {
                            NodeKind::Terminal(t) => {
                                Some((n.id.clone(), n.title.clone(), t.chat_mode))
                            }
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default()
        };

        if self.composer_target_id.is_none() {
            self.composer_target_id = terminals.first().map(|(id, _, _)| id.clone());
        }

        egui::Panel::bottom("openmao_composer_slab")
            .exact_size(66.0)
            .frame(
                egui::Frame::NONE
                    .fill(slab_bg)
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .stroke(egui::Stroke::new(1.0, border)),
            )
            .show(root_ui, |ui| {
                ui.horizontal_centered(|ui| {
                    // Target @Agent selector
                    let current_label = self
                        .composer_target_id
                        .as_ref()
                        .and_then(|id| terminals.iter().find(|(tid, _, _)| tid == id))
                        .map(|(_, nm, chat)| {
                            if *chat {
                                format!("@{nm} (Chat)")
                            } else {
                                format!("@{nm}")
                            }
                        })
                        .unwrap_or_else(|| "@Agent".to_string());

                    egui::ComboBox::from_id_salt("composer_target_combo")
                        .selected_text(current_label)
                        .width(135.0)
                        .show_ui(ui, |ui| {
                            for (tid, tname, chat) in &terminals {
                                let lbl = if *chat {
                                    format!("@{tname} (Chat)")
                                } else {
                                    format!("@{tname}")
                                };
                                if ui
                                    .selectable_label(
                                        self.composer_target_id.as_deref() == Some(tid.as_str()),
                                        lbl,
                                    )
                                    .clicked()
                                {
                                    self.composer_target_id = Some(tid.clone());
                                }
                            }
                        });

                    ui.add(
                        egui::TextEdit::singleline(&mut self.composer_workstream)
                            .desired_width(64.0)
                            .hint_text("W1"),
                    )
                    .on_hover_text("Workstream ID or new workstream title");

                    if ui
                        .selectable_label(self.composer_new_layer_chip, "🌿 New Layer")
                        .on_hover_text("Instruct Orchestrator to create an isolated Git worktree layer for this task")
                        .clicked()
                    {
                        self.composer_new_layer_chip = !self.composer_new_layer_chip;
                    }

                    // Show attachment count chip (e.g. from Portal Grab region!)
                    if !self.composer_attachments.is_empty() {
                        if ui
                            .small_button(format!("📎 {} attached ✕", self.composer_attachments.len()))
                            .clicked()
                        {
                            self.composer_attachments.clear();
                        }
                    }

                    let resp = ui.add_sized(
                        [ui.available_width() - 135.0, 34.0],
                        egui::TextEdit::singleline(&mut self.composer_text).hint_text(
                            "Send framed message or MAO Chat turn to selected @Agent (Enter to send)...",
                        ),
                    );

                    let enter_pressed =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                    if ui
                        .selectable_label(self.dictation_active, "🎤")
                        .on_hover_text("Voice Dictation")
                        .clicked()
                    {
                        self.dictation_active = !self.dictation_active;
                        if self.dictation_active {
                            self.toast("Voice dictation ready (macOS Dictation / microphone input active).");
                        }
                    }

                    if (ui.button("Send ⏎").clicked() || enter_pressed)
                        && !self.composer_text.trim().is_empty()
                    {
                        if let Some(target_id) = self.composer_target_id.clone() {
                            let mut payload = self.composer_text.trim().to_string();
                            if self.composer_new_layer_chip {
                                payload = format!(
                                    "Use the mao-workspace skill to create a layer named for this task, and recruit there.\n\n{payload}"
                                );
                                self.composer_new_layer_chip = false;
                            }
                            for att in self.composer_attachments.drain(..) {
                                payload.push_str(&format!("\n{}", att.display()));
                            }
                            let ws_opt = if self.composer_workstream.trim().is_empty() {
                                None
                            } else {
                                Some(self.composer_workstream.trim().to_string())
                            };
                            match self.hub.send_person_message_to_terminal(
                                &target_id,
                                &payload,
                                ws_opt.as_deref(),
                            ) {
                                Ok(()) => {
                                    self.composer_text.clear();
                                }
                                Err(e) => self.toast(format!("Send failed: {e}")),
                            }
                        }
                    }
                });
            });
    }

    pub fn render_active_modals(&mut self, ctx: &egui::Context, c: &SatinRoomColors) {
        // Floating toast banner
        if let Some((ref msg, ts)) = self.notice_banner {
            if ts.elapsed().as_secs() < 5 {
                egui::Area::new(egui::Id::unique("openmao_toast_area"))
                    .anchor(egui::Align2::CENTER_TOP, [0.0, 56.0])
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(egui::Color32::from_rgb(
                                c.surface_modal[0],
                                c.surface_modal[1],
                                c.surface_modal[2],
                            ))
                            .corner_radius(egui::CornerRadius::same(12))
                            .inner_margin(egui::Margin::symmetric(16, 8))
                            .stroke(egui::Stroke::new(
                                1.0,
                                egui::Color32::from_rgb(
                                    c.accent_blue[0],
                                    c.accent_blue[1],
                                    c.accent_blue[2],
                                ),
                            ))
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(msg).size(12.5));
                            });
                    });
            } else {
                self.notice_banner = None;
            }
        }

        match self.modal.clone() {
            ActiveModal::None => {}
            ActiveModal::CommandPalette => {
                let mut open = true;
                egui::Window::new("Command Palette (⌘K)")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_TOP, [0.0, 80.0])
                    .fixed_size([460.0, 320.0])
                    .show(ctx, |ui| {
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.palette_query)
                                .desired_width(f32::INFINITY)
                                .hint_text("Type a command (recruit, layer, flow, theme, backup, qr...)"),
                        );
                        r.request_focus();
                        ui.add_space(6.0);
                        let q = self.palette_query.to_ascii_lowercase();
                        let actions: &[(&str, &str)] = &[
                            ("Spawn Codex Agent Terminal", "codex"),
                            ("Spawn Claude Code Agent Terminal", "claude"),
                            ("Spawn Shell Terminal", "shell"),
                            ("New Flow Pipeline Note", "flow"),
                            ("New Browser Portal", "browser"),
                            ("Create Isolated Git Worktree Layer", "layer"),
                            ("Toggle Satin Dark / Light Theme", "theme"),
                            ("Open Mobile Companion QR Pairing", "qr"),
                            ("Manage Scheduled Routines", "routines"),
                            ("Create Workspace Backup (.mao-backup)", "backup"),
                            ("Install 9 MAO Agent Skills into Local CLIs", "skills"),
                            ("Reset Spatial Camera Zoom to 100%", "zoom"),
                        ];
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for (label, tag) in actions {
                                if q.is_empty()
                                    || label.to_ascii_lowercase().contains(&q)
                                    || tag.contains(&q)
                                {
                                    if ui.button(*label).clicked() {
                                        self.modal = ActiveModal::None;
                                        match *tag {
                                            "codex" => self.add_quick_terminal(AgentPreset::Codex, Some("Builder")),
                                            "claude" => self.add_quick_terminal(AgentPreset::ClaudeCode, Some("Reviewer")),
                                            "shell" => self.add_quick_terminal(AgentPreset::Shell, None),
                                            "flow" => self.spawn_canvas_node(
                                                "New Flow",
                                                440.0,
                                                300.0,
                                                "#8351fc",
                                                NodeKind::Note(NoteNodeData {
                                                    content: starter_flow_markdown(Some("New Flow")),
                                                    locked: false,
                                                    binder_id: None,
                                                }),
                                            ),
                                            "browser" => self.spawn_canvas_node(
                                                "Portal",
                                                540.0,
                                                390.0,
                                                "#20c6eb",
                                                NodeKind::Portal(BrowserPortalData {
                                                    url: "https://example.com".to_string(),
                                                    title: "Example".to_string(),
                                                    viewport_w: 1280,
                                                    viewport_h: 800,
                                                    ua_preset: "desktop".to_string(),
                                                    logs_capturing: false,
                                                    console_logs: Vec::new(),
                                                    last_snapshot: Vec::new(),
                                                    last_screenshot: None,
                                                    placed_by: None,
                                                }),
                                            ),
                                            "layer" => self.modal = ActiveModal::NewLayer,
                                            "theme" => {
                                                let mut st = self.hub.settings.write().unwrap();
                                                st.theme_mode = match st.theme_mode {
                                                    RoomMode::Dark => RoomMode::Light,
                                                    _ => RoomMode::Dark,
                                                };
                                                drop(st);
                                                self.hub.persist();
                                            }
                                            "qr" => self.modal = ActiveModal::CompanionQr,
                                            "routines" => self.modal = ActiveModal::Routines,
                                            "backup" => {
                                                let ws = self.hub.state.read().unwrap().workspaces.first().cloned();
                                                if let Some(w) = ws {
                                                    match create_workspace_backup(&w, None) {
                                                        Ok(p) => self.toast(format!("Saved backup: {}", p.display())),
                                                        Err(e) => self.toast(format!("Backup error: {e}")),
                                                    }
                                                }
                                            }
                                            "skills" => {
                                                match crate::skills::install_bundled_agent_skills() {
                                                    Ok(()) => self.toast("Installed all 9 MAO agent skills."),
                                                    Err(e) => self.toast(format!("Skill install error: {e}")),
                                                }
                                            }
                                            "zoom" => self.set_active_zoom(1.0),
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        });
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::NewLayer => {
                let mut open = true;
                egui::Window::new("Create Git Worktree Layer")
                    .open(&mut open)
                    .collapsible(false)
                    .fixed_size([380.0, 210.0])
                    .show(ctx, |ui| {
                        ui.label("Layer Name:");
                        ui.text_edit_singleline(&mut self.new_layer_name);
                        ui.label("Git Branch (optional):");
                        ui.text_edit_singleline(&mut self.new_layer_branch);
                        ui.checkbox(&mut self.new_layer_copy_main, "Copy Main canvas nodes as drafts");
                        ui.add_space(8.0);
                        if ui.button("Create Worktree Layer").clicked()
                            && !self.new_layer_name.trim().is_empty()
                        {
                            let lname = self.new_layer_name.trim().to_string();
                            let hex8 = &uuid::Uuid::new_v4().simple().to_string()[..8];
                            let branch = if self.new_layer_branch.trim().is_empty() {
                                slugify_branch(&lname, hex8)
                            } else {
                                self.new_layer_branch.trim().to_string()
                            };
                            let (main_repo, cid, pbase) = {
                                let nav = self.hub.state.read().unwrap();
                                let cv = nav
                                    .workspaces
                                    .iter()
                                    .flat_map(|w| &w.canvases)
                                    .find(|c| c.id == nav.active_canvas_id)
                                    .cloned();
                                match cv {
                                    Some(c) => (
                                        c.project_dir,
                                        c.id,
                                        4100 + (c.layers.len() as u16) * 20,
                                    ),
                                    None => (PathBuf::from("."), "canvas-1".to_string(), 4120),
                                }
                            };
                            match create_git_worktree(
                                &main_repo,
                                &cid,
                                &slugify_branch(&lname, hex8),
                                &branch,
                                false,
                            ) {
                                Ok(wt) => {
                                    let mut nav = self.hub.state.write().unwrap();
                                    if let Some(cv) = nav
                                        .workspaces
                                        .iter_mut()
                                        .flat_map(|w| &mut w.canvases)
                                        .find(|c| c.id == cid)
                                    {
                                        cv.layers.push(Layer {
                                            id: format!("layer-{hex8}"),
                                            name: lname.clone(),
                                            branch: branch.clone(),
                                            worktree_path: wt,
                                            repo_names: vec!["main".to_string()],
                                            port_base: pbase,
                                            lifecycle: LayerLifecycle::Available,
                                            failure_reason: None,
                                            status_line: None,
                                            opened_this_session: true,
                                            nodes: Vec::new(),
                                            edges: Vec::new(),
                                            camera: CameraState::default(),
                                        });
                                        nav.active_layer_name = lname.clone();
                                    }
                                    drop(nav);
                                    self.hub.persist();
                                    self.new_layer_name.clear();
                                    self.new_layer_branch.clear();
                                    self.modal = ActiveModal::None;
                                    self.toast(format!("Created layer `{lname}` on `{branch}`."));
                                }
                                Err(e) => self.toast(format!("Worktree error: {e}")),
                            }
                        }
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::NewCanvas => {
                let mut open = true;
                egui::Window::new("Create Project Canvas")
                    .open(&mut open)
                    .collapsible(false)
                    .fixed_size([400.0, 210.0])
                    .show(ctx, |ui| {
                        ui.label("Canvas Name:");
                        ui.text_edit_singleline(&mut self.new_canvas_name);
                        ui.label("Project Directory (Git repo):");
                        ui.text_edit_singleline(&mut self.new_canvas_dir);
                        ui.label("Virtual Folder (optional):");
                        ui.text_edit_singleline(&mut self.new_canvas_folder);
                        if ui.button("Create Canvas").clicked()
                            && !self.new_canvas_name.trim().is_empty()
                            && !self.new_canvas_dir.trim().is_empty()
                        {
                            let dir = expand_tilde(self.new_canvas_dir.trim());
                            if dir.exists() {
                                let cid = format!("canvas-{}", uuid::Uuid::new_v4());
                                let mut nav = self.hub.state.write().unwrap();
                                let wid = nav.active_workspace_id.clone();
                                if let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == wid) {
                                    let folder = if self.new_canvas_folder.trim().is_empty() {
                                        None
                                    } else {
                                        let f = self.new_canvas_folder.trim().to_string();
                                        if !ws.folders.contains(&f) {
                                            ws.folders.push(f.clone());
                                        }
                                        Some(f)
                                    };
                                    ws.canvases.push(Canvas {
                                        id: cid.clone(),
                                        name: self.new_canvas_name.trim().to_string(),
                                        folder,
                                        project_dir: dir.clone(),
                                        extra_repos: Vec::new(),
                                        icon: "code-bracket".to_string(),
                                        remote_host: None,
                                        layers: vec![Layer {
                                            id: "layer-main".to_string(),
                                            name: "Main".to_string(),
                                            branch: "main".to_string(),
                                            worktree_path: dir,
                                            repo_names: vec!["main".to_string()],
                                            port_base: 4300,
                                            lifecycle: LayerLifecycle::Available,
                                            failure_reason: None,
                                            status_line: None,
                                            opened_this_session: true,
                                            nodes: Vec::new(),
                                            edges: Vec::new(),
                                            camera: CameraState::default(),
                                        }],
                                        routines: Vec::new(),
                                        workstreams: Vec::new(),
                                        next_workstream_seq: 1,
                                        pending_asks: Vec::new(),
                                        next_ask_seq: 1,
                                        flow_runs: BTreeMap::new(),
                                        saved_views: Vec::new(),
                                        trashed_notes: Vec::new(),
                                    });
                                    nav.active_canvas_id = cid;
                                    nav.active_layer_name = "Main".to_string();
                                }
                                drop(nav);
                                self.hub.persist();
                                self.modal = ActiveModal::None;
                            } else {
                                self.toast("Directory does not exist.");
                            }
                        }
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::NewWorkspace => {
                let mut open = true;
                egui::Window::new("Create Workspace")
                    .open(&mut open)
                    .collapsible(false)
                    .fixed_size([320.0, 130.0])
                    .show(ctx, |ui| {
                        ui.label("Workspace Name:");
                        ui.text_edit_singleline(&mut self.new_ws_name);
                        if ui.button("Create").clicked() && !self.new_ws_name.trim().is_empty() {
                            let mut nav = self.hub.state.write().unwrap();
                            nav.workspaces.push(Workspace {
                                id: format!("ws-{}", uuid::Uuid::new_v4()),
                                name: self.new_ws_name.trim().to_string(),
                                folders: Vec::new(),
                                canvases: Vec::new(),
                                workspace_roles: Vec::new(),
                            });
                            drop(nav);
                            self.hub.persist();
                            self.new_ws_name.clear();
                            self.modal = ActiveModal::None;
                        }
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::CompanionQr => {
                let mut open = true;
                egui::Window::new("Mobile Companion Pairing (Ed25519)")
                    .open(&mut open)
                    .collapsible(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .fixed_size([380.0, 420.0])
                    .show(ctx, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.label("Scan on your phone or open the Companion URL:");
                            ui.add_space(8.0);
                            if let Some(ref tex) = self.qr_texture {
                                ui.image((tex.id(), egui::vec2(220.0, 220.0)));
                            }
                            ui.add_space(8.0);
                            let url = self.companion.pairing_url();
                            ui.code(&url);
                            ui.horizontal(|ui| {
                                if ui.button("Copy Pairing Link").clicked() {
                                    if let Ok(mut cb) = arboard::Clipboard::new() {
                                        let _ = cb.set_text(url.clone());
                                    }
                                    self.toast("Copied Companion pairing URL.");
                                }
                                if ui.button("Open in Browser").clicked() {
                                    let _ = open::that(&url);
                                }
                            });
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "Device Ed25519 key: {}…",
                                    &self.companion.public_key_b64[..16.min(self.companion.public_key_b64.len())]
                                ))
                                .size(11.0),
                            );
                        });
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::Routines => {
                let mut open = true;
                egui::Window::new("Scheduled Routines (`mao routine`)")
                    .open(&mut open)
                    .collapsible(false)
                    .fixed_size([480.0, 340.0])
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.routine_name_buf)
                                    .desired_width(110.0)
                                    .hint_text("Name"),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.routine_every_buf)
                                    .desired_width(70.0)
                                    .hint_text("30m"),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.routine_cmd_buf)
                                    .desired_width(180.0)
                                    .hint_text("Prompt or reminder..."),
                            );
                            if ui.button("+ Add").clicked()
                                && !self.routine_name_buf.trim().is_empty()
                                && !self.routine_cmd_buf.trim().is_empty()
                            {
                                if let Ok(secs) = parse_interval_seconds(&self.routine_every_buf) {
                                    let sch = RoutineSchedule::Every {
                                        seconds: secs,
                                        spec: self.routine_every_buf.clone(),
                                    };
                                    let now = chrono::Utc::now().timestamp();
                                    let mut nav = self.hub.state.write().unwrap();
                                    let cid = nav.active_canvas_id.clone();
                                    if let Some(cv) = nav
                                        .workspaces
                                        .iter_mut()
                                        .flat_map(|w| &mut w.canvases)
                                        .find(|c| c.id == cid)
                                    {
                                        cv.routines.push(Routine {
                                            id: uuid::Uuid::new_v4().simple().to_string()[..6]
                                                .to_string(),
                                            name: self.routine_name_buf.trim().to_string(),
                                            command: self.routine_cmd_buf.trim().to_string(),
                                            next_fire_at: compute_next_fire_timestamp(&sch, now),
                                            schedule: sch,
                                            target: RoutineTarget::Reminder,
                                            pre_run: None,
                                            max_count: None,
                                            until_date: None,
                                            skip_if_busy: true,
                                            notify: true,
                                            enabled: true,
                                            fire_count: 0,
                                            last_fired_at: None,
                                        });
                                    }
                                    drop(nav);
                                    self.hub.persist();
                                    self.routine_name_buf.clear();
                                    self.routine_cmd_buf.clear();
                                }
                            }
                        });
                        ui.separator();
                        let routines = {
                            let nav = self.hub.state.read().unwrap();
                            nav.workspaces
                                .iter()
                                .flat_map(|w| &w.canvases)
                                .find(|c| c.id == nav.active_canvas_id)
                                .map(|c| c.routines.clone())
                                .unwrap_or_default()
                        };
                        for r in routines {
                            ui.horizontal(|ui| {
                                ui.strong(format!("[{}] {}", r.id, r.name));
                                ui.label(r.schedule.summary());
                                ui.label(format!("fires={}", r.fire_count));
                            });
                        }
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::Packs => {
                let mut open = true;
                egui::Window::new("Arrangement Packs & Sources (`mao pack`)")
                    .open(&mut open)
                    .collapsible(false)
                    .fixed_size([480.0, 320.0])
                    .show(ctx, |ui| {
                        let (sources, installed) = {
                            let nav = self.hub.state.read().unwrap();
                            (nav.pack_sources.clone(), nav.installed_packs.clone())
                        };
                        ui.strong("Registered Sources:");
                        for s in sources {
                            ui.label(format!(
                                "• {} ({}) — {}",
                                s.name,
                                if s.enabled { "enabled" } else { "disabled" },
                                s.url
                            ));
                        }
                        ui.separator();
                        ui.strong("Installed Packs:");
                        if installed.is_empty() {
                            ui.label("No packs installed yet. Use `mao pack init <dir>` and `mao pack add <dir> --yes`.");
                        } else {
                            for p in installed {
                                ui.label(format!("• {} v{} ({})", p.id, p.version, p.local_path.display()));
                            }
                        }
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::AgentAccounts => {
                let mut open = true;
                egui::Window::new("Detected Local AI Agent CLIs")
                    .open(&mut open)
                    .collapsible(false)
                    .fixed_size([460.0, 320.0])
                    .show(ctx, |ui| {
                        if ui.small_button("↻ Refresh Detection").clicked() {
                            self.agent_installs =
                                openmao_companion::inspect_local_agent_installs();
                        }
                        ui.separator();
                        for item in &self.agent_installs {
                            ui.horizontal(|ui| {
                                let dot = if item.installed { "🟢" } else { "⚪" };
                                ui.strong(format!("{dot} {}", item.name));
                                ui.code(&item.binary);
                                if let Some(ref p) = item.path {
                                    ui.label(egui::RichText::new(p).size(11.0));
                                } else {
                                    ui.label(egui::RichText::new("not on PATH (falls back to zsh)").size(11.0));
                                }
                            });
                        }
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::FlowRuns { flow_name } => {
                let mut open = true;
                egui::Window::new(format!("Flow Runs: {flow_name}"))
                    .open(&mut open)
                    .collapsible(false)
                    .fixed_size([480.0, 340.0])
                    .show(ctx, |ui| {
                        let runs = {
                            let nav = self.hub.state.read().unwrap();
                            nav.workspaces
                                .iter()
                                .flat_map(|w| &w.canvases)
                                .find(|c| c.id == nav.active_canvas_id)
                                .and_then(|c| c.flow_runs.get(&flow_name).cloned())
                                .unwrap_or_default()
                        };
                        if runs.is_empty() {
                            ui.label("No runs recorded yet.");
                        } else {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for r in runs {
                                    ui.strong(format!(
                                        "{} — {:?} (stage: {})",
                                        r.run_id, r.state, r.current_stage
                                    ));
                                    for h in &r.history {
                                        ui.label(format!(
                                            "  • {} ({}) => {}: {}",
                                            h.stage,
                                            h.actor,
                                            h.outcome.as_deref().unwrap_or("done"),
                                            h.summary
                                        ));
                                    }
                                    ui.separator();
                                }
                            });
                        }
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::Settings => {
                let mut open = true;
                egui::Window::new("OpenMAO Settings, Satin Theme & Backups")
                    .open(&mut open)
                    .collapsible(false)
                    .fixed_size([480.0, 410.0])
                    .show(ctx, |ui| {
                        let mut changed = false;
                        {
                            let mut st = self.hub.settings.write().unwrap();
                            ui.strong("Appearance (Satin v2 Rooms):");
                            ui.horizontal(|ui| {
                                for (m, lbl) in [
                                    (RoomMode::Dark, "Satin Dark"),
                                    (RoomMode::Light, "Satin Light"),
                                    (RoomMode::System, "Follow macOS"),
                                ] {
                                    if ui.selectable_value(&mut st.theme_mode, m, lbl).changed() {
                                        changed = true;
                                    }
                                }
                            });
                            ui.separator();
                            ui.strong("Permissions & Orchestration:");
                            changed |= ui
                                .checkbox(
                                    &mut st.allow_agent_notifications,
                                    "Allow agents to notify you (`mao notify`)",
                                )
                                .changed();
                            changed |= ui
                                .checkbox(
                                    &mut st.keep_workspaces_alive,
                                    "Keep background canvases and layers alive",
                                )
                                .changed();
                            changed |= ui
                                .checkbox(
                                    &mut st.allow_microphone_for_agents,
                                    "Allow microphone voice dictation for agents",
                                )
                                .changed();
                        }
                        if changed {
                            self.hub.persist();
                        }

                        ui.separator();
                        ui.strong("Privacy & Isolation Status:");
                        ui.label("• Isolated Runtime Root: ~/.openmao (does not touch /Applications/MAO.app)");
                        ui.label("• Pro Features: All Unlocked (Unlimited workspaces, layers, cross-canvas, remote & companion)");
                        ui.label("• Telemetry: Disabled (Zero PostHog / zero external cloud calls)");

                        ui.separator();
                        ui.strong("Agent Skills & Workspace Backups:");
                        ui.horizontal(|ui| {
                            if ui
                                .button("Install 9 MAO Skills to ~/.agents/skills")
                                .clicked()
                            {
                                match crate::skills::install_bundled_agent_skills() {
                                    Ok(()) => self.toast("Installed 9 MAO agent skills."),
                                    Err(e) => self.toast(format!("Install error: {e}")),
                                }
                            }
                            if ui.button("Create .mao-backup Now").clicked() {
                                let ws = self
                                    .hub
                                    .state
                                    .read()
                                    .unwrap()
                                    .workspaces
                                    .first()
                                    .cloned();
                                if let Some(w) = ws {
                                    match create_workspace_backup(&w, None) {
                                        Ok(p) => self.toast(format!("Backup saved: {}", p.display())),
                                        Err(e) => self.toast(format!("Backup error: {e}")),
                                    }
                                }
                            }
                        });

                        if let Ok(backups) = list_workspace_backups() {
                            if let Some((latest, _, ts)) = backups.first() {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Latest backup: {} ({ts})",
                                        latest.display()
                                    ))
                                    .size(11.0),
                                );
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.restore_backup_path_buf)
                                    .desired_width(300.0)
                                    .hint_text("/path/to/archive.mao-backup"),
                            );
                            if ui.button("Restore").clicked()
                                && !self.restore_backup_path_buf.trim().is_empty()
                            {
                                let p = expand_tilde(self.restore_backup_path_buf.trim());
                                match restore_workspace_backup(&p) {
                                    Ok(ws) => {
                                        let mut nav = self.hub.state.write().unwrap();
                                        nav.workspaces.retain(|w| w.id != ws.id);
                                        nav.active_workspace_id = ws.id.clone();
                                        if let Some(cv) = ws.canvases.first() {
                                            nav.active_canvas_id = cv.id.clone();
                                        }
                                        nav.workspaces.push(ws);
                                        drop(nav);
                                        self.hub.persist();
                                        self.toast("Restored workspace backup.");
                                    }
                                    Err(e) => self.toast(format!("Restore failed: {e}")),
                                }
                            }
                        });
                    });
                if !open {
                    self.modal = ActiveModal::None;
                }
            }
        }
    }
}
