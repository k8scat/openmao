pub mod canvas_view;
pub mod panels;

use anyhow::Result;
use eframe::egui;
use openmao_companion::{inspect_local_agent_installs, CompanionState, LocalAgentAvailability};
use openmao_orchestration::driver::{RuntimeDriver, SpawnTerminalSpec};
use openmao_orchestration::hub::OrchestrationHub;
use openmao_portals::PortalManager;
use openmao_protocol::model::*;
use openmao_protocol::theme::{RoomMode, SatinRadii, SatinRoomColors};
use openmao_pty::PtyManager;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct DesktopRuntimeDriver {
    pub pty: Arc<PtyManager>,
    pub portals: Arc<PortalManager>,
}

impl RuntimeDriver for DesktopRuntimeDriver {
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
            26,
            92,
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
        self.portals.list_devices()
    }

    fn list_available_apps(&self) -> Result<String> {
        self.portals.list_available_apps()
    }

    fn portal_op(
        &self,
        verb: &str,
        node: &mut CanvasNode,
        args: &[String],
        caller_name: &str,
        caller_color: &str,
        project_dir: &Path,
    ) -> Result<String> {
        self.portals
            .execute_portal_op(verb, node, args, caller_name, caller_color, project_dir)
    }

    fn notify_desktop(&self, title: &str, body: &str) {
        let t = title.replace('"', "'");
        let b = body.replace('"', "'");
        let script = format!("display notification \"{b}\" with title \"{t}\"");
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .spawn();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasTool {
    Select,
    Pan,
    Connect,
    DrawStroke,
    GrabPortal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveModal {
    None,
    CommandPalette,
    NewLayer,
    NewCanvas,
    NewWorkspace,
    Routines,
    Packs,
    CompanionQr,
    AgentAccounts,
    Settings,
    FlowRuns { flow_name: String },
}

pub struct CachedTexture {
    pub mtime_secs: u64,
    pub handle: egui::TextureHandle,
}

pub struct OpenMaoGuiApp {
    pub hub: Arc<OrchestrationHub>,
    pub pty: Arc<PtyManager>,
    pub portals: Arc<PortalManager>,
    pub companion: Arc<CompanionState>,

    // UI chrome toggles
    pub show_left_sidebar: bool,
    pub show_right_rail: bool,
    pub tool: CanvasTool,
    pub modal: ActiveModal,

    // Canvas interaction state
    pub selected_node_id: Option<String>,
    pub focused_terminal_id: Option<String>,
    pub wiring_from_node: Option<String>,
    pub active_stroke_points: Vec<[f32; 2]>,
    pub grab_portal_drag: Option<(String, egui::Pos2, egui::Rect)>,
    pub editing_note_ids: std::collections::HashSet<String>,
    pub open_portal_snapshots: std::collections::HashSet<String>,
    pub file_editor_buffers: HashMap<String, String>,
    pub flow_input_buffers: HashMap<String, String>,
    pub ask_reply_buffers: HashMap<String, String>,

    // Prompt Composer Slab state
    pub composer_text: String,
    pub composer_target_id: Option<String>,
    pub composer_workstream: String,
    pub composer_new_layer_chip: bool,
    pub composer_attachments: Vec<PathBuf>,
    pub dictation_active: bool,

    // Modal form buffers
    pub palette_query: String,
    pub new_layer_name: String,
    pub new_layer_branch: String,
    pub new_layer_copy_main: bool,
    pub new_canvas_name: String,
    pub new_canvas_dir: String,
    pub new_canvas_folder: String,
    pub new_ws_name: String,
    pub routine_name_buf: String,
    pub routine_cmd_buf: String,
    pub routine_every_buf: String,
    pub restore_backup_path_buf: String,

    // Toast notices & caches
    pub notice_banner: Option<(String, std::time::Instant)>,
    pub texture_cache: HashMap<String, CachedTexture>,
    pub qr_texture: Option<egui::TextureHandle>,
    pub agent_installs: Vec<LocalAgentAvailability>,
    pub radii: SatinRadii,
}

impl OpenMaoGuiApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        hub: Arc<OrchestrationHub>,
        pty: Arc<PtyManager>,
        portals: Arc<PortalManager>,
        companion: Arc<CompanionState>,
    ) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);

        // Auto-start the Lead Orchestrator terminal on initial boot so the user immediately has a live shell with `mao` on PATH
        {
            let (ws_id, cv_id, ly_name, first_term) = {
                let nav = hub.state.read().unwrap();
                let wid = nav.active_workspace_id.clone();
                let cid = nav.active_canvas_id.clone();
                let lname = nav.active_layer_name.clone();
                let tid = nav
                    .workspaces
                    .iter()
                    .find(|w| w.id == wid)
                    .and_then(|w| w.canvases.iter().find(|c| c.id == cid))
                    .and_then(|c| c.layers.iter().find(|l| l.name == lname))
                    .and_then(|l| {
                        l.nodes
                            .iter()
                            .find(|n| matches!(n.kind, NodeKind::Terminal(_)))
                    })
                    .map(|n| n.id.clone());
                (wid, cid, lname, tid)
            };
            if let Some(tid) = first_term {
                let _ = hub.boot_terminal_node(&ws_id, &cv_id, &ly_name, &tid);
            }
        }

        let qr_texture = companion.qr_rgba(6).map(|(w, h, rgba)| {
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            cc.egui_ctx
                .load_texture("companion-qr", img, egui::TextureOptions::NEAREST)
        });

        Self {
            hub,
            pty,
            portals,
            companion,
            show_left_sidebar: true,
            show_right_rail: true,
            tool: CanvasTool::Select,
            modal: ActiveModal::None,
            selected_node_id: Some("terminal-1".to_string()),
            focused_terminal_id: Some("terminal-1".to_string()),
            wiring_from_node: None,
            active_stroke_points: Vec::new(),
            grab_portal_drag: None,
            editing_note_ids: std::collections::HashSet::new(),
            open_portal_snapshots: std::collections::HashSet::new(),
            file_editor_buffers: HashMap::new(),
            flow_input_buffers: HashMap::new(),
            ask_reply_buffers: HashMap::new(),
            composer_text: String::new(),
            composer_target_id: Some("terminal-1".to_string()),
            composer_workstream: "W1".to_string(),
            composer_new_layer_chip: false,
            composer_attachments: Vec::new(),
            dictation_active: false,
            palette_query: String::new(),
            new_layer_name: String::new(),
            new_layer_branch: String::new(),
            new_layer_copy_main: false,
            new_canvas_name: String::new(),
            new_canvas_dir: String::new(),
            new_canvas_folder: String::new(),
            new_ws_name: String::new(),
            routine_name_buf: String::new(),
            routine_cmd_buf: String::new(),
            routine_every_buf: "30m".to_string(),
            restore_backup_path_buf: String::new(),
            notice_banner: None,
            texture_cache: HashMap::new(),
            qr_texture,
            agent_installs: inspect_local_agent_installs(),
            radii: SatinRadii::default(),
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.notice_banner = Some((msg.into(), std::time::Instant::now()));
    }

    pub fn active_room_colors(&self, ctx: &egui::Context) -> SatinRoomColors {
        let mode = self.hub.settings.read().unwrap().theme_mode;
        let dark = match mode {
            RoomMode::Dark => true,
            RoomMode::Light => false,
            RoomMode::System => ctx.system_theme().map(|t| t == egui::Theme::Dark).unwrap_or(true),
        };
        if dark {
            SatinRoomColors::satin_dark()
        } else {
            SatinRoomColors::satin_light()
        }
    }

    fn apply_satin_visuals(&self, ctx: &egui::Context, c: &SatinRoomColors) {
        let is_dark = c.ground_canvas[0] < 128;
        let mut vis = if is_dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };

        let rgb = |a: [u8; 3]| egui::Color32::from_rgb(a[0], a[1], a[2]);
        let rgba = |a: [u8; 4]| egui::Color32::from_rgba_unmultiplied(a[0], a[1], a[2], a[3]);

        vis.panel_fill = rgb(c.surface_sidebar);
        vis.window_fill = rgb(c.surface_modal);
        vis.extreme_bg_color = rgb(c.well_field);
        vis.faint_bg_color = rgb(c.surface_card);
        vis.override_text_color = Some(rgb(c.ink_primary));
        vis.window_corner_radius = egui::CornerRadius::same(self.radii.modal as u8);
        vis.menu_corner_radius = egui::CornerRadius::same(self.radii.menu_panel as u8);
        vis.window_stroke = egui::Stroke::new(1.0, rgba(c.border_strong));

        vis.widgets.noninteractive.bg_fill = rgb(c.surface_card);
        vis.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, rgba(c.border_subtle));
        vis.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, rgb(c.ink_primary));
        vis.widgets.noninteractive.corner_radius = egui::CornerRadius::same(self.radii.row as u8);

        vis.widgets.inactive.bg_fill = rgb(c.well_field);
        vis.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, rgba(c.border_subtle));
        vis.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, rgb(c.ink_primary));
        vis.widgets.inactive.corner_radius = egui::CornerRadius::same(self.radii.row as u8);

        vis.widgets.hovered.bg_fill = rgb(c.surface_node_header);
        vis.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, rgb(c.accent_blue));
        vis.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, rgb(c.ink_primary));
        vis.widgets.hovered.corner_radius = egui::CornerRadius::same(self.radii.row as u8);

        vis.widgets.open.bg_fill = rgb(c.surface_node_header);
        vis.widgets.open.fg_stroke = egui::Stroke::new(1.0, rgb(c.ink_primary));

        vis.widgets.active.bg_fill = rgb(c.accent_blue);
        vis.widgets.active.fg_stroke = egui::Stroke::new(
            1.5,
            if is_dark {
                egui::Color32::WHITE
            } else {
                rgb(c.ink_primary)
            },
        );
        vis.widgets.active.corner_radius = egui::CornerRadius::same(self.radii.row as u8);

        vis.selection.bg_fill =
            egui::Color32::from_rgba_unmultiplied(c.accent_blue[0], c.accent_blue[1], c.accent_blue[2], 72);
        vis.selection.stroke = egui::Stroke::new(1.0, rgb(c.accent_blue));

        ctx.set_visuals(vis);
    }

    pub fn load_file_texture(
        &mut self,
        ctx: &egui::Context,
        key: &str,
        path: &Path,
    ) -> Option<egui::TextureHandle> {
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        if let Some(cached) = self.texture_cache.get(key) {
            if cached.mtime_secs == mtime {
                return Some(cached.handle.clone());
            }
        }

        let bytes = std::fs::read(path).ok()?;
        let dyn_img = image::load_from_memory(&bytes).ok()?;
        let rgba = dyn_img.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
        let handle = ctx.load_texture(key.to_string(), color_img, egui::TextureOptions::LINEAR);
        self.texture_cache.insert(
            key.to_string(),
            CachedTexture {
                mtime_secs: mtime,
                handle: handle.clone(),
            },
        );
        Some(handle)
    }

    fn handle_global_shortcuts(&mut self, ctx: &egui::Context) {
        ctx.input_mut(|i| {
            if i.consume_key(egui::Modifiers::COMMAND, egui::Key::K) {
                self.modal = if self.modal == ActiveModal::CommandPalette {
                    ActiveModal::None
                } else {
                    self.palette_query.clear();
                    ActiveModal::CommandPalette
                };
            }
            if i.consume_key(egui::Modifiers::COMMAND, egui::Key::B) {
                self.show_left_sidebar = !self.show_left_sidebar;
            }
            if i.consume_key(egui::Modifiers::COMMAND, egui::Key::J) {
                self.show_right_rail = !self.show_right_rail;
            }
            if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma) {
                self.modal = ActiveModal::Settings;
            }
            if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num0) {
                self.set_active_zoom(1.0);
            }
            if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Equals)
                || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Plus)
            {
                let z = self.get_active_zoom();
                self.set_active_zoom((z * 1.18).clamp(0.18, 2.5));
            }
            if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Minus) {
                let z = self.get_active_zoom();
                self.set_active_zoom((z / 1.18).clamp(0.18, 2.5));
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                && self.modal != ActiveModal::None
            {
                self.modal = ActiveModal::None;
            }
        });
    }

    pub fn get_active_zoom(&self) -> f32 {
        let nav = self.hub.state.read().unwrap();
        nav.workspaces
            .iter()
            .find(|w| w.id == nav.active_workspace_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == nav.active_canvas_id))
            .and_then(|c| c.layers.iter().find(|l| l.name == nav.active_layer_name))
            .map(|l| l.camera.zoom)
            .unwrap_or(1.0)
    }

    pub fn set_active_zoom(&self, zoom: f32) {
        let mut nav = self.hub.state.write().unwrap();
        let wid = nav.active_workspace_id.clone();
        let cid = nav.active_canvas_id.clone();
        let lname = nav.active_layer_name.clone();
        if let Some(ly) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == wid)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == cid))
            .and_then(|c| c.layers.iter_mut().find(|l| l.name == lname))
        {
            ly.camera.zoom = zoom.clamp(0.18, 2.5);
        }
    }
}

impl eframe::App for OpenMaoGuiApp {
    fn ui(&mut self, root_ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root_ui.ctx().clone();
        // 30 FPS steady repaint when live PTY terminals or agent pointers are active
        ctx.request_repaint_after(std::time::Duration::from_millis(33));

        let colors = self.active_room_colors(&ctx);
        self.apply_satin_visuals(&ctx, &colors);
        self.handle_global_shortcuts(&ctx);

        self.render_top_spatial_bar(root_ui, &ctx, &colors);
        self.render_bottom_composer_slab(root_ui, &ctx, &colors);
        if self.show_left_sidebar {
            self.render_left_navigator_sidebar(root_ui, &ctx, &colors);
        }
        if self.show_right_rail {
            self.render_right_attention_rail(root_ui, &ctx, &colors);
        }
        self.render_infinite_canvas(root_ui, &ctx, &colors);
        self.render_active_modals(&ctx, &colors);
    }
}
