use crate::driver::{NoopRuntimeDriver, RuntimeDriver, SpawnTerminalSpec};
use crate::flow::{
    interpolate_flow_prompt, parse_and_check_flow_markdown, starter_flow_markdown, FlowActor,
};
use crate::layer::current_git_branch;
use crate::pack::default_pack_sources;
use crate::routine::{compute_next_fire_timestamp, run_pre_run_script};
use anyhow::Result;
use openmao_protocol::model::*;
use openmao_protocol::paths::*;
use openmao_protocol::theme::ThreadColor;
use rusqlite::{params, Connection};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::Notify;

pub struct OrchestrationHub {
    pub state: RwLock<NavigatorState>,
    pub settings: RwLock<AppSettings>,
    pub tasks: RwLock<BTreeMap<u64, TaskRecord>>,
    pub task_notify: Notify,
    pub driver: RwLock<Arc<dyn RuntimeDriver>>,
    pub sqlite: Mutex<Option<Connection>>,
    pub ui_dirty: std::sync::atomic::AtomicBool,
}

impl OrchestrationHub {
    pub fn load_or_create() -> Arc<Self> {
        let _ = ensure_runtime_dirs();
        let settings: AppSettings = std::fs::read_to_string(settings_file_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        let mut nav: NavigatorState = std::fs::read_to_string(state_file_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(Self::seed_initial_state);

        // Reset session-scoped flags cleanly on boot
        for ws in &mut nav.workspaces {
            for cv in &mut ws.canvases {
                for ly in &mut cv.layers {
                    ly.opened_this_session = ly.name == "Main";
                    for node in &mut ly.nodes {
                        if let NodeKind::Terminal(ref mut t) = node.kind {
                            if t.lifecycle == AgentLifecycle::Running {
                                t.lifecycle = AgentLifecycle::Draft;
                            }
                            t.turn_state = TurnState::Idle;
                        }
                    }
                }
            }
        }

        let conn = Connection::open(sqlite_db_path()).ok();
        if let Some(ref c) = conn {
            let _ = c.execute_batch(
                "CREATE TABLE IF NOT EXISTS event_log (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts INTEGER NOT NULL,
                    kind TEXT NOT NULL,
                    actor TEXT NOT NULL,
                    summary TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS task_archive (
                    id INTEGER PRIMARY KEY,
                    sender TEXT NOT NULL,
                    recipient TEXT NOT NULL,
                    workstream TEXT,
                    prompt TEXT NOT NULL,
                    state TEXT NOT NULL,
                    result TEXT,
                    updated_at INTEGER NOT NULL
                );",
            );
        }

        let hub = Arc::new(Self {
            state: RwLock::new(nav),
            settings: RwLock::new(settings),
            tasks: RwLock::new(BTreeMap::new()),
            task_notify: Notify::new(),
            driver: RwLock::new(Arc::new(NoopRuntimeDriver)),
            sqlite: Mutex::new(conn),
            ui_dirty: std::sync::atomic::AtomicBool::new(true),
        });
        hub.persist();
        hub
    }

    pub fn set_driver(&self, driver: Arc<dyn RuntimeDriver>) {
        *self.driver.write().unwrap() = driver;
    }

    pub fn driver(&self) -> Arc<dyn RuntimeDriver> {
        self.driver.read().unwrap().clone()
    }

    pub fn mark_dirty(&self) {
        self.ui_dirty
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn persist(&self) {
        let nav = self.state.read().unwrap().clone();
        let settings = self.settings.read().unwrap().clone();
        if let Ok(json) = serde_json::to_string_pretty(&nav) {
            let tmp = state_file_path().with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, state_file_path());
            }
        }
        if let Ok(s_json) = serde_json::to_string_pretty(&settings) {
            let _ = std::fs::write(settings_file_path(), s_json);
        }
        self.mark_dirty();
    }

    pub fn log_event(&self, kind: &str, actor: &str, summary: &str) {
        if let Ok(guard) = self.sqlite.lock() {
            if let Some(ref conn) = *guard {
                let _ = conn.execute(
                    "INSERT INTO event_log (ts, kind, actor, summary) VALUES (?1, ?2, ?3, ?4)",
                    params![chrono::Utc::now().timestamp(), kind, actor, summary],
                );
            }
        }
    }

    pub fn archive_task_sqlite(&self, t: &TaskRecord) {
        if let Ok(guard) = self.sqlite.lock() {
            if let Some(ref conn) = *guard {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO task_archive (id, sender, recipient, workstream, prompt, state, result, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        t.id as i64,
                        t.sender_name,
                        t.recipient_name,
                        t.workstream_id,
                        t.prompt,
                        format!("{:?}", t.state),
                        t.result,
                        t.updated_at,
                    ],
                );
            }
        }
    }

