use crate::gui::{ActiveModal, CanvasTool, OpenMaoGuiApp};
use eframe::egui;
use openmao_orchestration::flow::parse_and_check_flow_markdown;
use openmao_orchestration::layer::{
    git_commit, git_diff_file, git_list_changes, git_stage_file, git_unstage_file,
};
use openmao_protocol::model::*;
use openmao_protocol::paths::attachments_dir;
use openmao_protocol::theme::{parse_hex_rgb, readable_ink_on, SatinRoomColors, ThreadColor};
use std::path::PathBuf;

enum CanvasMutation {
    MoveNode { id: String, dx: f32, dy: f32 },
    ResizeNode { id: String, w: f32, h: f32 },
    BringToFront(String),
    RemoveNode(String),
    AddEdge { from_id: String, to_id: String },
    RemoveEdge(String),
    ToggleOrchestrator(String),
    ToggleChatMode(String),
    ToggleAcpMode(String),
    SetThreadColor(String, ThreadColor),
    SleepOrWakeTerminal(String, bool),
    RestartTerminal(String),
    UpdateNoteContent(String, String),
    ToggleNoteLock(String),
    SelectBinderTab(String, String),
    UnstackFromBinder(String, String),
    UpdatePortalUrl(String, String),
    TriggerPortalOp { node_id: String, verb: String, args: Vec<String> },
    ClearAppPointers(String),
    OpenProjectFileNode(String),
    SelectChangedFile(String, String),
    UpdateCommitMsg(String, String),
    UpdateTextBlock(String, String),
    AddFreehandStroke(Vec<[f32; 2]>),
    StartFlow { flow_name: String, input: Option<String> },
    StopFlow(String),
    AnswerFlowPerson { flow_name: String, outcome: String },
}