    fn seed_initial_state() -> NavigatorState {
        let default_project = std::env::current_dir().unwrap_or_else(|_| {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/tmp"))
        });
        let branch = current_git_branch(&default_project);

        let mut threads = BTreeMap::new();
        for c in ThreadColor::ALL {
            threads.insert(c, Vec::new());
        }

        let orch_node = CanvasNode {
            id: "terminal-1".to_string(),
            title: "Lead".to_string(),
            x: 80.0,
            y: 90.0,
            width: 560.0,
            height: 380.0,
            color_hex: "#ff7850".to_string(),
            z_index: 10,
            kind: NodeKind::Terminal(TerminalNodeData {
                preset: AgentPreset::Shell,
                role: Some("Orchestrator".to_string()),
                model: None,
                effort: None,
                account_label: None,
                cwd: default_project.clone(),
                orchestrator: true,
                lead: true,
                lifecycle: AgentLifecycle::Draft,
                turn_state: TurnState::Idle,
                chat_mode: false,
                active_thread: ThreadColor::Blue,
                last_answered_thread: None,
                threads: threads.clone(),
                acp_mode: false,
                acp_steps: Vec::new(),
                changed_files: Vec::new(),
                recruited_by: None,
                peer_token: uuid::Uuid::new_v4().to_string(),
                provider_session_id: None,
                active_workstream: None,
            }),
        };

        let builder_node = CanvasNode {
            id: "terminal-2".to_string(),
            title: "Builder".to_string(),
            x: 700.0,
            y: 90.0,
            width: 540.0,
            height: 380.0,
            color_hex: "#31ef54".to_string(),
            z_index: 11,
            kind: NodeKind::Terminal(TerminalNodeData {
                preset: AgentPreset::Shell,
                role: Some("Builder".to_string()),
                model: None,
                effort: None,
                account_label: None,
                cwd: default_project.clone(),
                orchestrator: false,
                lead: false,
                lifecycle: AgentLifecycle::Draft,
                turn_state: TurnState::Idle,
                chat_mode: false,
                active_thread: ThreadColor::Blue,
                last_answered_thread: None,
                threads,
                acp_mode: false,
                acp_steps: Vec::new(),
                changed_files: Vec::new(),
                recruited_by: Some("terminal-1".to_string()),
                peer_token: uuid::Uuid::new_v4().to_string(),
                provider_session_id: None,
                active_workstream: None,
            }),
        };

        let note_node = CanvasNode {
            id: "note-3".to_string(),
            title: "Architecture".to_string(),
            x: 80.0,
            y: 510.0,
            width: 420.0,
            height: 290.0,
            color_hex: "#4685fe".to_string(),
            z_index: 12,
            kind: NodeKind::Note(NoteNodeData {
                content: "# Spatial Workspace\n\n- Connected agents collaborate via `mao ask` and `mao send`.\n- Toggle **Orchestrator** on a terminal to `mao recruit`, `mao connect`, `mao layer create`, or `mao flow start`.\n- Switch a terminal to **Chat Mode** for 7-colour ribbon threads (`mao say`).\n".to_string(),
                locked: false,
                binder_id: None,
            }),
        };

        let flow_note = CanvasNode {
            id: "note-4".to_string(),
            title: "Build and review".to_string(),
            x: 540.0,
            y: 510.0,
            width: 440.0,
            height: 290.0,
            color_hex: "#8351fc".to_string(),
            z_index: 13,
            kind: NodeKind::Note(NoteNodeData {
                content: starter_flow_markdown(Some("Build and review")),
                locked: false,
                binder_id: None,
            }),
        };

        let changes_node = CanvasNode {
            id: "changes-5".to_string(),
            title: "Git Changes".to_string(),
            x: 1020.0,
            y: 510.0,
            width: 420.0,
            height: 290.0,
            color_hex: "#20c6eb".to_string(),
            z_index: 14,
            kind: NodeKind::Changes(ChangesNodeData {
                selected_file: None,
                commit_message: String::new(),
                review_comments: Vec::new(),
            }),
        };

        let main_layer = Layer {
            id: "layer-main".to_string(),
            name: "Main".to_string(),
            branch,
            worktree_path: default_project.clone(),
            repo_names: vec!["main".to_string()],
            port_base: 4100,
            lifecycle: LayerLifecycle::Available,
            failure_reason: None,
            status_line: None,
            opened_this_session: true,
            nodes: vec![orch_node, builder_node, note_node, flow_note, changes_node],
            edges: vec![
                CanvasEdge {
                    id: "edge-1".to_string(),
                    from_id: "terminal-1".to_string(),
                    to_id: "terminal-2".to_string(),
                    cross_target: None,
                },
                CanvasEdge {
                    id: "edge-2".to_string(),
                    from_id: "terminal-1".to_string(),
                    to_id: "note-3".to_string(),
                    cross_target: None,
                },
                CanvasEdge {
                    id: "edge-3".to_string(),
                    from_id: "terminal-2".to_string(),
                    to_id: "note-3".to_string(),
                    cross_target: None,
                },
                CanvasEdge {
                    id: "edge-4".to_string(),
                    from_id: "note-4".to_string(),
                    to_id: "terminal-2".to_string(),
                    cross_target: None,
                },
                CanvasEdge {
                    id: "edge-5".to_string(),
                    from_id: "note-4".to_string(),
                    to_id: "terminal-1".to_string(),
                    cross_target: None,
                },
            ],
            camera: CameraState::default(),
        };

        let canvas_name = default_project
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Main Project".to_string());

        let canvas = Canvas {
            id: "canvas-1".to_string(),
            name: canvas_name,
            folder: None,
            project_dir: default_project,
            extra_repos: Vec::new(),
            icon: "code-bracket".to_string(),
            remote_host: None,
            layers: vec![main_layer],
            routines: Vec::new(),
            workstreams: vec![Workstream {
                id: "W1".to_string(),
                title: "Initial Workspace Setup".to_string(),
                owner_agent_id: Some("terminal-1".to_string()),
                status: WorkstreamStatus::InProgress,
                summary: "Canvas ready for orchestration".to_string(),
                done_note: None,
                task_ids: Vec::new(),
                decisions: Vec::new(),
                created_at: chrono::Utc::now().timestamp(),
                updated_at: chrono::Utc::now().timestamp(),
            }],
            next_workstream_seq: 2,
            pending_asks: Vec::new(),
            next_ask_seq: 1,
            flow_runs: BTreeMap::new(),
            saved_views: Vec::new(),
            trashed_notes: Vec::new(),
        };

        let ws = Workspace {
            id: "ws-1".to_string(),
            name: "Default".to_string(),
            folders: vec!["Experiments".to_string()],
            canvases: vec![canvas],
            workspace_roles: Vec::new(),
        };

        NavigatorState {
            workspaces: vec![ws],
            active_workspace_id: "ws-1".to_string(),
            active_canvas_id: "canvas-1".to_string(),
            active_layer_name: "Main".to_string(),
            next_task_seq: 1,
            next_node_seq: 6,
            global_roles: vec![
                RoleEntry {
                    id: "builtin/builder".to_string(),
                    name: "Builder".to_string(),
                    prompt: "You implement features cleanly, run builds/tests, and report back using `mao result <task-id> <summary>`.".to_string(),
                    scope: RoleScope::BuiltIn,
                },
                RoleEntry {
                    id: "builtin/reviewer".to_string(),
                    name: "Reviewer".to_string(),
                    prompt: "You review code changes thoroughly for bugs, edge cases, and regressions, and report findings via `mao result`.".to_string(),
                    scope: RoleScope::BuiltIn,
                },
                RoleEntry {
                    id: "builtin/orchestrator".to_string(),
                    name: "Orchestrator".to_string(),
                    prompt: "You coordinate teammates on the MAO spatial canvas, track workstreams, and raise user decisions via `mao ask-person`.".to_string(),
                    scope: RoleScope::BuiltIn,
                },
            ],
            pack_sources: default_pack_sources(),
            installed_packs: Vec::new(),
        }
    }