impl OpenMaoGuiApp {
    pub fn render_infinite_canvas(
        &mut self,
        root_ui: &mut egui::Ui,
        ctx: &egui::Context,
        c: &SatinRoomColors,
    ) {
        let canvas_bg =
            egui::Color32::from_rgb(c.ground_canvas[0], c.ground_canvas[1], c.ground_canvas[2]);

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(canvas_bg))
            .show(root_ui, |ui| {
                let viewport = ui.max_rect();
                ui.set_clip_rect(viewport);
                let bg_resp = ui.interact(
                    viewport,
                    egui::Id::unique("openmao_spatial_canvas_bg"),
                    egui::Sense::click_and_drag(),
                );

                let (ws_id, cv_id, ly_name, project_dir, mut camera, nodes, edges, flow_runs, workstreams) = {
                    let nav = self.hub.state.read().unwrap();
                    let wid = nav.active_workspace_id.clone();
                    let cid = nav.active_canvas_id.clone();
                    let lname = nav.active_layer_name.clone();
                    let cv = nav
                        .workspaces
                        .iter()
                        .find(|w| w.id == wid)
                        .and_then(|w| w.canvases.iter().find(|c| c.id == cid));
                    let ly = cv.and_then(|c| c.layers.iter().find(|l| l.name == lname));
                    match (cv, ly) {
                        (Some(cv_ref), Some(ly_ref)) => (
                            wid,
                            cid,
                            lname,
                            ly_ref.worktree_path.clone(),
                            ly_ref.camera.clone(),
                            ly_ref.nodes.clone(),
                            ly_ref.edges.clone(),
                            cv_ref.flow_runs.clone(),
                            cv_ref.workstreams.clone(),
                        ),
                        _ => return,
                    }
                };

                // Handle pan & cursor-centered zoom
                let mut camera_changed = false;
                if ui.rect_contains_pointer(viewport) {
                    let (scroll, zoom_delta, pointer_pos, space_down, middle_down) =
                        ctx.input(|i| {
                            (
                                i.smooth_scroll_delta,
                                i.zoom_delta(),
                                i.pointer.hover_pos().unwrap_or(viewport.center()),
                                i.key_down(egui::Key::Space),
                                i.pointer.button_down(egui::PointerButton::Middle),
                            )
                        });

                    if (zoom_delta - 1.0).abs() > 0.001 {
                        let old_zoom = camera.zoom;
                        let new_zoom = (old_zoom * zoom_delta).clamp(0.18, 2.5);
                        let rel = pointer_pos - viewport.min;
                        let world_pt = (rel - egui::vec2(camera.pan_x, camera.pan_y)) / old_zoom;
                        camera.zoom = new_zoom;
                        let new_pan = rel - world_pt * new_zoom;
                        camera.pan_x = new_pan.x;
                        camera.pan_y = new_pan.y;
                        camera_changed = true;
                    } else if self.focused_terminal_id.is_none()
                        && (scroll.x.abs() > 0.1 || scroll.y.abs() > 0.1)
                        && self.modal == ActiveModal::None
                    {
                        camera.pan_x += scroll.x;
                        camera.pan_y += scroll.y;
                        camera_changed = true;
                    }

                    if bg_resp.dragged()
                        && (self.tool == CanvasTool::Pan || space_down || middle_down)
                    {
                        let d = bg_resp.drag_delta();
                        camera.pan_x += d.x;
                        camera.pan_y += d.y;
                        camera_changed = true;
                    }
                }

                if bg_resp.clicked() && self.tool == CanvasTool::Select {
                    self.focused_terminal_id = None;
                    self.wiring_from_node = None;
                }

                // Freehand drawing tool (`CanvasTool::DrawStroke`)
                let mut mutations: Vec<CanvasMutation> = Vec::new();
                if self.tool == CanvasTool::DrawStroke {
                    if bg_resp.drag_started() {
                        self.active_stroke_points.clear();
                    }
                    if bg_resp.dragged() {
                        if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                            let wx = (pos.x - viewport.min.x - camera.pan_x) / camera.zoom;
                            let wy = (pos.y - viewport.min.y - camera.pan_y) / camera.zoom;
                            self.active_stroke_points.push([wx, wy]);
                        }
                    }
                    if bg_resp.drag_stopped() && self.active_stroke_points.len() >= 2 {
                        mutations.push(CanvasMutation::AddFreehandStroke(std::mem::take(
                            &mut self.active_stroke_points,
                        )));
                    }
                }

                let world_to_screen = |wx: f32, wy: f32| -> egui::Pos2 {
                    egui::pos2(
                        viewport.min.x + camera.pan_x + wx * camera.zoom,
                        viewport.min.y + camera.pan_y + wy * camera.zoom,
                    )
                };

                // 1. Draw Adaptive Satin Dot Grid
                let painter = ui.painter_at(viewport);
                let step = (36.0 * camera.zoom).max(14.0);
                let dot_col = egui::Color32::from_rgba_unmultiplied(
                    c.grid_dot[0],
                    c.grid_dot[1],
                    c.grid_dot[2],
                    c.grid_dot[3],
                );
                let start_x = viewport.min.x + camera.pan_x.rem_euclid(step);
                let start_y = viewport.min.y + camera.pan_y.rem_euclid(step);
                let mut gx = start_x;
                while gx < viewport.max.x {
                    let mut gy = start_y;
                    while gy < viewport.max.y {
                        painter.circle_filled(egui::pos2(gx, gy), 1.1, dot_col);
                        gy += step;
                    }
                    gx += step;
                }

                // 2. Render Background Spatial Zones (`Rectangle`), `Stroke`, `Label`, `TextBlock`
                for node in &nodes {
                    match &node.kind {
                        NodeKind::Rectangle(rd) => {
                            let tl = world_to_screen(node.x, node.y);
                            let br = world_to_screen(node.x + node.width, node.y + node.height);
                            let rect = egui::Rect::from_min_max(tl, br);
                            let rgb = parse_hex_rgb(&node.color_hex).unwrap_or([70, 133, 254]);
                            painter.rect(
                                rect,
                                egui::CornerRadius::same(14),
                                egui::Color32::from_rgba_unmultiplied(
                                    rgb[0],
                                    rgb[1],
                                    rgb[2],
                                    (rd.fill_alpha * 255.0) as u8,
                                ),
                                egui::Stroke::new(
                                    1.5,
                                    egui::Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], 120),
                                ),
                                egui::StrokeKind::Inside,
                            );
                            painter.text(
                                tl + egui::vec2(12.0, 10.0),
                                egui::Align2::LEFT_TOP,
                                format!("{}  {}", node.title, rd.subtitle),
                                egui::FontId::proportional((13.0 * camera.zoom).clamp(9.0, 20.0)),
                                egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                            );
                        }
                        NodeKind::Stroke(sd) => {
                            let rgb = parse_hex_rgb(&node.color_hex).unwrap_or([254, 187, 52]);
                            let pts: Vec<egui::Pos2> = sd
                                .points
                                .iter()
                                .map(|p| world_to_screen(p[0], p[1]))
                                .collect();
                            if pts.len() >= 2 {
                                painter.add(egui::Shape::line(
                                    pts,
                                    egui::Stroke::new(
                                        (sd.stroke_width * camera.zoom).max(1.5),
                                        egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                    ),
                                ));
                            }
                        }
                        _ => {}
                    }
                }
                if self.active_stroke_points.len() >= 2 {
                    let pts: Vec<egui::Pos2> = self
                        .active_stroke_points
                        .iter()
                        .map(|p| world_to_screen(p[0], p[1]))
                        .collect();
                    painter.add(egui::Shape::line(
                        pts,
                        egui::Stroke::new(2.5, egui::Color32::from_rgb(254, 187, 52)),
                    ));
                }

                // 3. Draw Cubic Bézier Connection Wires + Active Task Pulses
                let active_pairs: Vec<(String, String)> = self
                    .hub
                    .tasks
                    .read()
                    .unwrap()
                    .values()
                    .filter(|t| matches!(t.state, TaskState::Pending | TaskState::Delivered))
                    .map(|t| (t.sender_id.clone(), t.recipient_id.clone()))
                    .collect();
                let anim_t = (ctx.input(|i| i.time) as f32 * 0.75).fract();

                for edge in &edges {
                    let Some(na) = nodes.iter().find(|n| n.id == edge.from_id) else {
                        continue;
                    };
                    let Some(nb) = nodes.iter().find(|n| n.id == edge.to_id) else {
                        continue;
                    };
                    let (p1, p2) = if na.x + na.width * 0.5 <= nb.x + nb.width * 0.5 {
                        (
                            world_to_screen(na.x + na.width, na.y + na.height * 0.5),
                            world_to_screen(nb.x, nb.y + nb.height * 0.5),
                        )
                    } else {
                        (
                            world_to_screen(na.x, na.y + na.height * 0.5),
                            world_to_screen(nb.x + nb.width, nb.y + nb.height * 0.5),
                        )
                    };
                    let dx = ((p2.x - p1.x).abs() * 0.45).max(40.0 * camera.zoom);
                    let dir = if p2.x >= p1.x { 1.0 } else { -1.0 };
                    let c1 = egui::pos2(p1.x + dx * dir, p1.y);
                    let c2 = egui::pos2(p2.x - dx * dir, p2.y);

                    let busy = active_pairs.iter().any(|(s, r)| {
                        (s == &na.id && r == &nb.id) || (s == &nb.id && r == &na.id)
                    });
                    let wire_color = if busy {
                        egui::Color32::from_rgb(
                            c.semantic_running[0],
                            c.semantic_running[1],
                            c.semantic_running[2],
                        )
                    } else {
                        egui::Color32::from_rgba_unmultiplied(
                            c.accent_blue[0],
                            c.accent_blue[1],
                            c.accent_blue[2],
                            155,
                        )
                    };

                    let bezier = egui::epaint::CubicBezierShape::from_points_stroke(
                        [p1, c1, c2, p2],
                        false,
                        egui::Color32::TRANSPARENT,
                        egui::Stroke::new((2.0 * camera.zoom).clamp(1.2, 3.2), wire_color),
                    );
                    painter.add(bezier);

                    if busy {
                        let pulse_pos = eval_cubic_bezier(p1, c1, c2, p2, anim_t);
                        painter.circle_filled(pulse_pos, 4.5, wire_color);
                    }

                    // Midpoint disconnect button on right-click
                    let mid = eval_cubic_bezier(p1, c1, c2, p2, 0.5);
                    let hit_rect = egui::Rect::from_center_size(mid, egui::vec2(14.0, 14.0));
                    let w_resp = ui.interact(
                        hit_rect,
                        egui::Id::unique(("wire_hit", &edge.id)),
                        egui::Sense::click(),
                    );
                    if w_resp.secondary_clicked() {
                        mutations.push(CanvasMutation::RemoveEdge(edge.id.clone()));
                    }
                    w_resp.on_hover_text("Right-click wire to disconnect");
                }

                // Live wire preview when connecting two sockets
                if let Some(ref src_id) = self.wiring_from_node {
                    if let Some(src_node) = nodes.iter().find(|n| &n.id == src_id) {
                        if let Some(mouse_pos) = ctx.input(|i| i.pointer.hover_pos()) {
                            let p1 = world_to_screen(
                                src_node.x + src_node.width,
                                src_node.y + src_node.height * 0.5,
                            );
                            painter.line_segment(
                                [p1, mouse_pos],
                                egui::Stroke::new(
                                    2.0,
                                    egui::Color32::from_rgb(
                                        c.accent_blue[0],
                                        c.accent_blue[1],
                                        c.accent_blue[2],
                                    ),
                                ),
                            );
                        }
                    }
                }

                // 4. Render Interactive Foreground Nodes (Sorted by z_index)
                let mut ordered_nodes = nodes.clone();
                ordered_nodes.sort_by_key(|n| n.z_index);
                let semantic_overview = camera.zoom < 0.42;

                for node in &ordered_nodes {
                    if matches!(node.kind, NodeKind::Rectangle(_) | NodeKind::Stroke(_)) {
                        continue;
                    }
                    let tl = world_to_screen(node.x, node.y);
                    let size = egui::vec2(node.width * camera.zoom, node.height * camera.zoom);
                    let rect = egui::Rect::from_min_size(tl, size);
                    if !viewport.intersects(rect.expand(40.0)) {
                        continue;
                    }

                    let rgb = parse_hex_rgb(&node.color_hex).unwrap_or([70, 133, 254]);
                    let is_selected = self.selected_node_id.as_deref() == Some(node.id.as_str());

                    if semantic_overview {
                        // Semantic Zoom Bird's-Eye Architectural Tile
                        painter.rect(
                            rect,
                            egui::CornerRadius::same(8),
                            egui::Color32::from_rgb(
                                c.surface_node[0],
                                c.surface_node[1],
                                c.surface_node[2],
                            ),
                            egui::Stroke::new(
                                if is_selected { 2.0 } else { 1.2 },
                                egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                            ),
                            egui::StrokeKind::Inside,
                        );
                        painter.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            &node.title,
                            egui::FontId::proportional(12.0),
                            egui::Color32::from_rgb(
                                c.ink_primary[0],
                                c.ink_primary[1],
                                c.ink_primary[2],
                            ),
                        );
                        let tile_resp = ui.interact(
                            rect,
                            egui::Id::unique(("overview_tile", &node.id)),
                            egui::Sense::click_and_drag(),
                        );
                        if tile_resp.clicked() {
                            self.selected_node_id = Some(node.id.clone());
                        }
                        if tile_resp.dragged() {
                            let d = tile_resp.drag_delta() / camera.zoom;
                            mutations.push(CanvasMutation::MoveNode {
                                id: node.id.clone(),
                                dx: d.x,
                                dy: d.y,
                            });
                        }
                        continue;
                    }

                    // Full Interactive Node Rendering
                    self.render_interactive_node(
                        ctx,
                        ui,
                        node,
                        rect,
                        camera.zoom,
                        c,
                        rgb,
                        is_selected,
                        &project_dir,
                        &ordered_nodes,
                        &flow_runs,
                        &workstreams,
                        &mut mutations,
                    );
                }

                // 5. Forward direct keyboard events into the focused live PTY terminal!
                if let Some(ref term_id) = self.focused_terminal_id.clone() {
                    if self.modal == ActiveModal::None && !ctx.egui_wants_keyboard_input() {
                        self.forward_keyboard_to_pty(ctx, term_id);
                    }
                }

                // 6. Minimap HUD in bottom-right corner
                self.render_minimap_hud(&painter, viewport, &nodes, &camera, c);

                // Persist camera or node mutations
                if camera_changed || !mutations.is_empty() {
                    self.apply_canvas_mutations(
                        &ws_id,
                        &cv_id,
                        &ly_name,
                        camera_changed.then_some(camera),
                        mutations,
                    );
                }
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_interactive_node(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        node: &CanvasNode,
        rect: egui::Rect,
        zoom: f32,
        c: &SatinRoomColors,
        rgb: [u8; 3],
        is_selected: bool,
        project_dir: &PathBuf,
        all_nodes: &[CanvasNode],
        flow_runs: &std::collections::BTreeMap<String, Vec<FlowRunRecord>>,
        workstreams: &[Workstream],
        mutations: &mut Vec<CanvasMutation>,
    ) {
        let accent = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        let node_bg = egui::Color32::from_rgb(c.surface_node[0], c.surface_node[1], c.surface_node[2]);
        let hdr_bg = egui::Color32::from_rgb(
            c.surface_node_header[0],
            c.surface_node_header[1],
            c.surface_node_header[2],
        );
        let border_col = if is_selected {
            accent
        } else {
            egui::Color32::from_rgba_unmultiplied(
                c.border_strong[0],
                c.border_strong[1],
                c.border_strong[2],
                c.border_strong[3],
            )
        };

        // Label & TextBlock lightweight spatial cards
        if let NodeKind::Label(ref ld) = node.kind {
            let resp = ui.interact(
                rect,
                egui::Id::unique(("label_drag", &node.id)),
                egui::Sense::click_and_drag(),
            );
            ui.painter().text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                &node.title,
                egui::FontId::proportional((ld.font_size * zoom).clamp(12.0, 44.0)),
                accent,
            );
            if resp.dragged() {
                let d = resp.drag_delta() / zoom;
                mutations.push(CanvasMutation::MoveNode {
                    id: node.id.clone(),
                    dx: d.x,
                    dy: d.y,
                });
            }
            return;
        }

        // Card container + selection ring (node's corner 12px, selection ring +7 per Satin R2)
        if is_selected {
            ui.painter().rect_stroke(
                rect.expand(3.0),
                egui::CornerRadius::same(15),
                egui::Stroke::new(
                    1.5,
                    egui::Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], 110),
                ),
                egui::StrokeKind::Outside,
            );
        }
        ui.painter().rect(
            rect,
            egui::CornerRadius::same(12),
            node_bg,
            egui::Stroke::new(1.0, border_col),
            egui::StrokeKind::Inside,
        );

        // Connection ports (Left & Right sockets) for connectable nodes
        if matches!(node.kind.category(), "agent" | "note" | "portal") {
            for side_pt in [
                egui::pos2(rect.min.x, rect.center().y),
                egui::pos2(rect.max.x, rect.center().y),
            ] {
                ui.painter().circle(
                    side_pt,
                    5.5,
                    egui::Color32::from_rgb(c.well_field[0], c.well_field[1], c.well_field[2]),
                    egui::Stroke::new(1.5, accent),
                );
                let sock_rect = egui::Rect::from_center_size(side_pt, egui::vec2(14.0, 14.0));
                let s_resp = ui.interact(
                    sock_rect,
                    egui::Id::unique(("sock", &node.id, side_pt.x as i32)),
                    egui::Sense::click(),
                );
                if s_resp.clicked() {
                    if let Some(prev) = self.wiring_from_node.take() {
                        if prev != node.id {
                            mutations.push(CanvasMutation::AddEdge {
                                from_id: prev,
                                to_id: node.id.clone(),
                            });
                        }
                    } else {
                        self.wiring_from_node = Some(node.id.clone());
                    }
                }
                s_resp.on_hover_text("Click socket to wire nodes (`mao connect`)");
            }
        }

        // Header Drag Strip
        let hdr_h = 32.0;
        let hdr_rect = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), hdr_h));
        ui.painter().rect_filled(
            hdr_rect,
            egui::CornerRadius {
                nw: 12,
                ne: 12,
                sw: 0,
                se: 0,
            },
            hdr_bg,
        );

        let drag_strip = egui::Rect::from_min_size(
            hdr_rect.min,
            egui::vec2((hdr_rect.width() - 210.0).max(80.0), hdr_h),
        );
        let hdr_resp = ui.interact(
            drag_strip,
            egui::Id::unique(("node_hdr_drag", &node.id)),
            egui::Sense::click_and_drag(),
        );
        if hdr_resp.clicked() {
            self.selected_node_id = Some(node.id.clone());
            mutations.push(CanvasMutation::BringToFront(node.id.clone()));
            if matches!(node.kind, NodeKind::Terminal(_)) {
                self.focused_terminal_id = Some(node.id.clone());
                self.composer_target_id = Some(node.id.clone());
            } else {
                self.focused_terminal_id = None;
            }
        }
        if hdr_resp.dragged() {
            let d = hdr_resp.drag_delta() / zoom;
            mutations.push(CanvasMutation::MoveNode {
                id: node.id.clone(),
                dx: d.x,
                dy: d.y,
            });
        }

        // Render Header Controls inside `hdr_rect`
        let canvas_clip = ui.clip_rect();
        let wide_hdr = hdr_rect.width() >= 340.0;
        let right_reserve = match &node.kind {
            NodeKind::Terminal(_) if wide_hdr => 205.0,
            NodeKind::Terminal(_) => 112.0,
            _ => 56.0,
        };
        let title_clip = egui::Rect::from_min_max(
            hdr_rect.min,
            egui::pos2(
                (hdr_rect.max.x - right_reserve).max(hdr_rect.min.x + 48.0),
                hdr_rect.max.y,
            ),
        )
        .intersect(canvas_clip);

        let ink_primary =
            egui::Color32::from_rgb(c.ink_primary[0], c.ink_primary[1], c.ink_primary[2]);

        let mut title_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(hdr_rect.shrink2(egui::vec2(10.0, 4.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        title_ui.set_clip_rect(title_clip);
        let (dot_rect, _) =
            title_ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
        title_ui
            .painter()
            .circle_filled(dot_rect.center(), 4.2, accent);
        title_ui.label(egui::RichText::new(&node.title).strong().color(ink_primary));

        let mut hdr_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(hdr_rect.shrink2(egui::vec2(8.0, 4.0)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        hdr_ui.set_clip_rect(hdr_rect.intersect(canvas_clip));
        if hdr_ui
            .small_button("×")
            .on_hover_text("Remove node")
            .clicked()
        {
            mutations.push(CanvasMutation::RemoveNode(node.id.clone()));
        }
        if hdr_ui
            .small_button("•")
            .on_hover_text("Connect wire from this node")
            .clicked()
        {
            if let Some(prev) = self.wiring_from_node.take() {
                if prev != node.id {
                    mutations.push(CanvasMutation::AddEdge {
                        from_id: prev,
                        to_id: node.id.clone(),
                    });
                }
            } else {
                self.wiring_from_node = Some(node.id.clone());
            }
        }
        if let NodeKind::Terminal(ref t) = node.kind {
            if wide_hdr {
                let asleep = t.lifecycle == AgentLifecycle::Sleeping;
                if hdr_ui
                    .small_button(if asleep { "Wake" } else { "Zz" })
                    .on_hover_text(if asleep { "Wake agent" } else { "Sleep agent" })
                    .clicked()
                {
                    mutations.push(CanvasMutation::SleepOrWakeTerminal(
                        node.id.clone(),
                        !asleep,
                    ));
                }
            }
            if hdr_ui
                .small_button("↻")
                .on_hover_text("Start / Restart terminal")
                .clicked()
            {
                mutations.push(CanvasMutation::RestartTerminal(node.id.clone()));
            }
            if wide_hdr
                && hdr_ui
                    .selectable_label(t.acp_mode, "ACP")
                    .on_hover_text("Toggle ACP trace view")
                    .clicked()
            {
                mutations.push(CanvasMutation::ToggleAcpMode(node.id.clone()));
            }
            if hdr_ui
                .selectable_label(t.chat_mode, "Chat")
                .on_hover_text("Toggle 7-colour MAO Chat thread overlay")
                .clicked()
            {
                mutations.push(CanvasMutation::ToggleChatMode(node.id.clone()));
            }
            if wide_hdr
                && hdr_ui
                    .selectable_label(t.orchestrator, "Orch")
                    .on_hover_text("Grant/revoke Orchestrator permission on this terminal")
                    .clicked()
            {
                mutations.push(CanvasMutation::ToggleOrchestrator(node.id.clone()));
            }
        }

        // Body Content Area
        let body_rect = egui::Rect::from_min_max(
            egui::pos2(rect.min.x + 8.0, rect.min.y + hdr_h + 4.0),
            egui::pos2(rect.max.x - 8.0, rect.max.y - 8.0),
        );
        if body_rect.height() < 20.0 || body_rect.width() < 40.0 {
            return;
        }
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        body_ui.set_clip_rect(body_rect.intersect(canvas_clip));

        match &node.kind {
            NodeKind::Terminal(t) => {
                self.render_terminal_node_body(
                    &mut body_ui,
                    &node.id,
                    t,
                    body_rect,
                    c,
                    mutations,
                );
            }
            NodeKind::Note(nd) => {
                self.render_note_node_body(
                    &mut body_ui,
                    &node.id,
                    &node.title,
                    nd,
                    flow_runs,
                    c,
                    mutations,
                );
            }
            NodeKind::Binder(bd) => {
                self.render_binder_node_body(&mut body_ui, &node.id, bd, all_nodes, mutations);
            }
            NodeKind::Portal(bp) => {
                self.render_browser_portal_body(ctx, &mut body_ui, &node.id, bp, mutations);
            }
            NodeKind::HostedApp(ap) => {
                self.render_hosted_app_body(ctx, &mut body_ui, &node.id, ap, mutations);
            }
            NodeKind::Device(dp) => {
                self.render_device_portal_body(ctx, &mut body_ui, &node.id, dp, mutations);
            }
            NodeKind::FileTree(ft) => {
                self.render_file_tree_body(&mut body_ui, ft, project_dir, mutations);
            }
            NodeKind::ProjectFile(pf) => {
                self.render_project_file_body(&mut body_ui, &node.id, pf, project_dir);
            }
            NodeKind::Changes(ch) => {
                self.render_git_changes_body(&mut body_ui, &node.id, ch, project_dir, c, mutations);
            }
            NodeKind::Team(_) => {
                self.render_team_matrix_body(&mut body_ui, all_nodes, workstreams);
            }
            NodeKind::TextBlock(tb) => {
                let mut txt = tb.text.clone();
                if body_ui
                    .add_sized(
                        body_rect.size(),
                        egui::TextEdit::multiline(&mut txt).frame(egui::Frame::NONE),
                    )
                    .changed()
                {
                    mutations.push(CanvasMutation::UpdateTextBlock(node.id.clone(), txt));
                }
            }
            _ => {}
        }

        // Bottom-Right Resize Handle Grip
        let grip_rect = egui::Rect::from_min_size(
            egui::pos2(rect.max.x - 14.0, rect.max.y - 14.0),
            egui::vec2(14.0, 14.0),
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.max.x - 10.0, rect.max.y - 3.0),
                egui::pos2(rect.max.x - 3.0, rect.max.y - 10.0),
            ],
            egui::Stroke::new(1.2, border_col),
        );
        let grip_resp = ui.interact(
            grip_rect,
            egui::Id::unique(("node_resize_grip", &node.id)),
            egui::Sense::drag(),
        );
        if grip_resp.dragged() {
            let d = grip_resp.drag_delta() / zoom;
            mutations.push(CanvasMutation::ResizeNode {
                id: node.id.clone(),
                w: (node.width + d.x).max(240.0),
                h: (node.height + d.y).max(150.0),
            });
        }
    }

    fn render_terminal_node_body(
        &mut self,
        ui: &mut egui::Ui,
        node_id: &str,
        t: &TerminalNodeData,
        body_rect: egui::Rect,
        c: &SatinRoomColors,
        mutations: &mut Vec<CanvasMutation>,
    ) {
        // Status sub-header line
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(t.preset.label())
                    .size(11.0)
                    .color(egui::Color32::from_rgb(
                        c.ink_secondary[0],
                        c.ink_secondary[1],
                        c.ink_secondary[2],
                    )),
            );
            if let Some(ref role) = t.role {
                ui.label(egui::RichText::new(format!("· {role}")).size(11.0));
            }
            if let Some(ref ws) = t.active_workstream {
                ui.code(ws);
            }
            let (st_txt, st_rgb) = match &t.turn_state {
                TurnState::Working => ("● working", c.semantic_running),
                TurnState::Waiting => ("◐ waiting", c.semantic_waiting),
                TurnState::NeedsApproval(_) => ("⚠ needs approval", c.semantic_waiting),
                TurnState::Failed(_) => ("✕ failed", c.semantic_error),
                _ => {
                    if t.lifecycle == AgentLifecycle::Sleeping {
                        ("☾ asleep", c.ink_tertiary)
                    } else if self.pty.is_alive(node_id) {
                        ("● live", c.semantic_running)
                    } else {
                        ("○ draft", c.ink_tertiary)
                    }
                }
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(st_txt)
                        .size(11.0)
                        .color(egui::Color32::from_rgb(st_rgb[0], st_rgb[1], st_rgb[2])),
                );
            });
        });

        if t.chat_mode {
            // 7-Colour Ribbon MAO Chat Thread Overlay (`mao-chat`)
            ui.horizontal(|ui| {
                for col in ThreadColor::ALL {
                    let crgb = col.rgb();
                    let active = t.active_thread == col;
                    let label = if active {
                        format!("● {}", col.as_str())
                    } else {
                        "●".to_string()
                    };
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new(label)
                                .size(11.0)
                                .color(egui::Color32::from_rgb(crgb[0], crgb[1], crgb[2])),
                        ))
                        .clicked()
                    {
                        mutations.push(CanvasMutation::SetThreadColor(node_id.to_string(), col));
                    }
                }
            });
            ui.separator();

            let entries = t
                .threads
                .get(&t.active_thread)
                .cloned()
                .unwrap_or_default();
            egui::ScrollArea::vertical()
                .id_salt(("chat_scroll", node_id))
                .max_height((body_rect.height() - 56.0).max(60.0))
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if entries.is_empty() {
                        ui.label(
                            egui::RichText::new(format!(
                                "Thread `{}` is ready. Send a message from the composer below; the agent replies via `mao say`.",
                                t.active_thread.as_str()
                            ))
                            .size(12.0)
                            .color(egui::Color32::from_rgb(
                                c.ink_tertiary[0],
                                c.ink_tertiary[1],
                                c.ink_tertiary[2],
                            )),
                        );
                    }
                    for m in entries {
                        let bubble_fill = if m.from_user {
                            egui::Color32::from_rgba_unmultiplied(
                                c.accent_blue[0],
                                c.accent_blue[1],
                                c.accent_blue[2],
                                38,
                            )
                        } else {
                            egui::Color32::from_rgb(
                                c.surface_card[0],
                                c.surface_card[1],
                                c.surface_card[2],
                            )
                        };
                        egui::Frame::NONE
                            .fill(bubble_fill)
                            .corner_radius(egui::CornerRadius::same(10))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                ui.strong(if m.from_user { "You" } else { "Agent" });
                                if !m.trace_steps.is_empty() {
                                    ui.collapsing(
                                        format!("{} step(s)", m.trace_steps.len()),
                                        |ui| {
                                            for st in &m.trace_steps {
                                                let desc = match &st.kind {
                                                    ChatProgressKind::Plain => st.text.clone(),
                                                    ChatProgressKind::Read { path } => {
                                                        format!("Read `{path}` {}", st.text)
                                                    }
                                                    ChatProgressKind::Ran { command, failed } => {
                                                        if let Some(f) = failed {
                                                            format!("Ran `{command}` (failed: {f})")
                                                        } else {
                                                            format!("Ran `{command}`")
                                                        }
                                                    }
                                                    ChatProgressKind::Asked { peer } => {
                                                        format!("Asked @{peer} {}", st.text)
                                                    }
                                                };
                                                ui.label(egui::RichText::new(desc).size(11.0));
                                            }
                                        },
                                    );
                                }
                                if !m.text.is_empty() {
                                    ui.label(&m.text);
                                }
                                for att in &m.attachments {
                                    ui.code(format!("📎 {}", att.name));
                                }
                            });
                        ui.add_space(4.0);
                    }
                });
            return;
        }

        if t.acp_mode {
            let steps = self.pty.acp_trace_steps(node_id);
            ui.label(
                egui::RichText::new(format!("ACP Protocol Trace ({} events)", steps.len()))
                    .size(11.0)
                    .strong(),
            );
            for s in steps.iter().rev().take(4) {
                ui.code(format!("{} · {}", s.label, s.detail.as_deref().unwrap_or("")));
            }
        }

        // Live GPU Monospace Terminal Well (`vt100` ANSI 256-color / TrueColor grid)
        let well_rect = ui.available_rect_before_wrap();
        let is_focused = self.focused_terminal_id.as_deref() == Some(node_id);
        ui.painter().rect(
            well_rect,
            egui::CornerRadius::same(8),
            egui::Color32::from_rgb(c.well_terminal[0], c.well_terminal[1], c.well_terminal[2]),
            egui::Stroke::new(
                1.0,
                if is_focused {
                    egui::Color32::from_rgb(c.accent_blue[0], c.accent_blue[1], c.accent_blue[2])
                } else {
                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 20)
                },
            ),
            egui::StrokeKind::Inside,
        );

        let term_resp = ui.interact(
            well_rect,
            egui::Id::unique(("pty_well_click", node_id)),
            egui::Sense::click(),
        );
        if term_resp.clicked() {
            self.selected_node_id = Some(node_id.to_string());
            self.focused_terminal_id = Some(node_id.to_string());
            self.composer_target_id = Some(node_id.to_string());
            if !self.pty.is_alive(node_id) {
                mutations.push(CanvasMutation::RestartTerminal(node_id.to_string()));
            }
        }

        let char_w = 7.2f32;
        let line_h = 15.0f32;
        let inner = well_rect.shrink(6.0);
        let target_cols = ((inner.width() / char_w).floor() as u16).clamp(28, 220);
        let target_rows = ((inner.height() / line_h).floor() as u16).clamp(8, 80);

        if let Some(grid) = self.pty.snapshot_grid(node_id) {
            if grid.cols != target_cols || grid.rows != target_rows {
                let _ = self.pty.resize(node_id, target_rows, target_cols);
            }
            let painter = ui.painter().with_clip_rect(inner);
            let font = egui::FontId::monospace(12.0);
            for (r_idx, row) in grid.lines.iter().take(target_rows as usize).enumerate() {
                let y = inner.min.y + (r_idx as f32) * line_h;
                // Group contiguous same-color runs per row for fast GPU batching!
                let mut run_start = 0usize;
                let mut run_str = String::new();
                let mut run_fg = [229u8, 232, 238];

                for (c_idx, cell) in row.iter().take(target_cols as usize).enumerate() {
                    if let Some(bg) = cell.bg {
                        let cell_rect = egui::Rect::from_min_size(
                            egui::pos2(inner.min.x + (c_idx as f32) * char_w, y),
                            egui::vec2(char_w + 0.5, line_h),
                        );
                        painter.rect_filled(
                            cell_rect,
                            0,
                            egui::Color32::from_rgb(bg[0], bg[1], bg[2]),
                        );
                    }
                    if run_str.is_empty() {
                        run_start = c_idx;
                        run_fg = cell.fg;
                        run_str.push(cell.ch);
                    } else if cell.fg == run_fg {
                        run_str.push(cell.ch);
                    } else {
                        if run_str.chars().any(|ch| ch != ' ') {
                            painter.text(
                                egui::pos2(inner.min.x + (run_start as f32) * char_w, y),
                                egui::Align2::LEFT_TOP,
                                &run_str,
                                font.clone(),
                                egui::Color32::from_rgb(run_fg[0], run_fg[1], run_fg[2]),
                            );
                        }
                        run_str.clear();
                        run_start = c_idx;
                        run_fg = cell.fg;
                        run_str.push(cell.ch);
                    }
                }
                if !run_str.is_empty() && run_str.chars().any(|ch| ch != ' ') {
                    painter.text(
                        egui::pos2(inner.min.x + (run_start as f32) * char_w, y),
                        egui::Align2::LEFT_TOP,
                        &run_str,
                        font.clone(),
                        egui::Color32::from_rgb(run_fg[0], run_fg[1], run_fg[2]),
                    );
                }
            }

            // Draw Terminal Cursor
            if is_focused && grid.alive {
                let cx = inner.min.x + (grid.cursor_col as f32) * char_w;
                let cy = inner.min.y + (grid.cursor_row as f32) * line_h;
                let cur_rect = egui::Rect::from_min_size(egui::pos2(cx, cy), egui::vec2(char_w, line_h - 1.0));
                painter.rect_filled(
                    cur_rect,
                    1,
                    egui::Color32::from_rgba_unmultiplied(
                        c.accent_blue[0],
                        c.accent_blue[1],
                        c.accent_blue[2],
                        180,
                    ),
                );
            }
        } else {
            ui.painter().text(
                inner.center(),
                egui::Align2::CENTER_CENTER,
                "Click terminal or press ↻ to start live PTY session",
                egui::FontId::monospace(12.0),
                egui::Color32::from_rgb(140, 146, 160),
            );
        }
    }

    fn forward_keyboard_to_pty(&self, ctx: &egui::Context, node_id: &str) {
        if !self.pty.is_alive(node_id) {
            return;
        }
        let mut bytes_to_send: Vec<u8> = Vec::new();
        ctx.input(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::Paste(pasted) => {
                        bytes_to_send.extend_from_slice(pasted.as_bytes());
                    }
                    egui::Event::Text(txt) => {
                        if !i.modifiers.command && !i.modifiers.ctrl {
                            bytes_to_send.extend_from_slice(txt.as_bytes());
                        }
                    }
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        if modifiers.ctrl {
                            match key {
                                egui::Key::C => bytes_to_send.push(0x03),
                                egui::Key::D => bytes_to_send.push(0x04),
                                egui::Key::L => bytes_to_send.push(0x0c),
                                egui::Key::U => bytes_to_send.push(0x15),
                                egui::Key::Z => bytes_to_send.push(0x1a),
                                _ => {}
                            }
                        } else if !modifiers.command {
                            match key {
                                egui::Key::Enter => bytes_to_send.push(b'\r'),
                                egui::Key::Backspace => bytes_to_send.push(0x7f),
                                egui::Key::Tab => bytes_to_send.push(b'\t'),
                                egui::Key::Escape => bytes_to_send.push(0x1b),
                                egui::Key::ArrowUp => bytes_to_send.extend_from_slice(b"\x1b[A"),
                                egui::Key::ArrowDown => bytes_to_send.extend_from_slice(b"\x1b[B"),
                                egui::Key::ArrowRight => bytes_to_send.extend_from_slice(b"\x1b[C"),
                                egui::Key::ArrowLeft => bytes_to_send.extend_from_slice(b"\x1b[D"),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        });
        if !bytes_to_send.is_empty() {
            let _ = self.pty.write_bytes(node_id, &bytes_to_send);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_note_node_body(
        &mut self,
        ui: &mut egui::Ui,
        node_id: &str,
        node_title: &str,
        nd: &NoteNodeData,
        flow_runs: &std::collections::BTreeMap<String, Vec<FlowRunRecord>>,
        c: &SatinRoomColors,
        mutations: &mut Vec<CanvasMutation>,
    ) {
        let is_editing = self.editing_note_ids.contains(node_id);
        let has_flow = nd.has_flow();

        ui.horizontal(|ui| {
            if ui
                .selectable_label(is_editing, if is_editing { "✓ Done" } else { "✎ Edit" })
                .clicked()
            {
                if is_editing {
                    self.editing_note_ids.remove(node_id);
                } else {
                    self.editing_note_ids.insert(node_id.to_string());
                }
            }
            if ui
                .selectable_label(nd.locked, if nd.locked { "🔒 Locked" } else { "🔓" })
                .clicked()
            {
                mutations.push(CanvasMutation::ToggleNoteLock(node_id.to_string()));
            }
            if has_flow {
                ui.label(
                    egui::RichText::new("FLOW PLAN (agent read-only)")
                        .size(10.5)
                        .color(egui::Color32::from_rgb(
                            c.semantic_review[0],
                            c.semantic_review[1],
                            c.semantic_review[2],
                        )),
                );
            }
        });
        ui.separator();

        if is_editing {
            let mut draft = nd.content.clone();
            egui::ScrollArea::vertical()
                .id_salt(("note_edit_scroll", node_id))
                .show(ui, |ui| {
                    if ui
                        .add_sized(
                            ui.available_size(),
                            egui::TextEdit::multiline(&mut draft).code_editor(),
                        )
                        .changed()
                    {
                        mutations.push(CanvasMutation::UpdateNoteContent(
                            node_id.to_string(),
                            draft,
                        ));
                    }
                });
            return;
        }

        if has_flow {
            // Visual Flow Stage Graph & Interactive Runner (`mao-flows`)
            let rep = parse_and_check_flow_markdown(&nd.content, node_title);
            if let Some(ref fl) = rep.flow {
                let active_run = flow_runs.get(&fl.name).and_then(|v| v.first());
                ui.horizontal(|ui| {
                    let is_running = active_run
                        .map(|r| matches!(r.state, FlowRunState::Running | FlowRunState::NeedsPerson))
                        .unwrap_or(false);
                    if !is_running {
                        if ui.button("▶ Start").clicked() {
                            let inp = self.flow_input_buffers.get(&fl.name).cloned();
                            mutations.push(CanvasMutation::StartFlow {
                                flow_name: fl.name.clone(),
                                input: inp,
                            });
                        }
                    } else if ui.button("■ Stop").clicked() {
                        mutations.push(CanvasMutation::StopFlow(fl.name.clone()));
                    }
                    if ui.small_button("Runs").clicked() {
                        self.modal = ActiveModal::FlowRuns {
                            flow_name: fl.name.clone(),
                        };
                    }
                });

                if fl.uses_input {
                    let buf = self
                        .flow_input_buffers
                        .entry(fl.name.clone())
                        .or_default();
                    ui.add(
                        egui::TextEdit::singleline(buf)
                            .desired_width(f32::INFINITY)
                            .hint_text("{{input}} for this flow run..."),
                    );
                }

                // Interactive `ask the person` buttons right on the flow note!
                if let Some(run) = active_run {
                    if run.state == FlowRunState::NeedsPerson {
                        egui::Frame::NONE
                            .fill(egui::Color32::from_rgba_unmultiplied(
                                c.semantic_waiting[0],
                                c.semantic_waiting[1],
                                c.semantic_waiting[2],
                                40,
                            ))
                            .corner_radius(egui::CornerRadius::same(8))
                            .inner_margin(egui::Margin::same(6))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(
                                        run.person_prompt
                                            .as_deref()
                                            .unwrap_or("Flow waiting for your choice:"),
                                    )
                                    .strong()
                                    .color(egui::Color32::from_rgb(
                                        c.ink_primary[0],
                                        c.ink_primary[1],
                                        c.ink_primary[2],
                                    )),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    for oc in &run.person_outcomes {
                                        if ui.button(oc).clicked() {
                                            mutations.push(CanvasMutation::AnswerFlowPerson {
                                                flow_name: fl.name.clone(),
                                                outcome: oc.clone(),
                                            });
                                        }
                                    }
                                });
                            });
                    }
                }

                egui::ScrollArea::vertical()
                    .id_salt(("flow_stages_scroll", node_id))
                    .show(ui, |ui| {
                        for st in &fl.stages {
                            let is_curr = active_run
                                .map(|r| {
                                    matches!(r.state, FlowRunState::Running | FlowRunState::NeedsPerson)
                                        && r.current_stage == st.name
                                })
                                .unwrap_or(false);
                            let prefix = if is_curr { "▶" } else { "•" };
                            ui.label(
                                egui::RichText::new(format!(
                                    "{prefix} {} : {}",
                                    st.name,
                                    st.actor.display()
                                ))
                                .strong()
                                .size(12.0),
                            );
                            for ar in &st.arrows {
                                let lim = ar
                                    .max_times
                                    .map(|n| format!(" (≤{n}x)"))
                                    .unwrap_or_default();
                                let lbl = match &ar.outcome {
                                    Some(o) => format!("    ↳ {o} → {}{lim}", ar.target),
                                    None => format!("    ↳ → {}{lim}", ar.target),
                                };
                                ui.label(egui::RichText::new(lbl).size(11.0));
                            }
                        }
                        for p in &rep.problems {
                            ui.colored_label(
                                egui::Color32::from_rgb(
                                    c.semantic_error[0],
                                    c.semantic_error[1],
                                    c.semantic_error[2],
                                ),
                                format!("[{}] line {}: {}", p.severity, p.line, p.message),
                            );
                        }
                    });
            }
            return;
        }

        // Clean Markdown Note Preview (Satin Decision A15/A20: 13px body, 16/14/13 headings)
        egui::ScrollArea::vertical()
            .id_salt(("note_md_scroll", node_id))
            .show(ui, |ui| {
                for line in nd.content.lines() {
                    if let Some(h1) = line.strip_prefix("# ") {
                        ui.label(egui::RichText::new(h1).size(16.0).strong());
                    } else if let Some(h2) = line.strip_prefix("## ") {
                        ui.label(egui::RichText::new(h2).size(14.0).strong());
                    } else if let Some(h3) = line.strip_prefix("### ") {
                        ui.label(egui::RichText::new(h3).size(13.0).strong());
                    } else if let Some(item) = line.strip_prefix("- ") {
                        ui.label(egui::RichText::new(format!("  • {item}")).size(13.0));
                    } else {
                        ui.label(egui::RichText::new(line).size(13.0));
                    }
                }
            });
    }

    fn render_binder_node_body(
        &mut self,
        ui: &mut egui::Ui,
        binder_id: &str,
        bd: &BinderNodeData,
        all_nodes: &[CanvasNode],
        mutations: &mut Vec<CanvasMutation>,
    ) {
        if bd.note_ids.is_empty() {
            ui.label("Empty binder. Stack notes here with `mao note stack \"Note\" \"Binder\"`.");
            return;
        }
        let active_id = bd
            .active_note_id
            .clone()
            .or_else(|| bd.note_ids.first().cloned())
            .unwrap_or_default();

        ui.horizontal_wrapped(|ui| {
            for nid in &bd.note_ids {
                let title = all_nodes
                    .iter()
                    .find(|n| &n.id == nid)
                    .map(|n| n.title.as_str())
                    .unwrap_or(nid.as_str());
                if ui.selectable_label(*nid == active_id, title).clicked() {
                    mutations.push(CanvasMutation::SelectBinderTab(
                        binder_id.to_string(),
                        nid.clone(),
                    ));
                }
            }
            if !active_id.is_empty() && ui.small_button("Unstack").clicked() {
                mutations.push(CanvasMutation::UnstackFromBinder(
                    binder_id.to_string(),
                    active_id.clone(),
                ));
            }
        });
        ui.separator();

        if let Some(note_node) = all_nodes.iter().find(|n| n.id == active_id) {
            if let NodeKind::Note(ref nd) = note_node.kind {
                egui::ScrollArea::vertical()
                    .id_salt(("binder_body", binder_id))
                    .show(ui, |ui| {
                        ui.label(&nd.content);
                    });
            }
        }
    }

    fn render_browser_portal_body(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        node_id: &str,
        bp: &BrowserPortalData,
        mutations: &mut Vec<CanvasMutation>,
    ) {
        let mut url_edit = bp.url.clone();
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut url_edit)
                    .desired_width((ui.available_width() - 185.0).max(80.0)),
            );
            if r.changed() {
                mutations.push(CanvasMutation::UpdatePortalUrl(
                    node_id.to_string(),
                    url_edit.clone(),
                ));
            }
            if ui.small_button("Go").clicked() {
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "navigate".to_string(),
                    args: vec![url_edit],
                });
            }
            if ui.small_button("Snap").on_hover_text("Accessibility @e snapshot").clicked() {
                self.open_portal_snapshots.insert(node_id.to_string());
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "snapshot".to_string(),
                    args: Vec::new(),
                });
            }
            if ui.small_button("Shot").clicked() {
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "screenshot".to_string(),
                    args: Vec::new(),
                });
            }
            if ui
                .small_button("✂ Grab")
                .on_hover_text("Crop screenshot and attach to Prompt Composer")
                .clicked()
            {
                if let Some(ref shot) = bp.last_screenshot {
                    if shot.exists() {
                        let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
                        let dest = attachments_dir().join(format!("grab-{ts}.png"));
                        if std::fs::copy(shot, &dest).is_ok() {
                            self.composer_attachments.push(dest);
                            self.toast("Attached portal grab PNG to Prompt Composer.");
                        }
                    }
                }
            }
        });

        if self.open_portal_snapshots.contains(node_id) && !bp.last_snapshot.is_empty() {
            ui.horizontal(|ui| {
                ui.strong(format!("DOM Snapshot ({} @e refs)", bp.last_snapshot.len()));
                if ui.small_button("Hide").clicked() {
                    self.open_portal_snapshots.remove(node_id);
                }
            });
            egui::ScrollArea::vertical()
                .id_salt(("bp_snap", node_id))
                .max_height(90.0)
                .show(ui, |ui| {
                    for e in &bp.last_snapshot {
                        ui.code(format!(
                            "{} {} \"{}\" [{},{} {}x{}]",
                            e.ref_id, e.role, e.name, e.x, e.y, e.w, e.h
                        ));
                    }
                });
        }

        if let Some(ref shot_path) = bp.last_screenshot {
            if let Some(tex) = self.load_file_texture(ctx, node_id, shot_path) {
                let avail = ui.available_size().max(egui::vec2(40.0, 40.0));
                let img_resp = ui.add(
                    egui::Image::from_texture((tex.id(), tex.resolution_vec2()))
                        .max_size(avail)
                        .corner_radius(6)
                        .sense(egui::Sense::click_and_drag()),
                );
                let img_rect = img_resp.rect;

                if self.tool == CanvasTool::GrabPortal {
                    if img_resp.drag_started() {
                        if let Some(start) = img_resp.interact_pointer_pos() {
                            self.grab_portal_drag = Some((
                                node_id.to_string(),
                                start,
                                egui::Rect::from_two_pos(start, start),
                            ));
                        }
                    }
                    if img_resp.dragged() {
                        if let (Some(curr), Some((ref gid, start, ref mut sel_rect))) =
                            (img_resp.interact_pointer_pos(), &mut self.grab_portal_drag)
                        {
                            if gid == node_id {
                                *sel_rect =
                                    egui::Rect::from_two_pos(*start, curr).intersect(img_rect);
                            }
                        }
                    }
                    if let Some((ref gid, _, sel_rect)) = self.grab_portal_drag {
                        if gid == node_id {
                            ui.painter().rect(
                                sel_rect,
                                egui::CornerRadius::same(4),
                                egui::Color32::from_rgba_unmultiplied(70, 133, 254, 48),
                                egui::Stroke::new(1.5, egui::Color32::from_rgb(70, 133, 254)),
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                    if img_resp.drag_stopped() {
                        if let Some((gid, _, sel_rect)) = self.grab_portal_drag.take() {
                            if gid == node_id && sel_rect.width() > 6.0 && sel_rect.height() > 6.0 {
                                if let Ok(bytes) = std::fs::read(shot_path) {
                                    if let Ok(dyn_img) = image::load_from_memory(&bytes) {
                                        let sx = dyn_img.width() as f32 / img_rect.width().max(1.0);
                                        let sy =
                                            dyn_img.height() as f32 / img_rect.height().max(1.0);
                                        let cx = ((sel_rect.min.x - img_rect.min.x) * sx)
                                            .max(0.0) as u32;
                                        let cy = ((sel_rect.min.y - img_rect.min.y) * sy)
                                            .max(0.0) as u32;
                                        let cw = ((sel_rect.width() * sx) as u32)
                                            .clamp(1, dyn_img.width().saturating_sub(cx).max(1));
                                        let ch = ((sel_rect.height() * sy) as u32)
                                            .clamp(1, dyn_img.height().saturating_sub(cy).max(1));
                                        let cropped = dyn_img.crop_imm(cx, cy, cw, ch);
                                        let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
                                        let dest =
                                            attachments_dir().join(format!("grab-crop-{ts}.png"));
                                        if cropped.save(&dest).is_ok() {
                                            self.composer_attachments.push(dest);
                                            // Match nearest @e ref inside the grabbed crop region
                                            let scale_dom_x =
                                                bp.viewport_w as f32 / img_rect.width().max(1.0);
                                            let scale_dom_y = bp.viewport_h as f32
                                                / img_rect.height().max(1.0);
                                            let dom_cx = (sel_rect.center().x - img_rect.min.x)
                                                * scale_dom_x;
                                            let dom_cy = (sel_rect.center().y - img_rect.min.y)
                                                * scale_dom_y;
                                            if let Some(hit) = bp.last_snapshot.iter().find(|e| {
                                                dom_cx >= e.x as f32
                                                    && dom_cx <= (e.x + e.w) as f32
                                                    && dom_cy >= e.y as f32
                                                    && dom_cy <= (e.y + e.h) as f32
                                            }) {
                                                if !self.composer_text.is_empty() {
                                                    self.composer_text.push(' ');
                                                }
                                                self.composer_text.push_str(&format!(
                                                    "[Portal {} {} \"{}\"]",
                                                    hit.ref_id, hit.role, hit.name
                                                ));
                                            }
                                            self.toast(
                                                "Grabbed cropped portal region + @e element into Composer!",
                                            );
                                        }
                                    }
                                }
                                self.tool = CanvasTool::Select;
                            }
                        }
                    }
                }
                return;
            }
        }
        ui.centered_and_justified(|ui| {
            ui.label("Click Go or Shot to stream headless CDP browser viewport");
        });
    }

    fn render_hosted_app_body(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        node_id: &str,
        ap: &HostedAppData,
        mutations: &mut Vec<CanvasMutation>,
    ) {
        ui.horizontal(|ui| {
            ui.code(&ap.program);
            ui.label(egui::RichText::new(ap.state.display()).size(11.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Shot").clicked() {
                    mutations.push(CanvasMutation::TriggerPortalOp {
                        node_id: node_id.to_string(),
                        verb: "screenshot".to_string(),
                        args: Vec::new(),
                    });
                }
                if ui.small_button("Snap").clicked() {
                    mutations.push(CanvasMutation::TriggerPortalOp {
                        node_id: node_id.to_string(),
                        verb: "snapshot".to_string(),
                        args: Vec::new(),
                    });
                }
                if ui.small_button("▶ Relaunch").clicked() {
                    mutations.push(CanvasMutation::TriggerPortalOp {
                        node_id: node_id.to_string(),
                        verb: "relaunch".to_string(),
                        args: Vec::new(),
                    });
                }
            });
        });

        let img_rect = ui.available_rect_before_wrap();
        let click_resp = ui.interact(
            img_rect,
            egui::Id::unique(("hosted_app_surface", node_id)),
            egui::Sense::click(),
        );
        if click_resp.clicked() {
            // Satin `agent_pointer` decision: disappears immediately when the person presses inside the node!
            mutations.push(CanvasMutation::ClearAppPointers(node_id.to_string()));
        }

        if let Some(ref shot_path) = ap.last_screenshot {
            if let Some(tex) = self.load_file_texture(ctx, node_id, shot_path) {
                ui.painter().image(
                    tex.id(),
                    img_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
        } else {
            ui.painter().text(
                img_rect.center(),
                egui::Align2::CENTER_CENTER,
                "Click ▶ Relaunch to host desktop application",
                egui::FontId::proportional(12.0),
                egui::Color32::GRAY,
            );
        }

        // Draw Satin Decision `agent_pointer`: rounded paper-plane cursor + 4.5:1 contrast tag (gone 10s after last action)
        let now_ms = chrono::Utc::now().timestamp_millis();
        for ptr in &ap.agent_pointers {
            let age = now_ms - ptr.timestamp_ms;
            if age < 10_000 {
                let norm_x = (ptr.x / (ap.screen_w.max(1) as f32)).clamp(0.05, 0.95);
                let norm_y = (ptr.y / (ap.screen_h.max(1) as f32)).clamp(0.05, 0.95);
                let tip = egui::pos2(
                    img_rect.min.x + img_rect.width() * norm_x,
                    img_rect.min.y + img_rect.height() * norm_y,
                );
                let prgb = parse_hex_rgb(&ptr.color_hex).unwrap_or([255, 120, 80]);
                let tint = egui::Color32::from_rgb(prgb[0], prgb[1], prgb[2]);
                let ink_rgb = readable_ink_on(prgb);
                let ink = egui::Color32::from_rgb(ink_rgb[0], ink_rgb[1], ink_rgb[2]);

                // Paper plane triangle polygon
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![
                        tip,
                        tip + egui::vec2(14.0, 5.0),
                        tip + egui::vec2(5.0, 14.0),
                    ],
                    tint,
                    egui::Stroke::new(1.0, egui::Color32::WHITE),
                ));
                let tag_rect = egui::Rect::from_min_size(
                    tip + egui::vec2(8.0, 15.0),
                    egui::vec2((ptr.agent_name.len() as f32 * 7.2).max(48.0), 18.0),
                );
                ui.painter()
                    .rect_filled(tag_rect, egui::CornerRadius::same(6), tint);
                ui.painter().text(
                    tag_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    &ptr.agent_name,
                    egui::FontId::proportional(11.0),
                    ink,
                );
            }
        }
    }

    fn render_device_portal_body(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        node_id: &str,
        dp: &DevicePortalData,
        mutations: &mut Vec<CanvasMutation>,
    ) {
        ui.horizontal(|ui| {
            ui.code(&dp.device_id);
            if ui.small_button("Boot").clicked() {
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "boot".to_string(),
                    args: Vec::new(),
                });
            }
            if ui.small_button("Snap").clicked() {
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "snapshot".to_string(),
                    args: Vec::new(),
                });
            }
            if ui.small_button("Shot").clicked() {
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "screenshot".to_string(),
                    args: Vec::new(),
                });
            }
        });

        let avail = ui.available_size() - egui::vec2(0.0, 26.0);
        if let Some(ref shot_path) = dp.last_screenshot {
            if let Some(tex) = self.load_file_texture(ctx, node_id, shot_path) {
                ui.image((tex.id(), avail.max(egui::vec2(100.0, 100.0))));
            }
        } else {
            ui.allocate_space(avail.max(egui::vec2(10.0, 40.0)));
        }

        ui.horizontal(|ui| {
            if ui.small_button("⌂ Home").clicked() {
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "button".to_string(),
                    args: vec!["home".to_string()],
                });
            }
            if dp.platform == DevicePlatform::Android && ui.small_button("◀ Back").clicked() {
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "key".to_string(),
                    args: vec!["back".to_string()],
                });
            }
            if ui.small_button("🔒 Lock").clicked() {
                mutations.push(CanvasMutation::TriggerPortalOp {
                    node_id: node_id.to_string(),
                    verb: "button".to_string(),
                    args: vec!["lock".to_string()],
                });
            }
        });
    }

    fn render_file_tree_body(
        &mut self,
        ui: &mut egui::Ui,
        ft: &FileTreeNodeData,
        project_dir: &PathBuf,
        mutations: &mut Vec<CanvasMutation>,
    ) {
        ui.label(
            egui::RichText::new(project_dir.display().to_string())
                .size(10.5)
                .monospace(),
        );
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            let walker = walkdir::WalkDir::new(project_dir)
                .max_depth(3)
                .into_iter()
                .filter_entry(|e| {
                    let nm = e.file_name().to_string_lossy();
                    nm != ".git" && nm != "target" && nm != "node_modules"
                });
            for entry in walker.flatten().take(120) {
                if entry.file_type().is_file() {
                    if let Ok(rel) = entry.path().strip_prefix(project_dir) {
                        let rel_s = rel.to_string_lossy().to_string();
                        if !ft.filter.is_empty() && !rel_s.contains(&ft.filter) {
                            continue;
                        }
                        if ui
                            .selectable_label(false, format!("📄 {rel_s}"))
                            .clicked()
                        {
                            mutations.push(CanvasMutation::OpenProjectFileNode(rel_s));
                        }
                    }
                }
            }
        });
    }

    fn render_project_file_body(
        &mut self,
        ui: &mut egui::Ui,
        node_id: &str,
        pf: &ProjectFileNodeData,
        project_dir: &PathBuf,
    ) {
        let full_path = project_dir.join(&pf.rel_path);
        let buf = self
            .file_editor_buffers
            .entry(node_id.to_string())
            .or_insert_with(|| std::fs::read_to_string(&full_path).unwrap_or_default());

        let mut saved = false;
        ui.horizontal(|ui| {
            ui.code(&pf.rel_path);
            if ui.small_button("💾 Save").clicked() {
                if std::fs::write(&full_path, buf.as_bytes()).is_ok() {
                    saved = true;
                }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("file_ed", node_id))
            .show(ui, |ui| {
                ui.add_sized(
                    ui.available_size(),
                    egui::TextEdit::multiline(buf).code_editor(),
                );
            });
        if saved {
            self.toast(format!("Saved `{}`.", pf.rel_path));
        }
    }

    fn render_git_changes_body(
        &mut self,
        ui: &mut egui::Ui,
        node_id: &str,
        ch: &ChangesNodeData,
        project_dir: &PathBuf,
        c: &SatinRoomColors,
        mutations: &mut Vec<CanvasMutation>,
    ) {
        let entries = git_list_changes(project_dir);
        let mut msg = ch.commit_message.clone();
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut msg)
                        .desired_width((ui.available_width() - 75.0).max(80.0))
                        .hint_text("Commit message..."),
                )
                .changed()
            {
                mutations.push(CanvasMutation::UpdateCommitMsg(
                    node_id.to_string(),
                    msg.clone(),
                ));
            }
            if ui.small_button("Commit").clicked() && !msg.trim().is_empty() {
                match git_commit(project_dir, &msg) {
                    Ok(res) => {
                        mutations.push(CanvasMutation::UpdateCommitMsg(
                            node_id.to_string(),
                            String::new(),
                        ));
                        self.toast(res);
                    }
                    Err(e) => self.toast(format!("Commit failed: {e}")),
                }
            }
        });
        ui.separator();

        if entries.is_empty() {
            ui.label("Working tree clean.");
            return;
        }

        ui.columns(2, |cols| {
            egui::ScrollArea::vertical()
                .id_salt(("git_files", node_id))
                .show(&mut cols[0], |ui| {
                    for e in &entries {
                        ui.horizontal(|ui| {
                            let tag = if e.staged { "S" } else { "U" };
                            if ui
                                .small_button(tag)
                                .on_hover_text("Toggle Stage / Unstage")
                                .clicked()
                            {
                                if e.staged {
                                    let _ = git_unstage_file(project_dir, &e.path);
                                } else {
                                    let _ = git_stage_file(project_dir, &e.path);
                                }
                            }
                            let sel = ch.selected_file.as_deref() == Some(e.path.as_str());
                            if ui
                                .selectable_label(sel, format!("[{}] {}", e.status, e.path))
                                .clicked()
                            {
                                mutations.push(CanvasMutation::SelectChangedFile(
                                    node_id.to_string(),
                                    e.path.clone(),
                                ));
                            }
                        });
                    }
                });

            egui::ScrollArea::vertical()
                .id_salt(("git_diff", node_id))
                .show(&mut cols[1], |ui| {
                    let target_file = ch
                        .selected_file
                        .as_deref()
                        .or_else(|| entries.first().map(|e| e.path.as_str()));
                    if let Some(fp) = target_file {
                        let diff = git_diff_file(project_dir, fp, false);
                        for line in diff.lines().take(180) {
                            let col = if line.starts_with('+') {
                                egui::Color32::from_rgb(
                                    c.semantic_running[0],
                                    c.semantic_running[1],
                                    c.semantic_running[2],
                                )
                            } else if line.starts_with('-') {
                                egui::Color32::from_rgb(
                                    c.semantic_error[0],
                                    c.semantic_error[1],
                                    c.semantic_error[2],
                                )
                            } else {
                                egui::Color32::from_rgb(
                                    c.ink_secondary[0],
                                    c.ink_secondary[1],
                                    c.ink_secondary[2],
                                )
                            };
                            ui.label(egui::RichText::new(line).monospace().size(11.0).color(col));
                        }
                    }
                });
        });
    }

    fn render_team_matrix_body(
        &self,
        ui: &mut egui::Ui,
        all_nodes: &[CanvasNode],
        workstreams: &[Workstream],
    ) {
        ui.strong("Canvas Agents:");
        for n in all_nodes {
            if let NodeKind::Terminal(ref t) = n.kind {
                ui.label(format!(
                    "• {} ({}) — {:?}{}",
                    n.title,
                    t.preset.label(),
                    t.lifecycle,
                    if t.orchestrator { " [Orchestrator]" } else { "" }
                ));
            }
        }
        ui.separator();
        ui.strong("Active Workstreams:");
        for w in workstreams {
            ui.label(format!("• {} · {} [{}]", w.id, w.title, w.status.display()));
        }
    }

    fn render_minimap_hud(
        &self,
        painter: &egui::Painter,
        viewport: egui::Rect,
        nodes: &[CanvasNode],
        camera: &CameraState,
        c: &SatinRoomColors,
    ) {
        if nodes.is_empty() {
            return;
        }
        let map_size = egui::vec2(148.0, 96.0);
        let map_rect = egui::Rect::from_min_size(
            viewport.max - map_size - egui::vec2(14.0, 14.0),
            map_size,
        );
        painter.rect(
            map_rect,
            egui::CornerRadius::same(8),
            egui::Color32::from_rgba_unmultiplied(
                c.surface_card[0],
                c.surface_card[1],
                c.surface_card[2],
                215,
            ),
            egui::Stroke::new(
                1.0,
                egui::Color32::from_rgba_unmultiplied(
                    c.border_strong[0],
                    c.border_strong[1],
                    c.border_strong[2],
                    c.border_strong[3],
                ),
            ),
            egui::StrokeKind::Inside,
        );

        let mut min_x = -200.0f32;
        let mut min_y = -200.0f32;
        let mut max_x = 1600.0f32;
        let mut max_y = 1100.0f32;
        for n in nodes {
            min_x = min_x.min(n.x - 80.0);
            min_y = min_y.min(n.y - 80.0);
            max_x = max_x.max(n.x + n.width + 80.0);
            max_y = max_y.max(n.y + n.height + 80.0);
        }
        let span_x = (max_x - min_x).max(1.0);
        let span_y = (max_y - min_y).max(1.0);
        let inner = map_rect.shrink(6.0);

        for n in nodes {
            let nx = inner.min.x + ((n.x - min_x) / span_x) * inner.width();
            let ny = inner.min.y + ((n.y - min_y) / span_y) * inner.height();
            let nw = ((n.width / span_x) * inner.width()).max(3.0);
            let nh = ((n.height / span_y) * inner.height()).max(3.0);
            let rgb = parse_hex_rgb(&n.color_hex).unwrap_or([70, 133, 254]);
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(nx, ny), egui::vec2(nw, nh)),
                1,
                egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
            );
        }

        // Viewport camera indicator box
        let vx = (-camera.pan_x / camera.zoom - min_x) / span_x;
        let vy = (-camera.pan_y / camera.zoom - min_y) / span_y;
        let vw = (viewport.width() / camera.zoom) / span_x;
        let vh = (viewport.height() / camera.zoom) / span_y;
        let cam_rect = egui::Rect::from_min_size(
            egui::pos2(
                inner.min.x + vx * inner.width(),
                inner.min.y + vy * inner.height(),
            ),
            egui::vec2(vw * inner.width(), vh * inner.height()),
        )
        .intersect(inner);
        painter.rect_stroke(
            cam_rect,
            1,
            egui::Stroke::new(
                1.0,
                egui::Color32::from_rgb(c.accent_blue[0], c.accent_blue[1], c.accent_blue[2]),
            ),
            egui::StrokeKind::Inside,
        );
    }

    fn apply_canvas_mutations(
        &mut self,
        ws_id: &str,
        cv_id: &str,
        ly_name: &str,
        new_cam: Option<CameraState>,
        mutations: Vec<CanvasMutation>,
    ) {
        let mut restart_ids = Vec::new();
        let mut stop_ids = Vec::new();
        let mut portal_ops: Vec<(String, String, Vec<String>)> = Vec::new();
        let mut open_files = Vec::new();
        let mut flow_starts = Vec::new();
        let mut flow_stops = Vec::new();
        let mut flow_person_answers = Vec::new();
        let mut toast_msg: Option<String> = None;

        {
            let mut nav = self.hub.state.write().unwrap();
            let mut next_seq = nav.next_node_seq;
            if let Some(ly) = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == ws_id)
                .and_then(|w| w.canvases.iter_mut().find(|c| c.id == cv_id))
                .and_then(|c| c.layers.iter_mut().find(|l| l.name == ly_name))
            {
                if let Some(cam) = new_cam {
                    ly.camera = cam;
                }
                for m in mutations {
                    match m {
                        CanvasMutation::MoveNode { id, dx, dy } => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                n.x += dx;
                                n.y += dy;
                            }
                        }
                        CanvasMutation::ResizeNode { id, w, h } => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                n.width = w;
                                n.height = h;
                            }
                        }
                        CanvasMutation::BringToFront(id) => {
                            let max_z = ly.nodes.iter().map(|n| n.z_index).max().unwrap_or(10);
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                n.z_index = max_z + 1;
                            }
                        }
                        CanvasMutation::RemoveNode(id) => {
                            stop_ids.push(id.clone());
                            ly.nodes.retain(|n| n.id != id);
                            ly.edges.retain(|e| e.from_id != id && e.to_id != id);
                        }
                        CanvasMutation::AddEdge { from_id, to_id } => {
                            let cat_a = ly
                                .nodes
                                .iter()
                                .find(|n| n.id == from_id)
                                .map(|n| n.kind.category())
                                .unwrap_or("canvas");
                            let cat_b = ly
                                .nodes
                                .iter()
                                .find(|n| n.id == to_id)
                                .map(|n| n.kind.category())
                                .unwrap_or("canvas");
                            if cat_a != "agent" && cat_b != "agent" {
                                toast_msg = Some(format!(
                                    "Cannot connect {cat_a} to {cat_b}: at least one end must be an agent terminal."
                                ));
                            } else {
                                let dup = ly.edges.iter().any(|e| {
                                    (e.from_id == from_id && e.to_id == to_id)
                                        || (e.from_id == to_id && e.to_id == from_id)
                                });
                                if !dup {
                                    ly.edges.push(CanvasEdge {
                                        id: format!("edge-{}", uuid::Uuid::new_v4()),
                                        from_id,
                                        to_id,
                                        cross_target: None,
                                    });
                                }
                            }
                        }
                        CanvasMutation::RemoveEdge(eid) => {
                            ly.edges.retain(|e| e.id != eid);
                        }
                        CanvasMutation::ToggleOrchestrator(id) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Terminal(ref mut t) = n.kind {
                                    t.orchestrator = !t.orchestrator;
                                }
                            }
                        }
                        CanvasMutation::ToggleChatMode(id) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Terminal(ref mut t) = n.kind {
                                    t.chat_mode = !t.chat_mode;
                                }
                            }
                        }
                        CanvasMutation::ToggleAcpMode(id) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Terminal(ref mut t) = n.kind {
                                    t.acp_mode = !t.acp_mode;
                                }
                            }
                        }
                        CanvasMutation::SetThreadColor(id, col) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Terminal(ref mut t) = n.kind {
                                    t.active_thread = col;
                                }
                            }
                        }
                        CanvasMutation::SleepOrWakeTerminal(id, sleep) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Terminal(ref mut t) = n.kind {
                                    if sleep {
                                        t.lifecycle = AgentLifecycle::Sleeping;
                                        stop_ids.push(id);
                                    } else {
                                        restart_ids.push(id);
                                    }
                                }
                            }
                        }
                        CanvasMutation::RestartTerminal(id) => {
                            restart_ids.push(id);
                        }
                        CanvasMutation::UpdateNoteContent(id, content) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Note(ref mut nd) = n.kind {
                                    nd.content = content;
                                }
                            }
                        }
                        CanvasMutation::ToggleNoteLock(id) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Note(ref mut nd) = n.kind {
                                    nd.locked = !nd.locked;
                                }
                            }
                        }
                        CanvasMutation::SelectBinderTab(bid, nid) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == bid) {
                                if let NodeKind::Binder(ref mut bd) = n.kind {
                                    bd.active_note_id = Some(nid);
                                }
                            }
                        }
                        CanvasMutation::UnstackFromBinder(bid, nid) => {
                            for n in &mut ly.nodes {
                                if n.id == nid {
                                    if let NodeKind::Note(ref mut nd) = n.kind {
                                        nd.binder_id = None;
                                    }
                                }
                                if n.id == bid {
                                    if let NodeKind::Binder(ref mut bd) = n.kind {
                                        bd.note_ids.retain(|x| x != &nid);
                                        bd.active_note_id = bd.note_ids.first().cloned();
                                    }
                                }
                            }
                        }
                        CanvasMutation::UpdatePortalUrl(id, url) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Portal(ref mut bp) = n.kind {
                                    bp.url = url;
                                }
                            }
                        }
                        CanvasMutation::TriggerPortalOp {
                            node_id,
                            verb,
                            args,
                        } => {
                            portal_ops.push((node_id, verb, args));
                        }
                        CanvasMutation::ClearAppPointers(id) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::HostedApp(ref mut ap) = n.kind {
                                    ap.agent_pointers.clear();
                                }
                            }
                        }
                        CanvasMutation::OpenProjectFileNode(rel) => {
                            open_files.push(rel);
                        }
                        CanvasMutation::SelectChangedFile(id, fp) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Changes(ref mut ch) = n.kind {
                                    ch.selected_file = Some(fp);
                                }
                            }
                        }
                        CanvasMutation::UpdateCommitMsg(id, msg) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::Changes(ref mut ch) = n.kind {
                                    ch.commit_message = msg;
                                }
                            }
                        }
                        CanvasMutation::UpdateTextBlock(id, txt) => {
                            if let Some(n) = ly.nodes.iter_mut().find(|n| n.id == id) {
                                if let NodeKind::TextBlock(ref mut tb) = n.kind {
                                    tb.text = txt;
                                }
                            }
                        }
                        CanvasMutation::AddFreehandStroke(pts) => {
                            let min_x = pts.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
                            let min_y = pts.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
                            let max_x = pts.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
                            let max_y = pts.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
                            let sid = format!("stroke-{next_seq}");
                            next_seq += 1;
                            ly.nodes.push(CanvasNode {
                                id: sid,
                                title: "Ink".to_string(),
                                x: min_x,
                                y: min_y,
                                width: (max_x - min_x).max(12.0),
                                height: (max_y - min_y).max(12.0),
                                color_hex: "#febb34".to_string(),
                                z_index: 5,
                                kind: NodeKind::Stroke(StrokeNodeData {
                                    points: pts,
                                    stroke_width: 2.5,
                                }),
                            });
                        }
                        CanvasMutation::StartFlow { flow_name, input } => {
                            flow_starts.push((flow_name, input));
                        }
                        CanvasMutation::StopFlow(fname) => {
                            flow_stops.push(fname);
                        }
                        CanvasMutation::AnswerFlowPerson { flow_name, outcome } => {
                            flow_person_answers.push((flow_name, outcome));
                        }
                    }
                }
            }
            nav.next_node_seq = next_seq;
        }

        for id in stop_ids {
            let _ = self.pty.stop_session(&id);
        }
        for id in restart_ids {
            let _ = self.pty.stop_session(&id);
            let _ = self.hub.boot_terminal_node(ws_id, cv_id, ly_name, &id);
        }
        for rel in open_files {
            let title = rel.clone();
            self.spawn_canvas_node(
                &title,
                480.0,
                360.0,
                "#ccebf7",
                NodeKind::ProjectFile(ProjectFileNodeData {
                    rel_path: rel,
                    scroll_line: 0,
                }),
            );
        }
        for (nid, verb, args) in portal_ops {
            let (mut node_opt, proj_dir) = {
                let nav = self.hub.state.read().unwrap();
                let ly = nav
                    .workspaces
                    .iter()
                    .find(|w| w.id == ws_id)
                    .and_then(|w| w.canvases.iter().find(|c| c.id == cv_id))
                    .and_then(|c| c.layers.iter().find(|l| l.name == ly_name));
                (
                    ly.and_then(|l| l.nodes.iter().find(|n| n.id == nid).cloned()),
                    ly.map(|l| l.worktree_path.clone())
                        .unwrap_or_else(|| PathBuf::from(".")),
                )
            };
            if let Some(ref mut n) = node_opt {
                match self
                    .portals
                    .execute_portal_op(&verb, n, &args, "Person", "#4685fe", &proj_dir)
                {
                    Ok(_) => {
                        let mut nav = self.hub.state.write().unwrap();
                        if let Some(existing) = nav
                            .workspaces
                            .iter_mut()
                            .find(|w| w.id == ws_id)
                            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == cv_id))
                            .and_then(|c| c.layers.iter_mut().find(|l| l.name == ly_name))
                            .and_then(|l| l.nodes.iter_mut().find(|x| x.id == nid))
                        {
                            *existing = n.clone();
                        }
                    }
                    Err(e) => self.toast(format!("Portal `{verb}` error: {e}")),
                }
            }
        }
        for (fname, inp) in flow_starts {
            // `by_person = true`: user clicked ▶ Start on the canvas note, so `script` stages are authorized!
            match self.hub.start_flow_run(cv_id, ly_name, &fname, inp, true) {
                Ok(m) => self.toast(m),
                Err(e) => self.toast(format!("Flow start error: {e}")),
            }
        }
        for fname in flow_stops {
            {
                let mut nav = self.hub.state.write().unwrap();
                if let Some(cv) = nav
                    .workspaces
                    .iter_mut()
                    .flat_map(|w| &mut w.canvases)
                    .find(|c| c.id == cv_id)
                {
                    if let Some(run) = cv.flow_runs.get_mut(&fname).and_then(|v| v.first_mut()) {
                        run.state = FlowRunState::Stopped;
                    }
                }
            }
            self.toast(format!("Stopped flow `{fname}`."));
        }
        for (fname, oc) in flow_person_answers {
            if let Err(e) = self.hub.answer_flow_person_stage(cv_id, ly_name, &fname, &oc) {
                self.toast(format!("Flow decision error: {e}"));
            }
        }
        if let Some(t) = toast_msg {
            self.toast(t);
        }

        self.hub.persist();
    }
}

fn eval_cubic_bezier(
    p0: egui::Pos2,
    p1: egui::Pos2,
    p2: egui::Pos2,
    p3: egui::Pos2,
    t: f32,
) -> egui::Pos2 {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    egui::pos2(
        uuu * p0.x + 3.0 * uu * t * p1.x + 3.0 * u * tt * p2.x + ttt * p3.x,
        uuu * p0.y + 3.0 * uu * t * p1.y + 3.0 * u * tt * p2.y + ttt * p3.y,
    )
}