    /// Starts or restarts a terminal node's live PTY session via the registered RuntimeDriver.
    pub fn boot_terminal_node(
        &self,
        ws_id: &str,
        canvas_id: &str,
        layer_name: &str,
        node_id: &str,
    ) -> Result<()> {
        let spec = {
            let mut nav = self.state.write().unwrap();
            let mut role_lookup: Vec<RoleEntry> = nav.global_roles.clone();
            let ws = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == ws_id)
                .ok_or_else(|| anyhow::anyhow!("workspace not found"))?;
            role_lookup.extend(ws.workspace_roles.clone());
            let ws_name = ws.name.clone();
            let cv = ws
                .canvases
                .iter_mut()
                .find(|c| c.id == canvas_id)
                .ok_or_else(|| anyhow::anyhow!("canvas not found"))?;
            let cv_name = cv.name.clone();
            let ly = cv
                .layers
                .iter_mut()
                .find(|l| l.name == layer_name)
                .ok_or_else(|| anyhow::anyhow!("layer not found"))?;
            ly.opened_this_session = true;
            let node = ly
                .nodes
                .iter_mut()
                .find(|n| n.id == node_id)
                .ok_or_else(|| anyhow::anyhow!("terminal node not found"))?;
            let NodeKind::Terminal(ref mut tdata) = node.kind else {
                anyhow::bail!("node is not a terminal");
            };
            tdata.lifecycle = AgentLifecycle::Running;
            tdata.turn_state = TurnState::Idle;
            let role_prompt = tdata.role.as_ref().and_then(|rname| {
                role_lookup
                    .iter()
                    .find(|r| r.name.eq_ignore_ascii_case(rname) || r.id.eq_ignore_ascii_case(rname))
                    .map(|r| r.prompt.clone())
            });
            SpawnTerminalSpec {
                node_id: node.id.clone(),
                node_title: node.title.clone(),
                workspace_name: ws_name,
                canvas_id: canvas_id.to_string(),
                canvas_name: cv_name,
                layer_name: ly.name.clone(),
                layer_path: ly.worktree_path.clone(),
                port_base: ly.port_base,
                data: tdata.clone(),
                role_prompt,
            }
        };
        self.driver().spawn_terminal(spec)?;
        self.deliver_pending_tasks_for(&spec_node_id(&node_id));
        self.persist();
        Ok(())
    }

    pub fn deliver_pending_tasks_for(&self, recipient_id: &str) {
        let can_receive = {
            let nav = self.state.read().unwrap();
            let mut ok = false;
            for ws in &nav.workspaces {
                for cv in &ws.canvases {
                    for ly in &cv.layers {
                        for n in &ly.nodes {
                            if n.id == recipient_id {
                                if let NodeKind::Terminal(ref t) = n.kind {
                                    ok = t.lifecycle == AgentLifecycle::Running
                                        && !matches!(t.turn_state, TurnState::Working);
                                }
                            }
                        }
                    }
                }
            }
            ok
        };
        if !can_receive {
            return;
        }

        let mut to_paste: Vec<(u64, String)> = Vec::new();
        {
            let mut tasks = self.tasks.write().unwrap();
            for t in tasks.values_mut() {
                if t.recipient_id == recipient_id
                    && t.state == TaskState::Pending
                    && !t.pasted_to_pty
                {
                    t.state = TaskState::Delivered;
                    t.waiting_for_wake = false;
                    t.pasted_to_pty = true;
                    t.updated_at = chrono::Utc::now().timestamp();
                    let frame = format_task_delivery_frame(t);
                    to_paste.push((t.id, frame));
                    break; // Deliver one queued task per idle turn
                }
            }
        }
        for (_, frame) in to_paste {
            let _ = self.driver().paste_frame(recipient_id, &frame);
        }
    }

    /// Formats and delivers a human message from the Canvas Prompt Composer or MAO Chat into a terminal.
    pub fn send_person_message_to_terminal(
        &self,
        node_id: &str,
        message: &str,
        workstream_title_or_id: Option<&str>,
    ) -> Result<()> {
        let (frame, chat_mode) = {
            let mut nav = self.state.write().unwrap();
            let ws_id = nav.active_workspace_id.clone();
            let cv_id = nav.active_canvas_id.clone();
            let ly_name = nav.active_layer_name.clone();

            let ws = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == ws_id)
                .ok_or_else(|| anyhow::anyhow!("active workspace missing"))?;
            let cv = ws
                .canvases
                .iter_mut()
                .find(|c| c.id == cv_id)
                .ok_or_else(|| anyhow::anyhow!("active canvas missing"))?;

            let ws_label = if let Some(w_arg) = workstream_title_or_id {
                if let Some(existing) = cv.workstreams.iter().find(|w| w.id.eq_ignore_ascii_case(w_arg)) {
                    Some(format!("{} · {}", existing.id, existing.title))
                } else {
                    let wid = format!("W{}", cv.next_workstream_seq);
                    cv.next_workstream_seq += 1;
                    let title = w_arg.trim().chars().take(48).collect::<String>();
                    cv.workstreams.push(Workstream {
                        id: wid.clone(),
                        title: title.clone(),
                        owner_agent_id: Some(node_id.to_string()),
                        status: WorkstreamStatus::InProgress,
                        summary: "Started from composer".to_string(),
                        done_note: None,
                        task_ids: Vec::new(),
                        decisions: Vec::new(),
                        created_at: chrono::Utc::now().timestamp(),
                        updated_at: chrono::Utc::now().timestamp(),
                    });
                    Some(format!("{wid} · {title}"))
                }
            } else {
                None
            };

            let ly = cv
                .layers
                .iter_mut()
                .find(|l| l.name == ly_name)
                .ok_or_else(|| anyhow::anyhow!("active layer missing"))?;
            let node = ly
                .nodes
                .iter_mut()
                .find(|n| n.id == node_id)
                .ok_or_else(|| anyhow::anyhow!("terminal node not found"))?;
            let NodeKind::Terminal(ref mut t) = node.kind else {
                anyhow::bail!("target node is not a terminal");
            };

            if let Some(ref wl) = ws_label {
                if let Some((wid, _)) = wl.split_once(" · ") {
                    t.active_workstream = Some(wid.to_string());
                }
            }

            if t.chat_mode {
                let thread = t.active_thread;
                let entry = ChatMessageEntry {
                    id: uuid::Uuid::new_v4().to_string(),
                    from_user: true,
                    text: message.to_string(),
                    workstream_id: t.active_workstream.clone(),
                    trace_steps: Vec::new(),
                    attachments: Vec::new(),
                    turn_open: true,
                    timestamp: chrono::Utc::now().timestamp(),
                };
                t.threads.entry(thread).or_default().push(entry);
                t.turn_state = TurnState::Working;
                let mut hdr = format!(
                    "--- MAO Chat ---\nthread: {}\n",
                    thread.as_str()
                );
                if let Some(wl) = ws_label {
                    hdr.push_str(&format!("workstream: {wl}\n"));
                }
                hdr.push_str("This message comes from the user through MAO Chat. Answer with `mao say`.\n---\n");
                hdr.push_str(message);
                hdr.push('\n');
                (hdr, true)
            } else {
                let mut hdr = String::from("--- MAO Message ---\n");
                if let Some(wl) = ws_label {
                    hdr.push_str(&format!("workstream: {wl}\n"));
                }
                hdr.push_str("---\n");
                hdr.push_str(message);
                hdr.push('\n');
                (hdr, false)
            }
        };

        if !self.driver().is_terminal_alive(node_id) {
            let (ws_id, cv_id, ly_name) = {
                let nav = self.state.read().unwrap();
                (
                    nav.active_workspace_id.clone(),
                    nav.active_canvas_id.clone(),
                    nav.active_layer_name.clone(),
                )
            };
            let _ = self.boot_terminal_node(&ws_id, &cv_id, &ly_name, node_id);
        }
        let _ = chat_mode;
        self.driver().paste_frame(node_id, &frame)?;
        self.persist();
        Ok(())
    }

    /// Resolves a PendingAsk (`P7`) when the human clicks an option button or answers in the UI / Companion.
    pub fn answer_pending_ask_from_person(
        &self,
        ask_id: &str,
        answer_or_dismiss_reason: Option<String>,
        dismissed: bool,
    ) -> Result<()> {
        let (agent_id, frame) = {
            let mut nav = self.state.write().unwrap();
            let mut hit: Option<(String, String)> = None;
            for ws in &mut nav.workspaces {
                for cv in &mut ws.canvases {
                    let mut ws_decision: Option<(String, WorkstreamDecision)> = None;
                    if let Some(ask) = cv
                        .pending_asks
                        .iter_mut()
                        .find(|p| p.id.eq_ignore_ascii_case(ask_id))
                    {
                        if !ask.state.is_open() {
                            anyhow::bail!("pending ask {} is already closed", ask.id);
                        }
                        ask.updated_at = chrono::Utc::now().timestamp();
                        let mut f = String::from("--- MAO Answer ---\n");
                        if let Some(ref wsid) = ask.workstream_id {
                            f.push_str(&format!("workstream: {wsid}\n"));
                        }
                        if dismissed {
                            ask.state = PendingAskState::Dismissed(answer_or_dismiss_reason.clone());
                            f.push_str(&format!("pending: {} (dismissed)\n", ask.id));
                            f.push_str(&format!("question: {}\n---\n", ask.question));
                            f.push_str(
                                answer_or_dismiss_reason
                                    .as_deref()
                                    .unwrap_or("(dismissed without comment)"),
                            );
                            f.push('\n');
                        } else {
                            let ans = answer_or_dismiss_reason.clone().unwrap_or_default();
                            ask.state = PendingAskState::Answered(ans.clone());
                            let kind_tag = if ask.is_decision { " (decision)" } else { "" };
                            f.push_str(&format!("pending: {}{kind_tag}\n", ask.id));
                            f.push_str(&format!("question: {}\n---\n", ask.question));
                            f.push_str(&ans);
                            f.push('\n');
                            if let Some(ref wsid) = ask.workstream_id {
                                ws_decision = Some((
                                    wsid.clone(),
                                    WorkstreamDecision {
                                        ask_id: ask.id.clone(),
                                        question: ask.question.clone(),
                                        answer: ans,
                                        answered_at: ask.updated_at,
                                    },
                                ));
                            }
                        }
                        hit = Some((ask.agent_id.clone(), f));
                    }
                    if let Some((wsid, dec)) = ws_decision {
                        if let Some(w) = cv.workstreams.iter_mut().find(|w| w.id == wsid) {
                            w.decisions.push(dec);
                            if w.status == WorkstreamStatus::WaitingOnYou {
                                w.status = WorkstreamStatus::InProgress;
                            }
                        }
                    }
                    if hit.is_some() {
                        break;
                    }
                }
            }
            hit.ok_or_else(|| anyhow::anyhow!("pending ask `{ask_id}` not found"))?
        };

        let _ = self.driver().paste_frame(&agent_id, &frame);
        self.persist();
        Ok(())
    }

    /// Periodic background ticker for Scheduled Routines (`mao routine`).
    pub fn tick_routines_and_timeouts(&self) {
        let now = chrono::Utc::now().timestamp();
        let mut fires: Vec<(String, String, String, Routine)> = Vec::new(); // (ws_name, cv_id, project_dir, routine)
        {
            let mut nav = self.state.write().unwrap();
            for ws in &mut nav.workspaces {
                for cv in &mut ws.canvases {
                    for r in &mut cv.routines {
                        if !r.enabled {
                            continue;
                        }
                        if let Some(max_c) = r.max_count {
                            if r.fire_count >= max_c {
                                r.enabled = false;
                                continue;
                            }
                        }
                        if let Some(next_ts) = r.next_fire_at {
                            if now >= next_ts {
                                r.fire_count += 1;
                                r.last_fired_at = Some(now);
                                r.next_fire_at = compute_next_fire_timestamp(&r.schedule, now);
                                if matches!(r.schedule, RoutineSchedule::Once { .. }) {
                                    r.enabled = false;
                                }
                                fires.push((
                                    ws.name.clone(),
                                    cv.id.clone(),
                                    cv.project_dir.to_string_lossy().to_string(),
                                    r.clone(),
                                ));
                            }
                        }
                    }
                }
            }
        }
        if !fires.is_empty() {
            for (ws_name, cv_id, proj_dir, routine) in fires {
                self.execute_routine_fire(&ws_name, &cv_id, &PathBuf::from(proj_dir), &routine);
            }
            self.persist();
        }
    }

    pub fn execute_routine_fire(
        &self,
        ws_name: &str,
        cv_id: &str,
        project_dir: &PathBuf,
        routine: &Routine,
    ) -> String {
        let mut cmd_text = routine.command.clone();
        if let Some(ref script) = routine.pre_run {
            match run_pre_run_script(script, project_dir, ws_name, &routine.name, "") {
                Ok(stdout) => {
                    if cmd_text.contains("{{output}}") {
                        cmd_text = cmd_text.replace("{{output}}", &stdout);
                    }
                }
                Err(e) => {
                    return format!("skipped routine `{}`: pre-run failed ({e})", routine.name);
                }
            }
        }

        match &routine.target {
            RoutineTarget::Reminder => {
                self.driver()
                    .notify_desktop(&format!("MAO Routine: {}", routine.name), &cmd_text);
                format!("fired desktop reminder `{}`", routine.name)
            }
            RoutineTarget::SleepAgents => {
                let _ = self.set_canvas_agents_sleep(cv_id, true, false, None);
                format!("put canvas agents to sleep via routine `{}`", routine.name)
            }
            RoutineTarget::WakeAgents => {
                let _ = self.set_canvas_agents_sleep(cv_id, false, false, None);
                format!("woke canvas agents via routine `{}`", routine.name)
            }
            RoutineTarget::SelfTerminal(target_name) | RoutineTarget::Terminal(target_name) => {
                let target_node = {
                    let nav = self.state.read().unwrap();
                    let mut found: Option<(String, AgentPreset, AgentLifecycle, TurnState)> = None;
                    for ws in &nav.workspaces {
                        for cv in &ws.canvases {
                            if cv.id == cv_id {
                                for ly in &cv.layers {
                                    for n in &ly.nodes {
                                        if n.id == *target_name
                                            || n.title.eq_ignore_ascii_case(target_name)
                                        {
                                            if let NodeKind::Terminal(ref t) = n.kind {
                                                found = Some((
                                                    n.id.clone(),
                                                    t.preset.clone(),
                                                    t.lifecycle,
                                                    t.turn_state.clone(),
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    found
                };
                let Some((nid, preset, lifecycle, turn)) = target_node else {
                    return "skipped, terminal not found".to_string();
                };
                if preset == AgentPreset::Shell {
                    return "skipped, routine never writes to a plain Shell".to_string();
                }
                if lifecycle != AgentLifecycle::Running {
                    return "skipped, agent asleep or not running".to_string();
                }
                if routine.skip_if_busy && matches!(turn, TurnState::Working) {
                    return "skipped, agent busy".to_string();
                }
                let frame = format!(
                    "--- MAO Message ---\nroutine: {}\n---\n{}\n",
                    routine.name, cmd_text
                );
                let _ = self.driver().paste_frame(&nid, &frame);
                if routine.notify {
                    self.driver()
                        .notify_desktop("MAO Routine Fired", &routine.name);
                }
                format!("fired routine `{}` into `{nid}`", routine.name)
            }
            RoutineTarget::Flow(flow_name) => {
                match self.start_flow_run(cv_id, "Main", flow_name, Some(cmd_text), false) {
                    Ok(msg) => msg,
                    Err(e) => format!("routine flow start refused: {e}"),
                }
            }
            RoutineTarget::SpawnAgent(preset_str) => {
                format!("spawned `{preset_str}` for routine `{}`", routine.name)
            }
        }
    }

    pub fn set_canvas_agents_sleep(
        &self,
        cv_id: &str,
        sleep: bool,
        now_immediate: bool,
        caller_id: Option<&str>,
    ) -> Result<String> {
        let mut stopped = Vec::new();
        let mut finishing = Vec::new();
        let mut already = Vec::new();
        let mut woken = Vec::new();
        let mut to_boot = Vec::new();

        {
            let mut nav = self.state.write().unwrap();
            for ws in &mut nav.workspaces {
                if let Some(cv) = ws.canvases.iter_mut().find(|c| c.id == cv_id) {
                    let ws_id_found = ws.id.clone();
                    for ly in &mut cv.layers {
                        if ly.lifecycle != LayerLifecycle::Available {
                            continue;
                        }
                        for node in &mut ly.nodes {
                            if let NodeKind::Terminal(ref mut t) = node.kind {
                                if sleep {
                                    let is_caller = caller_id == Some(node.id.as_str());
                                    if t.lifecycle == AgentLifecycle::Sleeping {
                                        already.push(node.title.clone());
                                    } else if is_caller
                                        || (!now_immediate
                                            && matches!(t.turn_state, TurnState::Working))
                                    {
                                        t.lifecycle = AgentLifecycle::SleepPending;
                                        finishing.push(node.title.clone());
                                    } else {
                                        t.lifecycle = AgentLifecycle::Sleeping;
                                        stopped.push((node.id.clone(), node.title.clone()));
                                    }
                                } else if t.lifecycle != AgentLifecycle::Running {
                                    woken.push(node.title.clone());
                                    to_boot.push((
                                        ws_id_found.clone(),
                                        cv.id.clone(),
                                        ly.name.clone(),
                                        node.id.clone(),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        if sleep {
            for (nid, _) in &stopped {
                let _ = self.driver().stop_terminal(nid);
            }
            self.persist();
            Ok(format!(
                "Sleep: stopped [{}], finishing turn [{}], already asleep [{}].",
                stopped
                    .into_iter()
                    .map(|(_, n)| n)
                    .collect::<Vec<_>>()
                    .join(", "),
                finishing.join(", "),
                already.join(", ")
            ))
        } else {
            for (ws_id, c_id, ly_name, nid) in to_boot {
                let _ = self.boot_terminal_node(&ws_id, &c_id, &ly_name, &nid);
            }
            self.persist();
            Ok(format!("Woke agents: [{}].", woken.join(", ")))
        }
    }

    /// Starts a `flow` run from a note on `(canvas_id, layer_name)`.
    /// Enforces MAO's strict safety invariant: flows containing a `script` stage can ONLY be started by the person (`by_person = true`).
    pub fn start_flow_run(
        &self,
        canvas_id: &str,
        layer_name: &str,
        flow_selector: &str,
        input: Option<String>,
        by_person: bool,
    ) -> Result<String> {
        let (note_id, note_title, markdown, parsed, project_dir) = {
            let nav = self.state.read().unwrap();
            let cv = nav
                .workspaces
                .iter()
                .flat_map(|w| &w.canvases)
                .find(|c| c.id == canvas_id)
                .ok_or_else(|| anyhow::anyhow!("canvas not found"))?;
            let ly = cv
                .layers
                .iter()
                .find(|l| l.name == layer_name)
                .ok_or_else(|| anyhow::anyhow!("layer not found"))?;

            let mut matched_note: Option<(&CanvasNode, ParsedFlowAlias)> = None;
            for n in &ly.nodes {
                if let NodeKind::Note(ref nd) = n.kind {
                    if nd.has_flow() {
                        let rep = parse_and_check_flow_markdown(&nd.content, &n.title);
                        if let Some(fl) = rep.flow.clone() {
                            if n.id == flow_selector
                                || n.title.eq_ignore_ascii_case(flow_selector)
                                || fl.name.eq_ignore_ascii_case(flow_selector)
                            {
                                if !rep.ready {
                                    anyhow::bail!(
                                        "flow `{}` has errors and cannot run:\n{}",
                                        fl.name,
                                        rep.format_outline()
                                    );
                                }
                                matched_note = Some((n, fl));
                                break;
                            }
                        }
                    }
                }
            }
            let (node, fl) = matched_note
                .ok_or_else(|| anyhow::anyhow!("no flow named `{flow_selector}` on this canvas"))?;
            if fl.has_script_stage && !by_person {
                anyhow::bail!(
                    "flow `{}` runs a program on the computer; only the person starts it: ask them to press Start on its note",
                    fl.name
                );
            }
            if fl.uses_input && input.as_deref().unwrap_or("").trim().is_empty() {
                anyhow::bail!(
                    "`{}` reads {{{{input}}}}: say what the run works on, `mao flow start \"{}\" --input \"...\"`",
                    fl.name,
                    fl.name
                );
            }
            if let Some(runs) = cv.flow_runs.get(&fl.name) {
                if runs
                    .first()
                    .map(|r| matches!(r.state, FlowRunState::Running | FlowRunState::NeedsPerson))
                    .unwrap_or(false)
                {
                    anyhow::bail!(
                        "`{}` is already running. `mao flow status` says where.",
                        fl.name
                    );
                }
            }
            let NodeKind::Note(ref nd) = node.kind else {
                unreachable!()
            };
            (
                node.id.clone(),
                node.title.clone(),
                nd.content.clone(),
                fl,
                ly.worktree_path.clone(),
            )
        };

        let _ = note_title;
        let run_id = format!("run-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let start_stage = parsed.start.clone();
        let record = FlowRunRecord {
            run_id: run_id.clone(),
            flow_name: parsed.name.clone(),
            note_id: note_id.clone(),
            input: input.clone(),
            current_stage: start_stage.clone(),
            current_task_id: None,
            state: FlowRunState::Running,
            error_message: None,
            person_prompt: None,
            person_outcomes: Vec::new(),
            arrow_counts: BTreeMap::new(),
            stage_outputs: BTreeMap::new(),
            stage_outcomes: BTreeMap::new(),
            history: Vec::new(),
            snapshot_markdown: markdown,
            started_by_person: by_person,
            started_at: chrono::Utc::now().timestamp(),
            finished_at: None,
        };

        {
            let mut nav = self.state.write().unwrap();
            if let Some(cv) = nav
                .workspaces
                .iter_mut()
                .flat_map(|w| &mut w.canvases)
                .find(|c| c.id == canvas_id)
            {
                let list = cv.flow_runs.entry(parsed.name.clone()).or_default();
                list.insert(0, record);
                if list.len() > 10 {
                    list.truncate(10);
                }
            }
        }

        self.advance_flow_to_stage(canvas_id, layer_name, &parsed.name, &run_id, &start_stage, &project_dir)?;
        self.persist();
        Ok(format!(
            "Started flow `{}` ({run_id}) at stage `{start_stage}`.",
            parsed.name
        ))
    }

    pub fn advance_flow_to_stage(
        &self,
        canvas_id: &str,
        layer_name: &str,
        flow_name: &str,
        run_id: &str,
        stage_name: &str,
        project_dir: &PathBuf,
    ) -> Result<()> {
        let (parsed, input_val, outputs, outcomes, note_id) = {
            let nav = self.state.read().unwrap();
            let cv = nav
                .workspaces
                .iter()
                .flat_map(|w| &w.canvases)
                .find(|c| c.id == canvas_id)
                .ok_or_else(|| anyhow::anyhow!("canvas missing"))?;
            let run = cv
                .flow_runs
                .get(flow_name)
                .and_then(|v| v.iter().find(|r| r.run_id == run_id))
                .ok_or_else(|| anyhow::anyhow!("flow run missing"))?;
            let rep = parse_and_check_flow_markdown(&run.snapshot_markdown, flow_name);
            let fl = rep
                .flow
                .ok_or_else(|| anyhow::anyhow!("flow snapshot unreadable"))?;
            (
                fl,
                run.input.clone(),
                run.stage_outputs.clone(),
                run.stage_outcomes.clone(),
                run.note_id.clone(),
            )
        };

        let Some(stage_def) = parsed.stages.iter().find(|s| s.name == stage_name).cloned() else {
            anyhow::bail!("stage `{stage_name}` missing in flow");
        };

        match &stage_def.actor {
            FlowActor::End => {
                self.finish_flow_run(canvas_id, flow_name, run_id, stage_name, FlowRunState::Ended, None);
            }
            FlowActor::NotifyPerson => {
                let msg = stage_def
                    .prompt
                    .as_deref()
                    .map(|p| interpolate_flow_prompt(p, input_val.as_deref(), &outputs, &outcomes))
                    .unwrap_or_else(|| format!("Flow `{flow_name}` reached `{stage_name}`."));
                self.driver()
                    .notify_desktop(&format!("Flow: {flow_name}"), &msg);
                self.record_flow_visit(
                    canvas_id,
                    flow_name,
                    run_id,
                    stage_name,
                    "notify the person",
                    None,
                    &msg,
                    false,
                );
                if let Some(ar) = stage_def.arrows.first() {
                    let next = self.pick_flow_arrow_target(canvas_id, flow_name, run_id, stage_name, ar, parsed.on_error.as_deref());
                    if let Some(nx) = next {
                        self.advance_flow_to_stage(canvas_id, layer_name, flow_name, run_id, &nx, project_dir)?;
                    } else {
                        self.finish_flow_run(canvas_id, flow_name, run_id, stage_name, FlowRunState::Failed, Some("arrow limit exceeded".to_string()));
                    }
                } else {
                    self.finish_flow_run(canvas_id, flow_name, run_id, stage_name, FlowRunState::Ended, None);
                }
            }
            FlowActor::AskPerson => {
                let prompt_text = stage_def
                    .prompt
                    .as_deref()
                    .map(|p| interpolate_flow_prompt(p, input_val.as_deref(), &outputs, &outcomes))
                    .unwrap_or_else(|| format!("Decision needed at `{stage_name}`"));
                let opts: Vec<String> = stage_def
                    .arrows
                    .iter()
                    .filter_map(|a| a.outcome.clone())
                    .collect();
                let mut nav = self.state.write().unwrap();
                if let Some(cv) = nav
                    .workspaces
                    .iter_mut()
                    .flat_map(|w| &mut w.canvases)
                    .find(|c| c.id == canvas_id)
                {
                    if let Some(run) = cv
                        .flow_runs
                        .get_mut(flow_name)
                        .and_then(|v| v.iter_mut().find(|r| r.run_id == run_id))
                    {
                        run.current_stage = stage_name.to_string();
                        run.state = FlowRunState::NeedsPerson;
                        run.person_prompt = Some(prompt_text);
                        run.person_outcomes = if opts.is_empty() {
                            vec!["continue".to_string()]
                        } else {
                            opts
                        };
                    }
                }
            }
            FlowActor::Script(argv) => {
                if argv.is_empty() {
                    self.finish_flow_run(canvas_id, flow_name, run_id, stage_name, FlowRunState::Failed, Some("empty script command".to_string()));
                    return Ok(());
                }
                let out = std::process::Command::new(&argv[0])
                    .args(&argv[1..])
                    .current_dir(project_dir)
                    .output();
                let (outcome, summary, ok_exec) = match out {
                    Ok(o) => {
                        let combined = format!(
                            "{}{}",
                            String::from_utf8_lossy(&o.stdout),
                            String::from_utf8_lossy(&o.stderr)
                        )
                        .trim()
                        .to_string();
                        let oc = if o.status.success() { "passed" } else { "failed" };
                        (oc.to_string(), combined, true)
                    }
                    Err(e) => ("failed".to_string(), format!("script failed to start: {e}"), false),
                };
                self.record_flow_visit(
                    canvas_id,
                    flow_name,
                    run_id,
                    stage_name,
                    &stage_def.actor.display(),
                    Some(outcome.clone()),
                    &summary,
                    !ok_exec,
                );
                if !ok_exec {
                    if let Some(ref err_st) = parsed.on_error {
                        self.advance_flow_to_stage(canvas_id, layer_name, flow_name, run_id, err_st, project_dir)?;
                    } else {
                        self.finish_flow_run(canvas_id, flow_name, run_id, stage_name, FlowRunState::Failed, Some(summary));
                    }
                    return Ok(());
                }
                self.route_flow_after_outcome(
                    canvas_id,
                    layer_name,
                    flow_name,
                    run_id,
                    &stage_def,
                    Some(&outcome),
                    parsed.on_error.as_deref(),
                    project_dir,
                )?;
            }
            FlowActor::Agent(agent_name) => {
                // Find wired agent on the same layer
                let (agent_id, task_id, asleep) = {
                    let mut nav = self.state.write().unwrap();
                    let task_id = nav.next_task_seq;
                    nav.next_task_seq += 1;
                    let cv = nav
                        .workspaces
                        .iter_mut()
                        .flat_map(|w| &mut w.canvases)
                        .find(|c| c.id == canvas_id)
                        .ok_or_else(|| anyhow::anyhow!("canvas missing"))?;
                    let ly = cv
                        .layers
                        .iter()
                        .find(|l| l.name == layer_name)
                        .ok_or_else(|| anyhow::anyhow!("layer missing"))?;
                    let agent_node = ly
                        .nodes
                        .iter()
                        .find(|n| {
                            matches!(n.kind, NodeKind::Terminal(_))
                                && n.title.eq_ignore_ascii_case(agent_name)
                        })
                        .ok_or_else(|| {
                            anyhow::anyhow!("agent `{agent_name}` named in flow is not on this layer")
                        })?;
                    let wired = ly.edges.iter().any(|e| {
                        (e.from_id == note_id && e.to_id == agent_node.id)
                            || (e.to_id == note_id && e.from_id == agent_node.id)
                    });
                    if !wired {
                        anyhow::bail!(
                            "flow note is not wired to agent `{agent_name}`; connect them on the canvas first"
                        );
                    }
                    let asleep = match &agent_node.kind {
                        NodeKind::Terminal(t) => t.lifecycle != AgentLifecycle::Running,
                        _ => true,
                    };
                    if let Some(run) = cv
                        .flow_runs
                        .get_mut(flow_name)
                        .and_then(|v| v.iter_mut().find(|r| r.run_id == run_id))
                    {
                        run.current_stage = stage_name.to_string();
                        run.current_task_id = Some(task_id);
                        run.state = FlowRunState::Running;
                    }
                    (agent_node.id.clone(), task_id, asleep)
                };

                let allowed_outcomes: Vec<String> = stage_def
                    .arrows
                    .iter()
                    .filter_map(|a| a.outcome.clone())
                    .collect();
                let body = stage_def
                    .prompt
                    .as_deref()
                    .map(|p| interpolate_flow_prompt(p, input_val.as_deref(), &outputs, &outcomes))
                    .unwrap_or_default();
                let outcome_line = if !allowed_outcomes.is_empty() {
                    format!(
                        "\n\nAnswer with exactly one of: {}\nRun: `mao result --outcome <choice> {task_id} \"<summary>\"`",
                        allowed_outcomes.join(" | ")
                    )
                } else {
                    format!("\n\nWhen done, run: `mao result {task_id} \"<summary>\"`")
                };

                let rec = TaskRecord {
                    id: task_id,
                    canvas_id: canvas_id.to_string(),
                    layer_name: layer_name.to_string(),
                    sender_id: note_id,
                    sender_name: format!("flow:{flow_name}"),
                    recipient_id: agent_id.clone(),
                    recipient_name: agent_name.clone(),
                    workstream_id: None,
                    prompt: format!("[Flow `{flow_name}` · stage `{stage_name}`]\n{body}{outcome_line}"),
                    state: TaskState::Pending,
                    waiting_for_wake: asleep,
                    progress: None,
                    allowed_outcomes,
                    chosen_outcome: None,
                    flow_name: Some(flow_name.to_string()),
                    flow_run_id: Some(run_id.to_string()),
                    flow_stage: Some(stage_name.to_string()),
                    result: None,
                    result_unread: true,
                    pasted_to_pty: false,
                    created_at: chrono::Utc::now().timestamp(),
                    updated_at: chrono::Utc::now().timestamp(),
                };
                self.tasks.write().unwrap().insert(task_id, rec);
                self.deliver_pending_tasks_for(&agent_id);
            }
        }
        Ok(())
    }

    pub fn answer_flow_person_stage(
        &self,
        canvas_id: &str,
        layer_name: &str,
        flow_name: &str,
        chosen_outcome: &str,
    ) -> Result<()> {
        let (run_id, stage_name, stage_def, on_error, project_dir) = {
            let nav = self.state.read().unwrap();
            let cv = nav
                .workspaces
                .iter()
                .flat_map(|w| &w.canvases)
                .find(|c| c.id == canvas_id)
                .ok_or_else(|| anyhow::anyhow!("canvas missing"))?;
            let ly = cv
                .layers
                .iter()
                .find(|l| l.name == layer_name)
                .ok_or_else(|| anyhow::anyhow!("layer missing"))?;
            let run = cv
                .flow_runs
                .get(flow_name)
                .and_then(|v| v.first())
                .ok_or_else(|| anyhow::anyhow!("flow run missing"))?;
            if run.state != FlowRunState::NeedsPerson {
                anyhow::bail!("flow `{flow_name}` is not waiting on the person");
            }
            let rep = parse_and_check_flow_markdown(&run.snapshot_markdown, flow_name);
            let fl = rep.flow.ok_or_else(|| anyhow::anyhow!("flow parse error"))?;
            let st = fl
                .stages
                .iter()
                .find(|s| s.name == run.current_stage)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("current stage missing"))?;
            (
                run.run_id.clone(),
                run.current_stage.clone(),
                st,
                fl.on_error.clone(),
                ly.worktree_path.clone(),
            )
        };

        self.record_flow_visit(
            canvas_id,
            flow_name,
            &run_id,
            &stage_name,
            "ask the person",
            Some(chosen_outcome.to_string()),
            chosen_outcome,
            false,
        );
        self.route_flow_after_outcome(
            canvas_id,
            layer_name,
            flow_name,
            &run_id,
            &stage_def,
            Some(chosen_outcome),
            on_error.as_deref(),
            &project_dir,
        )?;
        self.persist();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn route_flow_after_outcome(
        &self,
        canvas_id: &str,
        layer_name: &str,
        flow_name: &str,
        run_id: &str,
        stage_def: &crate::flow::FlowStageDef,
        chosen_outcome: Option<&str>,
        on_error: Option<&str>,
        project_dir: &PathBuf,
    ) -> Result<()> {
        if stage_def.arrows.is_empty() {
            self.finish_flow_run(
                canvas_id,
                flow_name,
                run_id,
                &stage_def.name,
                FlowRunState::Ended,
                None,
            );
            return Ok(());
        }
        let matched = if let Some(oc) = chosen_outcome {
            stage_def
                .arrows
                .iter()
                .find(|a| {
                    a.outcome
                        .as_deref()
                        .map(|x| x.eq_ignore_ascii_case(oc))
                        .unwrap_or(false)
                })
                .or_else(|| stage_def.arrows.iter().find(|a| a.outcome.is_none()))
        } else {
            stage_def.arrows.first()
        };

        let Some(arrow) = matched else {
            self.finish_flow_run(
                canvas_id,
                flow_name,
                run_id,
                &stage_def.name,
                FlowRunState::Failed,
                Some(format!("no arrow matched outcome {:?}", chosen_outcome)),
            );
            return Ok(());
        };

        if let Some(next_stage) =
            self.pick_flow_arrow_target(canvas_id, flow_name, run_id, &stage_def.name, arrow, on_error)
        {
            self.advance_flow_to_stage(
                canvas_id,
                layer_name,
                flow_name,
                run_id,
                &next_stage,
                project_dir,
            )?;
        } else {
            self.finish_flow_run(
                canvas_id,
                flow_name,
                run_id,
                &stage_def.name,
                FlowRunState::Failed,
                Some("loop trip limit reached with no fallback route".to_string()),
            );
        }
        Ok(())
    }

    fn pick_flow_arrow_target(
        &self,
        canvas_id: &str,
        flow_name: &str,
        run_id: &str,
        from_stage: &str,
        arrow: &crate::flow::FlowArrow,
        on_error: Option<&str>,
    ) -> Option<String> {
        let key = format!(
            "{from_stage}:{}->{}",
            arrow.outcome.as_deref().unwrap_or("*"),
            arrow.target
        );
        let mut nav = self.state.write().unwrap();
        let cv = nav
            .workspaces
            .iter_mut()
            .flat_map(|w| &mut w.canvases)
            .find(|c| c.id == canvas_id)?;
        let run = cv
            .flow_runs
            .get_mut(flow_name)?
            .iter_mut()
            .find(|r| r.run_id == run_id)?;
        let count = run.arrow_counts.entry(key).or_insert(0);
        if let Some(max_n) = arrow.max_times {
            if *count >= max_n {
                return arrow
                    .then_stage
                    .clone()
                    .or_else(|| on_error.map(|s| s.to_string()));
            }
        }
        *count += 1;
        Some(arrow.target.clone())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_flow_visit(
        &self,
        canvas_id: &str,
        flow_name: &str,
        run_id: &str,
        stage_name: &str,
        actor: &str,
        outcome: Option<String>,
        summary: &str,
        failed: bool,
    ) {
        let now = chrono::Utc::now().timestamp();
        let mut nav = self.state.write().unwrap();
        if let Some(cv) = nav
            .workspaces
            .iter_mut()
            .flat_map(|w| &mut w.canvases)
            .find(|c| c.id == canvas_id)
        {
            if let Some(run) = cv
                .flow_runs
                .get_mut(flow_name)
                .and_then(|v| v.iter_mut().find(|r| r.run_id == run_id))
            {
                run.stage_outputs
                    .insert(stage_name.to_string(), summary.to_string());
                if let Some(ref oc) = outcome {
                    run.stage_outcomes
                        .insert(stage_name.to_string(), oc.clone());
                }
                run.person_prompt = None;
                run.person_outcomes.clear();
                run.history.push(FlowStageVisit {
                    stage: stage_name.to_string(),
                    actor: actor.to_string(),
                    outcome,
                    summary: summary.to_string(),
                    failed,
                    started_at: now,
                    finished_at: Some(now),
                });
            }
        }
    }

    pub fn finish_flow_run(
        &self,
        canvas_id: &str,
        flow_name: &str,
        run_id: &str,
        final_stage: &str,
        state: FlowRunState,
        err: Option<String>,
    ) {
        let now = chrono::Utc::now().timestamp();
        let mut nav = self.state.write().unwrap();
        if let Some(cv) = nav
            .workspaces
            .iter_mut()
            .flat_map(|w| &mut w.canvases)
            .find(|c| c.id == canvas_id)
        {
            if let Some(run) = cv
                .flow_runs
                .get_mut(flow_name)
                .and_then(|v| v.iter_mut().find(|r| r.run_id == run_id))
            {
                run.current_stage = final_stage.to_string();
                run.current_task_id = None;
                run.state = state;
                run.error_message = err;
                run.finished_at = Some(now);
            }
        }
    }
}

type ParsedFlowAlias = crate::flow::ParsedFlow;

fn spec_node_id(s: &str) -> String {
    s.to_string()
}

pub fn format_task_delivery_frame(t: &TaskRecord) -> String {
    let mut s = String::from("--- MAO Message ---\n");
    s.push_str(&format!("task: {}\n", t.id));
    s.push_str(&format!("from: {}\n", t.sender_name));
    if let Some(ref ws) = t.workstream_id {
        s.push_str(&format!("workstream: {ws}\n"));
    }
    if !t.allowed_outcomes.is_empty() {
        s.push_str(&format!(
            "outcomes: {}\n",
            t.allowed_outcomes.join(" | ")
        ));
    }
    s.push_str("---\n");
    s.push_str(&t.prompt);
    if !t.prompt.contains("mao result") {
        s.push_str(&format!(
            "\n\nWhen finished, complete this task with: `mao result {} \"<summary>\"`",
            t.id
        ));
    }
    s.push('\n');
    s
}

pub fn format_task_result_frame(t: &TaskRecord) -> String {
    let ws_tag = t
        .workstream_id
        .as_ref()
        .map(|w| format!(" ({w})"))
        .unwrap_or_default();
    let st_word = if t.state == TaskState::Failed {
        "failed"
    } else {
        "completed"
    };
    format!(
        "\n[mao] Result for Task {}{ws_tag} from {} ({st_word}):\n{}\n",
        t.id,
        t.recipient_name,
        t.result.as_deref().unwrap_or("(no summary)")
    )
}
