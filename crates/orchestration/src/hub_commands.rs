use crate::flow::parse_and_check_flow_markdown;
use crate::hub::{format_task_result_frame, OrchestrationHub};
use crate::layer::{
    archive_git_worktree, create_git_worktree, current_git_branch, is_git_repo, merge_layer_branch,
    slugify_branch,
};
use crate::pack::{create_workspace_backup, list_workspace_backups};
use crate::routine::compute_next_fire_timestamp;
use openmao_protocol::model::*;
use openmao_protocol::paths::{attachments_dir, expand_tilde};
use openmao_protocol::rpc::{BridgeEnvelope, BridgeRequest, BridgeResponse};
use openmao_protocol::theme::ThreadColor;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone)]
struct CallerContext {
    ws_id: String,
    ws_name: String,
    canvas_id: String,
    canvas_name: String,
    layer_name: String,
    node_id: String,
    node_title: String,
    node_color: String,
    orchestrator: bool,
    has_external_caller: bool,
}

impl OrchestrationHub {
    fn resolve_caller(&self, env: &BridgeEnvelope) -> CallerContext {
        let nav = self.state.read().unwrap();
        if let Some(ref pid) = env.caller_peer_id {
            for ws in &nav.workspaces {
                for cv in &ws.canvases {
                    for ly in &cv.layers {
                        for node in &ly.nodes {
                            if node.id == *pid {
                                if let NodeKind::Terminal(ref t) = node.kind {
                                    let token_ok = env
                                        .caller_peer_token
                                        .as_deref()
                                        .map(|tk| tk.is_empty() || tk == t.peer_token)
                                        .unwrap_or(true);
                                    if token_ok {
                                        return CallerContext {
                                            ws_id: ws.id.clone(),
                                            ws_name: ws.name.clone(),
                                            canvas_id: cv.id.clone(),
                                            canvas_name: cv.name.clone(),
                                            layer_name: ly.name.clone(),
                                            node_id: node.id.clone(),
                                            node_title: node.title.clone(),
                                            node_color: node.color_hex.clone(),
                                            orchestrator: t.orchestrator,
                                            has_external_caller: false,
                                        };
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Fallback when called from user's external shell outside a canvas terminal:
        // attaches to the active canvas's lead/orchestrator context with Orchestrator privileges.
        let ws_id = nav.active_workspace_id.clone();
        let cv_id = nav.active_canvas_id.clone();
        let ly_name = nav.active_layer_name.clone();
        let ws = nav
            .workspaces
            .iter()
            .find(|w| w.id == ws_id)
            .or_else(|| nav.workspaces.first())
            .cloned();
        if let Some(w) = ws {
            if let Some(c) = w
                .canvases
                .iter()
                .find(|c| c.id == cv_id)
                .or_else(|| w.canvases.first())
            {
                let first_term = c
                    .layers
                    .iter()
                    .find(|l| l.name == ly_name)
                    .or_else(|| c.layers.first())
                    .and_then(|l| {
                        l.nodes
                            .iter()
                            .find(|n| matches!(n.kind, NodeKind::Terminal(_)))
                    });
                return CallerContext {
                    ws_id: w.id.clone(),
                    ws_name: w.name.clone(),
                    canvas_id: c.id.clone(),
                    canvas_name: c.name.clone(),
                    layer_name: ly_name,
                    node_id: first_term
                        .map(|n| n.id.clone())
                        .unwrap_or_else(|| "person-shell".to_string()),
                    node_title: first_term
                        .map(|n| n.title.clone())
                        .unwrap_or_else(|| "Person".to_string()),
                    node_color: "#4685fe".to_string(),
                    orchestrator: true,
                    has_external_caller: true,
                };
            }
        }
        CallerContext {
            ws_id: "ws-1".to_string(),
            ws_name: "Default".to_string(),
            canvas_id: "canvas-1".to_string(),
            canvas_name: "Main".to_string(),
            layer_name: "Main".to_string(),
            node_id: "person-shell".to_string(),
            node_title: "Person".to_string(),
            node_color: "#4685fe".to_string(),
            orchestrator: true,
            has_external_caller: true,
        }
    }

    fn require_orchestrator(caller: &CallerContext) -> std::result::Result<(), BridgeResponse> {
        if caller.orchestrator {
            Ok(())
        } else {
            Err(BridgeResponse::fail(
                "Forbidden",
                "Forbidden: this terminal is not an Orchestrator",
            ))
        }
    }

    pub async fn handle_envelope(&self, env: BridgeEnvelope) -> BridgeResponse {
        let caller = self.resolve_caller(&env);
        match env.request {
            BridgeRequest::Ping => BridgeResponse::success(format!(
                "openmao {} ({}/{}/{})",
                openmao_protocol::VERSION,
                caller.ws_name,
                caller.canvas_name,
                caller.layer_name
            )),
            BridgeRequest::List { all } => self.cmd_list(&caller, all),
            BridgeRequest::PeersJson => self.cmd_peers_json(&caller),
            BridgeRequest::SendTask {
                recipient,
                prompt,
                workstream,
                wait,
            } => {
                self.cmd_send_or_ask(&caller, &recipient, &prompt, workstream, wait)
                    .await
            }
            BridgeRequest::AskBatch {
                targets,
                workstream,
            } => self.cmd_ask_batch(&caller, targets, workstream).await,
            BridgeRequest::AskRaw {
                recipient,
                raw_input,
            } => self.cmd_ask_raw(&caller, &recipient, &raw_input),
            BridgeRequest::WaitTask { task_id } => self.cmd_wait_task(task_id).await,
            BridgeRequest::CheckAgent { agent } => self.cmd_check_agent(&caller, &agent),
            BridgeRequest::TasksJson => self.cmd_tasks_json(&caller),
            BridgeRequest::NextTask { timeout_ms } => self.cmd_next_task(&caller, timeout_ms).await,
            BridgeRequest::CompleteTask {
                task_id,
                summary,
                outcome,
                failed,
            } => self.cmd_complete_task(&caller, task_id, summary, outcome, failed),
            BridgeRequest::TaskProgress {
                task_id,
                done,
                total,
                title,
                now,
            } => self.cmd_task_progress(&caller, task_id, done, total, title, now),
            BridgeRequest::AgentState { state } => self.cmd_agent_state(&caller, &state),
            BridgeRequest::AgentEvent {
                permission,
                payload,
            } => self.cmd_agent_event(&caller, permission, payload),
            BridgeRequest::ChatSay {
                text,
                file,
                attachments,
                progress,
                progress_kind,
            } => self.cmd_chat_say(&caller, text, file, attachments, progress, progress_kind),
            BridgeRequest::ChatRecall {
                color,
                list_threads,
                turns,
                all,
                last_span,
                from_date,
                to_date,
                as_json,
            } => self.cmd_chat_recall(
                &caller,
                color,
                list_threads,
                turns,
                all,
                last_span,
                from_date,
                to_date,
                as_json,
            ),
            BridgeRequest::AskPerson {
                question,
                workstream,
                options,
                decision,
                blocking,
            } => self.cmd_ask_person(&caller, question, workstream, options, decision, blocking),
            BridgeRequest::AskPersonList { all } => self.cmd_ask_person_list(&caller, all),
            BridgeRequest::AskPersonResolve { ask_id, reason } => {
                self.cmd_ask_person_close(&caller, &ask_id, reason, false)
            }
            BridgeRequest::AskPersonWithdraw { ask_id, reason } => {
                self.cmd_ask_person_close(&caller, &ask_id, Some(reason), true)
            }
            BridgeRequest::WorkstreamNew { title } => self.cmd_workstream_new(&caller, &title),
            BridgeRequest::WorkstreamList { all } => self.cmd_workstream_list(&caller, all),
            BridgeRequest::WorkstreamShow { id } => self.cmd_workstream_show(&caller, &id),
            BridgeRequest::WorkstreamStatus {
                id,
                summary,
                blocked,
            } => self.cmd_workstream_status(&caller, &id, &summary, blocked),
            BridgeRequest::WorkstreamRename { id, title } => {
                self.cmd_workstream_rename(&caller, &id, &title)
            }
            BridgeRequest::WorkstreamDone { id, note } => {
                self.cmd_workstream_done(&caller, &id, note)
            }
            BridgeRequest::WorkstreamAttach { id, task_ids } => {
                self.cmd_workstream_attach(&caller, &id, &task_ids)
            }
            BridgeRequest::NoteListJson => self.cmd_note_list_json(&caller),
            BridgeRequest::NoteRead {
                name,
                start_line,
                line_count,
            } => self.cmd_note_read(&caller, &name, start_line, line_count),
            BridgeRequest::NoteWrite { name, content } => {
                self.cmd_note_mutate(&caller, &name, NoteMutOp::Write(content))
            }
            BridgeRequest::NoteEdit {
                name,
                old_text,
                new_text,
            } => self.cmd_note_mutate(&caller, &name, NoteMutOp::Edit(old_text, new_text)),
            BridgeRequest::NoteAppend { name, content } => {
                self.cmd_note_mutate(&caller, &name, NoteMutOp::Append(content))
            }
            BridgeRequest::NoteCreate {
                name,
                content,
                stack,
                layer,
                canvas,
                connect,
            } => self.cmd_note_create(&caller, name, content, stack, layer, canvas, connect),
            BridgeRequest::NoteStack { note, binder } => {
                self.cmd_note_stack(&caller, &note, binder)
            }
            BridgeRequest::NoteUnstack { note } => self.cmd_note_unstack(&caller, &note),
            BridgeRequest::NoteDelete { note } => self.cmd_note_delete(&caller, &note),
            BridgeRequest::Recruit {
                name,
                preset,
                role,
                replace,
                layer,
                canvas,
                dir,
                model,
                effort,
                connect,
            } => self.cmd_recruit(
                &caller, name, preset, role, replace, layer, canvas, dir, model, effort, connect,
            ),
            BridgeRequest::Dismiss { name } => self.cmd_dismiss(&caller, &name),
            BridgeRequest::StartDraft { name } => self.cmd_start_draft(&caller, &name),
            BridgeRequest::Sleep { agent, canvas, now } => {
                self.cmd_sleep_or_wake(&caller, agent, canvas, true, now)
            }
            BridgeRequest::Wake { agent, canvas } => {
                self.cmd_sleep_or_wake(&caller, agent, canvas, false, false)
            }
            BridgeRequest::Connect {
                from,
                to,
                layer,
                canvas,
            } => self.cmd_connect(&caller, &from, &to, layer, canvas),
            BridgeRequest::PresetList => self.cmd_preset_list(),
            BridgeRequest::RoleList => self.cmd_role_list(&caller),
            BridgeRequest::RoleShow { name } => self.cmd_role_show(&caller, &name),
            BridgeRequest::RoleCreate {
                name,
                prompt,
                global,
            } => self.cmd_role_create(&caller, name, prompt, global),
            BridgeRequest::RoleEdit {
                name,
                old_text,
                new_text,
                global,
            } => self.cmd_role_edit(&caller, &name, old_text, new_text, global),
            BridgeRequest::RoleWrite { name, prompt } => self.cmd_role_write(&caller, &name, prompt),
            BridgeRequest::RoleAssign { agent, role } => self.cmd_role_assign(&caller, &agent, role),
            BridgeRequest::Notify { message } => self.cmd_notify(&caller, &message),
            BridgeRequest::FlowStatus => self.cmd_flow_status(&caller),
            BridgeRequest::FlowStart { name, input } => self.cmd_flow_start(&caller, &name, input),
            BridgeRequest::FlowStop { name } => self.cmd_flow_stop(&caller, &name),
            BridgeRequest::FlowRuns { name } => self.cmd_flow_runs(&caller, &name),
            BridgeRequest::FlowShow { name, run_back } => {
                self.cmd_flow_show(&caller, &name, run_back)
            }
            BridgeRequest::WorkspaceList => self.cmd_workspace_list(&caller),
            BridgeRequest::WorkspaceCreate { name } => self.cmd_workspace_create(&caller, &name),
            BridgeRequest::WorkspaceRename { old_name, new_name } => {
                self.cmd_workspace_rename(&caller, &old_name, &new_name)
            }
            BridgeRequest::CanvasCreate {
                name,
                dir,
                workspace,
                folder,
                root,
                from,
                icon,
            } => self.cmd_canvas_create(&caller, name, dir, workspace, folder, root, from, icon),
            BridgeRequest::CanvasMove {
                name,
                folder,
                root,
                workspace,
            } => self.cmd_canvas_move(&caller, &name, folder, root, workspace),
            BridgeRequest::CanvasRename { old_name, new_name } => {
                self.cmd_canvas_rename(&caller, &old_name, &new_name)
            }
            BridgeRequest::LayerList => self.cmd_layer_list(&caller),
            BridgeRequest::LayerStatus {
                text,
                state,
                progress,
                layer,
                clear,
            } => self.cmd_layer_status(&caller, text, state, progress, layer, clear),
            BridgeRequest::LayerCreate {
                name,
                branch,
                existing_branch,
                copy_main,
                repos,
                only_main,
            } => self.cmd_layer_create(
                &caller,
                name,
                branch,
                existing_branch,
                copy_main,
                repos,
                only_main,
            ),
            BridgeRequest::LayerArchive {
                name,
                save_changes,
                force,
            } => self.cmd_layer_archive(&caller, &name, save_changes, force),
            BridgeRequest::LayerRestore { name } => self.cmd_layer_restore(&caller, &name),
            BridgeRequest::LayerMerge {
                name,
                into_branch,
                keep_layer,
                dry_run,
            } => self.cmd_layer_merge(&caller, &name, into_branch, keep_layer, dry_run),
            BridgeRequest::LayerRepos => self.cmd_layer_repos(&caller),
            BridgeRequest::LayerRepoAdd { path, name } => {
                self.cmd_layer_repo_add(&caller, path, name)
            }
            BridgeRequest::LayerRepoRemove { name } => self.cmd_layer_repo_remove(&caller, &name),
            BridgeRequest::RoutineList => self.cmd_routine_list(&caller),
            BridgeRequest::RoutineShow { name, id_prefix } => {
                self.cmd_routine_show(&caller, &name, id_prefix)
            }
            BridgeRequest::RoutineCreate {
                name,
                command,
                schedule,
                target,
                pre_run,
                max_count,
                until_date,
                skip_if_busy,
                notify,
                enabled,
            } => self.cmd_routine_create(
                &caller,
                name,
                command,
                schedule,
                target,
                pre_run,
                max_count,
                until_date,
                skip_if_busy,
                notify,
                enabled,
            ),
            BridgeRequest::RoutineEdit {
                name,
                id_prefix,
                new_name,
                command,
                schedule,
                target,
                pre_run,
                max_count,
                until_date,
                skip_if_busy,
                notify,
                enabled,
            } => self.cmd_routine_edit(
                &caller,
                &name,
                id_prefix,
                new_name,
                command,
                schedule,
                target,
                pre_run,
                max_count,
                until_date,
                skip_if_busy,
                notify,
                enabled,
            ),
            BridgeRequest::RoutineSetEnabled {
                name,
                id_prefix,
                enabled,
            } => self.cmd_routine_set_enabled(&caller, &name, id_prefix, enabled),
            BridgeRequest::RoutineRun { name, id_prefix } => {
                self.cmd_routine_run(&caller, &name, id_prefix)
            }
            BridgeRequest::RoutineDelete { name, id_prefix } => {
                self.cmd_routine_delete(&caller, &name, id_prefix)
            }
            BridgeRequest::BackupCreate { workspace, out } => {
                self.cmd_backup_create(&caller, workspace, out)
            }
            BridgeRequest::BackupList => self.cmd_backup_list(&caller),
            BridgeRequest::PortalCreateBrowser {
                url,
                name,
                size,
                layer,
                canvas,
                connect,
            } => self.cmd_portal_create_browser(&caller, url, name, size, layer, canvas, connect),
            BridgeRequest::PortalCreateSimulator {
                device_id,
                name,
                layer,
                canvas,
                connect,
            } => {
                self.cmd_portal_create_simulator(&caller, device_id, name, layer, canvas, connect)
            }
            BridgeRequest::PortalCreateApp {
                program,
                args,
                name,
                size,
                layer,
                canvas,
                connect,
            } => self.cmd_portal_create_app(&caller, program, args, name, size, layer, canvas, connect),
            BridgeRequest::PortalListAll => self.cmd_portal_list_all(&caller),
            BridgeRequest::PortalDevices => match self.driver().list_devices() {
                Ok(s) => BridgeResponse::success(s),
                Err(e) => BridgeResponse::fail("DeviceError", e.to_string()),
            },
            BridgeRequest::PortalApps { available } => self.cmd_portal_apps(&caller, available),
            BridgeRequest::PortalOp { verb, portal, args } => {
                self.cmd_portal_op(&caller, &verb, &portal, &args)
            }
        }
    }

    fn cmd_list(&self, caller: &CallerContext, show_all: bool) -> BridgeResponse {
        if show_all && !caller.orchestrator {
            return BridgeResponse::fail(
                "Forbidden",
                "Forbidden: this terminal is not an Orchestrator",
            );
        }
        let nav = self.state.read().unwrap();
        let Some(ws) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) else {
            return BridgeResponse::fail("NotFound", "workspace not found");
        };
        let Some(cv) = ws.canvases.iter().find(|c| c.id == caller.canvas_id) else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let Some(ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };

        let mut out = String::new();
        if let Some(ref host) = cv.remote_host {
            out.push_str(&format!(
                "Workspace on {host}: {}\n",
                cv.project_dir.display()
            ));
        }
        out.push_str(&format!(
            "You: {} [{}] on {}/{}{}\n",
            caller.node_title,
            caller.node_id,
            cv.name,
            ly.name,
            if caller.orchestrator {
                " (Orchestrator)"
            } else {
                ""
            }
        ));

        let is_connected = |other_id: &str| -> bool {
            show_all
                || caller.has_external_caller
                || ly.edges.iter().any(|e| {
                    (e.from_id == caller.node_id && e.to_id == other_id)
                        || (e.to_id == caller.node_id && e.from_id == other_id)
                })
        };

        let mut agents = Vec::new();
        let mut drafts = Vec::new();
        let mut notes = Vec::new();
        let mut portals = Vec::new();

        for n in &ly.nodes {
            if n.id == caller.node_id {
                continue;
            }
            match &n.kind {
                NodeKind::Terminal(t) => {
                    if !is_connected(&n.id) {
                        continue;
                    }
                    let role_str = t
                        .role
                        .as_ref()
                        .map(|r| format!(" · role: {r}"))
                        .unwrap_or_default();
                    if t.lifecycle == AgentLifecycle::Draft {
                        drafts.push(format!(
                            "  {} [{}] — {}{} (draft, not started)",
                            n.title,
                            n.id,
                            t.preset.label(),
                            role_str
                        ));
                    } else {
                        let st = match t.lifecycle {
                            AgentLifecycle::Sleeping => "asleep",
                            AgentLifecycle::SleepPending => "going to sleep",
                            AgentLifecycle::Exited => "exited",
                            AgentLifecycle::Running => match &t.turn_state {
                                TurnState::Working => "working",
                                TurnState::Waiting => "waiting",
                                TurnState::NeedsApproval(_) => "needs approval",
                                TurnState::Failed(_) => "failed",
                                _ => "idle",
                            },
                            AgentLifecycle::Draft => "draft",
                        };
                        agents.push(format!(
                            "  {} [{}] — {}{} ({st}){}",
                            n.title,
                            n.id,
                            t.preset.label(),
                            role_str,
                            if t.orchestrator { " [Orchestrator]" } else { "" }
                        ));
                    }
                }
                NodeKind::Note(nd) => {
                    let binder_connected = nd
                        .binder_id
                        .as_ref()
                        .map(|bid| is_connected(bid))
                        .unwrap_or(false);
                    if !is_connected(&n.id) && !binder_connected {
                        continue;
                    }
                    let mut flags = Vec::new();
                    if nd.locked || nd.has_flow() {
                        flags.push("locked: true, read-only".to_string());
                    }
                    if let Some(ref bid) = nd.binder_id {
                        if let Some(bn) = ly.nodes.iter().find(|x| x.id == *bid) {
                            flags.push(format!("in binder {}", bn.title));
                        }
                    }
                    let flag_str = if flags.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", flags.join(", "))
                    };
                    notes.push(format!("  {} [{}]{flag_str}", n.title, n.id));
                }
                NodeKind::Portal(bp) => {
                    if is_connected(&n.id) {
                        portals.push(format!(
                            "  {} [{}] — browser ({}, {}x{})",
                            n.title, n.id, bp.url, bp.viewport_w, bp.viewport_h
                        ));
                    }
                }
                NodeKind::HostedApp(ap) => {
                    if is_connected(&n.id) {
                        portals.push(format!(
                            "  {} [{}] (desktop app: {}, {})",
                            n.title,
                            n.id,
                            ap.program,
                            ap.state.display()
                        ));
                    }
                }
                NodeKind::Device(dp) => {
                    if is_connected(&n.id) {
                        portals.push(format!(
                            "  {} [{}] — device ({} [{}], {}x{})",
                            n.title, n.id, dp.model_name, dp.device_id, dp.screen_w, dp.screen_h
                        ));
                    }
                }
                _ => {}
            }
        }

        // Cross-canvas / cross-layer task peers in the same workspace
        let mut cross_peers = Vec::new();
        for other_cv in &ws.canvases {
            for other_ly in &other_cv.layers {
                if other_cv.id == cv.id && other_ly.name == ly.name {
                    continue;
                }
                for n in &other_ly.nodes {
                    if let NodeKind::Terminal(t) = &n.kind {
                        if caller.orchestrator
                            || t.recruited_by.as_deref() == Some(caller.node_id.as_str())
                        {
                            let selector = if other_cv.id == cv.id {
                                format!("{}@{}", n.title, other_ly.name)
                            } else {
                                format!("{}@{}", n.title, other_cv.name)
                            };
                            let canonical = format!(
                                "mao://{}/{}/{}/{}",
                                ws.name, other_cv.name, other_ly.name, n.id
                            );
                            cross_peers.push(format!(
                                "  {selector} ({canonical}) — {}",
                                t.preset.label()
                            ));
                        }
                    }
                }
            }
        }

        out.push_str("\nConnected agents:\n");
        if agents.is_empty() {
            out.push_str("  (none)\n");
        } else {
            out.push_str(&agents.join("\n"));
            out.push('\n');
        }

        if !drafts.is_empty() {
            out.push_str("\nDrafts (draft, not started):\n");
            out.push_str(&drafts.join("\n"));
            out.push('\n');
        }

        if !cross_peers.is_empty() {
            out.push_str("\nCross-canvas agents:\n");
            out.push_str(&cross_peers.join("\n"));
            out.push('\n');
        }

        out.push_str("\nConnected notes:\n");
        if notes.is_empty() {
            out.push_str("  (none)\n");
        } else {
            out.push_str(&notes.join("\n"));
            out.push('\n');
        }

        out.push_str("\nPortals on this canvas:\n");
        if portals.is_empty() {
            out.push_str("  (none)");
        } else {
            out.push_str(&portals.join("\n"));
        }

        BridgeResponse::success(out)
    }

    fn cmd_peers_json(&self, caller: &CallerContext) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let mut arr = Vec::new();
        if let Some(ws) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) {
            if let Some(cv) = ws.canvases.iter().find(|c| c.id == caller.canvas_id) {
                if let Some(ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) {
                    for n in &ly.nodes {
                        if n.id == caller.node_id {
                            continue;
                        }
                        if let NodeKind::Terminal(t) = &n.kind {
                            let wired = caller.has_external_caller
                                || ly.edges.iter().any(|e| {
                                    (e.from_id == caller.node_id && e.to_id == n.id)
                                        || (e.to_id == caller.node_id && e.from_id == n.id)
                                });
                            if wired && t.lifecycle != AgentLifecycle::Draft {
                                arr.push(serde_json::json!({
                                    "id": n.id,
                                    "name": n.title,
                                    "preset": t.preset.label(),
                                    "role": t.role,
                                    "orchestrator": t.orchestrator,
                                    "asleep": t.lifecycle == AgentLifecycle::Sleeping,
                                }));
                            }
                        }
                    }
                }
            }
        }
        BridgeResponse::success(serde_json::to_string_pretty(&arr).unwrap_or_default())
    }

    async fn cmd_send_or_ask(
        &self,
        caller: &CallerContext,
        recipient_sel: &str,
        prompt: &str,
        workstream_opt: Option<String>,
        wait_for_result: bool,
    ) -> BridgeResponse {
        let resolved = {
            let mut nav = self.state.write().unwrap();
            let task_id = nav.next_task_seq;
            nav.next_task_seq += 1;

            let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) else {
                return BridgeResponse::fail("NotFound", "workspace not found");
            };

            // Resolve selector: canonical `mao://ws/cv/ly/node`, `Name@Target`, or local `Name`
            let mut target_hit: Option<(String, String, String, String, AgentLifecycle, Option<String>)> =
                None;

            if let Some(rest) = recipient_sel.strip_prefix("mao://") {
                let parts: Vec<&str> = rest.split('/').collect();
                if parts.len() == 4 {
                    if let Some(cv) = ws
                        .canvases
                        .iter()
                        .find(|c| c.name.eq_ignore_ascii_case(parts[1]) || c.id == parts[1])
                    {
                        if let Some(ly) = cv
                            .layers
                            .iter()
                            .find(|l| l.name.eq_ignore_ascii_case(parts[2]))
                        {
                            if let Some(n) = ly.nodes.iter().find(|n| n.id == parts[3]) {
                                if let NodeKind::Terminal(t) = &n.kind {
                                    target_hit = Some((
                                        cv.id.clone(),
                                        ly.name.clone(),
                                        n.id.clone(),
                                        n.title.clone(),
                                        t.lifecycle,
                                        t.active_workstream.clone(),
                                    ));
                                }
                            }
                        }
                    }
                }
            } else if let Some((ag_name, loc_name)) = recipient_sel.split_once('@') {
                for cv in &ws.canvases {
                    for ly in &cv.layers {
                        if cv.name.eq_ignore_ascii_case(loc_name)
                            || ly.name.eq_ignore_ascii_case(loc_name)
                        {
                            for n in &ly.nodes {
                                if let NodeKind::Terminal(t) = &n.kind {
                                    if n.title.eq_ignore_ascii_case(ag_name) || n.id == ag_name {
                                        target_hit = Some((
                                            cv.id.clone(),
                                            ly.name.clone(),
                                            n.id.clone(),
                                            n.title.clone(),
                                            t.lifecycle,
                                            t.active_workstream.clone(),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            } else if let Some(cv) = ws.canvases.iter().find(|c| c.id == caller.canvas_id) {
                if let Some(ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) {
                    for n in &ly.nodes {
                        if let NodeKind::Terminal(t) = &n.kind {
                            if n.title.eq_ignore_ascii_case(recipient_sel) || n.id == recipient_sel {
                                let wired = caller.has_external_caller
                                    || ly.edges.iter().any(|e| {
                                        (e.from_id == caller.node_id && e.to_id == n.id)
                                            || (e.to_id == caller.node_id && e.from_id == n.id)
                                    });
                                if !wired {
                                    return BridgeResponse::fail(
                                        "Forbidden",
                                        format!(
                                            "`{}` is not connected to you on the canvas. Run `mao list` to see connected peers.",
                                            n.title
                                        ),
                                    );
                                }
                                target_hit = Some((
                                    cv.id.clone(),
                                    ly.name.clone(),
                                    n.id.clone(),
                                    n.title.clone(),
                                    t.lifecycle,
                                    t.active_workstream.clone(),
                                ));
                                break;
                            }
                        }
                    }
                }
            }

            let Some((t_cv_id, t_ly_name, t_id, t_title, t_life, _)) = target_hit else {
                return BridgeResponse::fail(
                    "NotFound",
                    format!(
                        "peer `{recipient_sel}` not found or not connected. Run `mao list` first."
                    ),
                );
            };

            if t_life == AgentLifecycle::Draft && t_cv_id == caller.canvas_id && !caller.orchestrator
            {
                return BridgeResponse::fail(
                    "Unstarted",
                    format!("`{t_title}` is an unstarted draft and takes no tasks yet."),
                );
            }

            let inherited_ws = workstream_opt.or_else(|| {
                ws.canvases
                    .iter()
                    .find(|c| c.id == caller.canvas_id)
                    .and_then(|c| c.layers.iter().find(|l| l.name == caller.layer_name))
                    .and_then(|l| l.nodes.iter().find(|n| n.id == caller.node_id))
                    .and_then(|n| match &n.kind {
                        NodeKind::Terminal(td) => td.active_workstream.clone(),
                        _ => None,
                    })
            });

            if let Some(ref wsid) = inherited_ws {
                if let Some(cv) = ws.canvases.iter().find(|c| c.id == caller.canvas_id) {
                    if !cv
                        .workstreams
                        .iter()
                        .any(|w| w.id.eq_ignore_ascii_case(wsid))
                    {
                        return BridgeResponse::fail(
                            "InvalidWorkstream",
                            format!(
                                "unknown workstream `{wsid}`; run `mao workstream list` to see yours"
                            ),
                        );
                    }
                }
            }

            if let Some(ref wsid) = inherited_ws {
                if let Some(cv) = ws.canvases.iter_mut().find(|c| c.id == caller.canvas_id) {
                    if let Some(w) = cv
                        .workstreams
                        .iter_mut()
                        .find(|w| w.id.eq_ignore_ascii_case(wsid))
                    {
                        w.task_ids.push(task_id);
                        w.status = WorkstreamStatus::WaitingOnAgent;
                        w.updated_at = chrono::Utc::now().timestamp();
                    }
                }
            }

            (
                task_id,
                t_cv_id,
                t_ly_name,
                t_id,
                t_title,
                t_life,
                inherited_ws,
            )
        };

        let (task_id, t_cv_id, t_ly_name, t_id, t_title, mut t_life, ws_id_label) = resolved;
        if t_life == AgentLifecycle::Draft && caller.orchestrator {
            if self
                .boot_terminal_node(&caller.ws_id, &t_cv_id, &t_ly_name, &t_id)
                .is_ok()
            {
                t_life = AgentLifecycle::Running;
            }
        }

        let sleeping = matches!(
            t_life,
            AgentLifecycle::Sleeping | AgentLifecycle::SleepPending
        );
        let now = chrono::Utc::now().timestamp();
        let rec = TaskRecord {
            id: task_id,
            canvas_id: t_cv_id,
            layer_name: t_ly_name,
            sender_id: caller.node_id.clone(),
            sender_name: caller.node_title.clone(),
            recipient_id: t_id.clone(),
            recipient_name: t_title.clone(),
            workstream_id: ws_id_label,
            prompt: prompt.to_string(),
            state: TaskState::Pending,
            waiting_for_wake: sleeping,
            progress: None,
            allowed_outcomes: Vec::new(),
            chosen_outcome: None,
            flow_name: None,
            flow_run_id: None,
            flow_stage: None,
            result: None,
            result_unread: true,
            pasted_to_pty: false,
            created_at: now,
            updated_at: now,
        };
        self.archive_task_sqlite(&rec);
        self.tasks.write().unwrap().insert(task_id, rec);

        if sleeping {
            self.persist();
            return BridgeResponse::success(format!(
                "Task {task_id} queued for `{t_title}` (held while agent is asleep; will deliver after wake)."
            ));
        }

        self.deliver_pending_tasks_for(&t_id);
        self.persist();

        if !wait_for_result {
            return BridgeResponse::success(format!("Task {task_id} queued for `{t_title}`."));
        }
        self.cmd_wait_task(task_id).await
    }

    async fn cmd_ask_batch(
        &self,
        caller: &CallerContext,
        targets: BTreeMap<String, String>,
        workstream: Option<String>,
    ) -> BridgeResponse {
        let mut task_ids: Vec<(String, std::result::Result<u64, String>)> = Vec::new();
        for (agent, prompt) in targets {
            let resp = self
                .cmd_send_or_ask(caller, &agent, &prompt, workstream.clone(), false)
                .await;
            if resp.ok {
                let tid = resp
                    .output
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                task_ids.push((agent, Ok(tid)));
            } else {
                task_ids.push((agent, Err(resp.output)));
            }
        }

        let mut results = Vec::new();
        for (name, item) in task_ids {
            match item {
                Ok(tid) if tid > 0 => {
                    let w = self.cmd_wait_task(tid).await;
                    if w.ok {
                        results.push(serde_json::json!({"name": name, "output": w.output}));
                    } else {
                        results.push(serde_json::json!({"name": name, "error": w.output}));
                    }
                }
                Ok(_) => results.push(serde_json::json!({"name": name, "error": "invalid task id"})),
                Err(e) => results.push(serde_json::json!({"name": name, "error": e})),
            }
        }
        BridgeResponse::success(serde_json::to_string_pretty(&results).unwrap_or_default())
    }

    async fn cmd_wait_task(&self, task_id: u64) -> BridgeResponse {
        loop {
            let notified = self.task_notify.notified();
            {
                let mut tasks = self.tasks.write().unwrap();
                let Some(t) = tasks.get_mut(&task_id) else {
                    return BridgeResponse::fail(
                        "NotFound",
                        format!("Task {task_id} does not exist in this session."),
                    );
                };
                if t.state == TaskState::Completed {
                    t.result_unread = false;
                    return BridgeResponse::success(t.result.clone().unwrap_or_default());
                }
                if t.state == TaskState::Failed {
                    t.result_unread = false;
                    return BridgeResponse::fail(
                        "TaskFailed",
                        format!(
                            "Task {task_id} failed: {}",
                            t.result.clone().unwrap_or_default()
                        ),
                    );
                }
            }
            notified.await;
        }
    }

    fn cmd_ask_raw(&self, caller: &CallerContext, recipient: &str, raw_input: &str) -> BridgeResponse {
        let target_id = {
            let nav = self.state.read().unwrap();
            let Some(ws) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) else {
                return BridgeResponse::fail("NotFound", "workspace not found");
            };
            let Some(cv) = ws.canvases.iter().find(|c| c.id == caller.canvas_id) else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            let Some(ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) else {
                return BridgeResponse::fail("NotFound", "layer not found");
            };
            let Some(n) = ly.nodes.iter().find(|n| {
                matches!(n.kind, NodeKind::Terminal(_))
                    && (n.title.eq_ignore_ascii_case(recipient) || n.id == recipient)
            }) else {
                return BridgeResponse::fail(
                    "NotFound",
                    format!("local-canvas agent `{recipient}` not found"),
                );
            };
            let wired = caller.has_external_caller
                || ly.edges.iter().any(|e| {
                    (e.from_id == caller.node_id && e.to_id == n.id)
                        || (e.to_id == caller.node_id && e.from_id == n.id)
                });
            if !wired {
                return BridgeResponse::fail("Forbidden", "agent is not connected to you");
            }
            n.id.clone()
        };

        let decoded = decode_raw_escapes(raw_input);
        match self.driver().write_raw(&target_id, &decoded) {
            Ok(()) => BridgeResponse::success("ok"),
            Err(e) => BridgeResponse::fail("IoError", e.to_string()),
        }
    }

    fn cmd_check_agent(&self, caller: &CallerContext, agent: &str) -> BridgeResponse {
        let target_id = {
            let nav = self.state.read().unwrap();
            let Some(ws) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) else {
                return BridgeResponse::fail("NotFound", "workspace not found");
            };
            let Some(cv) = ws.canvases.iter().find(|c| c.id == caller.canvas_id) else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            let Some(ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) else {
                return BridgeResponse::fail("NotFound", "layer not found");
            };
            let Some(n) = ly.nodes.iter().find(|n| {
                matches!(n.kind, NodeKind::Terminal(_))
                    && (n.title.eq_ignore_ascii_case(agent) || n.id == agent)
            }) else {
                return BridgeResponse::fail(
                    "NotFound",
                    format!("local-canvas agent `{agent}` not found"),
                );
            };
            let wired = caller.has_external_caller
                || ly.edges.iter().any(|e| {
                    (e.from_id == caller.node_id && e.to_id == n.id)
                        || (e.to_id == caller.node_id && e.from_id == n.id)
                });
            if !wired {
                return BridgeResponse::fail("Forbidden", "agent is not connected to you");
            }
            n.id.clone()
        };
        match self.driver().read_screen(&target_id) {
            Ok(screen) => BridgeResponse::success(screen),
            Err(e) => BridgeResponse::fail("IoError", e.to_string()),
        }
    }

    fn cmd_tasks_json(&self, caller: &CallerContext) -> BridgeResponse {
        let tasks = self.tasks.read().unwrap();
        let list: Vec<serde_json::Value> = tasks
            .values()
            .filter(|t| {
                (caller.has_external_caller || t.sender_id == caller.node_id)
                    && (matches!(t.state, TaskState::Pending | TaskState::Delivered)
                        || t.result_unread)
            })
            .map(|t| {
                serde_json::json!({
                    "delivery": {
                        "id": t.id,
                        "recipient": t.recipient_name,
                        "workstream": t.workstream_id,
                        "state": t.state,
                        "waiting_for_wake": t.waiting_for_wake,
                        "progress": t.progress,
                        "prompt": t.prompt,
                    },
                    "result": t.result,
                    "result_unread": t.result_unread,
                })
            })
            .collect();
        BridgeResponse::success(serde_json::to_string_pretty(&list).unwrap_or_default())
    }

    async fn cmd_next_task(
        &self,
        caller: &CallerContext,
        timeout_ms: Option<u64>,
    ) -> BridgeResponse {
        let try_pop = || -> Option<serde_json::Value> {
            let mut tasks = self.tasks.write().unwrap();
            for t in tasks.values_mut() {
                if t.recipient_id == caller.node_id
                    && t.state == TaskState::Pending
                    && !t.pasted_to_pty
                {
                    t.state = TaskState::Delivered;
                    t.pasted_to_pty = true;
                    t.updated_at = chrono::Utc::now().timestamp();
                    return Some(serde_json::json!({
                        "id": t.id,
                        "from": t.sender_name,
                        "workstream": t.workstream_id,
                        "outcomes": t.allowed_outcomes,
                        "prompt": t.prompt,
                    }));
                }
            }
            None
        };

        if let Some(v) = try_pop() {
            return BridgeResponse::success(serde_json::to_string_pretty(&v).unwrap_or_default());
        }
        if let Some(ms) = timeout_ms {
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(ms),
                self.task_notify.notified(),
            )
            .await;
            if let Some(v) = try_pop() {
                return BridgeResponse::success(
                    serde_json::to_string_pretty(&v).unwrap_or_default(),
                );
            }
        }
        BridgeResponse::success("null")
    }

    fn cmd_complete_task(
        &self,
        caller: &CallerContext,
        task_id: u64,
        summary: String,
        outcome: Option<String>,
        failed: bool,
    ) -> BridgeResponse {
        let (completed_task, flow_info) = {
            let mut tasks = self.tasks.write().unwrap();
            let Some(t) = tasks.get_mut(&task_id) else {
                return BridgeResponse::fail(
                    "NotFound",
                    format!("Task {task_id} does not exist or belongs to a previous session."),
                );
            };
            if !caller.has_external_caller && t.recipient_id != caller.node_id {
                return BridgeResponse::fail(
                    "Forbidden",
                    format!("Task {task_id} was not assigned to `{}`.", caller.node_title),
                );
            }
            if matches!(t.state, TaskState::Completed | TaskState::Failed) {
                return BridgeResponse::fail(
                    "AlreadyClosed",
                    format!("Task {task_id} is already closed."),
                );
            }
            if !failed && !t.allowed_outcomes.is_empty() {
                let Some(ref oc) = outcome else {
                    return BridgeResponse::fail(
                        "MissingOutcome",
                        format!(
                            "Task {task_id} is a flow stage; pass `--outcome <choice>` with one of: {}",
                            t.allowed_outcomes.join(" | ")
                        ),
                    );
                };
                if !t
                    .allowed_outcomes
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(oc))
                {
                    return BridgeResponse::fail(
                        "InvalidOutcome",
                        format!(
                            "Outcome `{oc}` is not one of: {}",
                            t.allowed_outcomes.join(" | ")
                        ),
                    );
                }
                t.chosen_outcome = Some(oc.clone());
            }

            t.state = if failed {
                TaskState::Failed
            } else {
                TaskState::Completed
            };
            t.result = Some(summary.clone());
            t.result_unread = true;
            t.updated_at = chrono::Utc::now().timestamp();

            let f_info = match (&t.flow_name, &t.flow_run_id, &t.flow_stage) {
                (Some(fnm), Some(rid), Some(stg)) => Some((
                    t.canvas_id.clone(),
                    t.layer_name.clone(),
                    fnm.clone(),
                    rid.clone(),
                    stg.clone(),
                )),
                _ => None,
            };
            (t.clone(), f_info)
        };

        self.archive_task_sqlite(&completed_task);
        self.task_notify.notify_waiters();

        // Paste result frame to sender terminal if sender is a terminal
        if completed_task.sender_id.starts_with("terminal-") {
            let result_frame = format_task_result_frame(&completed_task);
            let _ = self
                .driver()
                .paste_frame(&completed_task.sender_id, &result_frame);
        }

        // Advance flow if this task belonged to an active flow run
        if let Some((cv_id, ly_name, flow_name, run_id, stage_name)) = flow_info {
            let flow_ctx = {
                let nav = self.state.read().unwrap();
                nav.workspaces
                    .iter()
                    .flat_map(|w| &w.canvases)
                    .find(|c| c.id == cv_id)
                    .and_then(|cv| {
                        let proj = cv
                            .layers
                            .iter()
                            .find(|l| l.name == ly_name)
                            .map(|l| l.worktree_path.clone())?;
                        let run = cv
                            .flow_runs
                            .get(&flow_name)?
                            .iter()
                            .find(|r| r.run_id == run_id)?;
                        if run.state != FlowRunState::Running {
                            return None;
                        }
                        let rep = parse_and_check_flow_markdown(&run.snapshot_markdown, &flow_name);
                        let fl = rep.flow?;
                        let st = fl.stages.iter().find(|s| s.name == stage_name)?.clone();
                        Some((st, fl.on_error, proj))
                    })
            };

            if let Some((stage_def, on_err, proj_dir)) = flow_ctx {
                self.record_flow_visit(
                    &cv_id,
                    &flow_name,
                    &run_id,
                    &stage_name,
                    &completed_task.recipient_name,
                    completed_task.chosen_outcome.clone(),
                    &summary,
                    failed,
                );
                if failed {
                    if let Some(err_stage) = on_err {
                        let _ = self.advance_flow_to_stage(
                            &cv_id,
                            &ly_name,
                            &flow_name,
                            &run_id,
                            &err_stage,
                            &proj_dir,
                        );
                    } else {
                        self.finish_flow_run(
                            &cv_id,
                            &flow_name,
                            &run_id,
                            &stage_name,
                            FlowRunState::Failed,
                            Some(summary),
                        );
                    }
                } else {
                    let _ = self.route_flow_after_outcome(
                        &cv_id,
                        &ly_name,
                        &flow_name,
                        &run_id,
                        &stage_def,
                        completed_task.chosen_outcome.as_deref(),
                        on_err.as_deref(),
                        &proj_dir,
                    );
                }
            } else {
                return BridgeResponse::fail(
                    "FlowOver",
                    format!("Task {task_id} was a stage of a flow and is over."),
                );
            }
        }

        // Deliver next queued task if agent is ready
        self.deliver_pending_tasks_for(&caller.node_id);
        self.persist();
        BridgeResponse::success(format!("Completed task {task_id}."))
    }

    fn cmd_task_progress(
        &self,
        caller: &CallerContext,
        task_id: u64,
        done: u32,
        total: u32,
        title: Option<String>,
        now: Option<String>,
    ) -> BridgeResponse {
        let mut tasks = self.tasks.write().unwrap();
        let Some(t) = tasks.get_mut(&task_id) else {
            return BridgeResponse::fail("NotFound", format!("Task {task_id} not found"));
        };
        if !caller.has_external_caller && t.recipient_id != caller.node_id {
            return BridgeResponse::fail("Forbidden", "not your task");
        }
        t.progress = Some(TaskProgress {
            done,
            total,
            title,
            now,
        });
        t.updated_at = chrono::Utc::now().timestamp();
        drop(tasks);
        self.mark_dirty();
        BridgeResponse::success(format!("Progress updated: {done}/{total}"))
    }

    fn cmd_agent_state(&self, caller: &CallerContext, state_str: &str) -> BridgeResponse {
        let new_turn = match state_str.trim().to_ascii_lowercase().as_str() {
            "working" => TurnState::Working,
            "waiting" => TurnState::Waiting,
            "done" => TurnState::Done,
            _ => {
                return BridgeResponse::fail(
                    "InvalidInput",
                    "expected `mao agent state working|waiting|done`",
                )
            }
        };
        let mut should_sleep_now = false;
        {
            let mut nav = self.state.write().unwrap();
            for ws in &mut nav.workspaces {
                for cv in &mut ws.canvases {
                    for ly in &mut cv.layers {
                        for n in &mut ly.nodes {
                            if n.id == caller.node_id {
                                if let NodeKind::Terminal(ref mut t) = n.kind {
                                    t.turn_state = new_turn.clone();
                                    if matches!(new_turn, TurnState::Done | TurnState::Waiting)
                                        && t.lifecycle == AgentLifecycle::SleepPending
                                    {
                                        t.lifecycle = AgentLifecycle::Sleeping;
                                        should_sleep_now = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if should_sleep_now {
            let _ = self.driver().stop_terminal(&caller.node_id);
        } else if matches!(new_turn, TurnState::Done | TurnState::Waiting) {
            self.deliver_pending_tasks_for(&caller.node_id);
        }
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_agent_event(
        &self,
        caller: &CallerContext,
        permission: bool,
        payload: Option<String>,
    ) -> BridgeResponse {
        let mut notify_orch: Option<String> = None;
        {
            let mut nav = self.state.write().unwrap();
            for ws in &mut nav.workspaces {
                for cv in &mut ws.canvases {
                    for ly in &mut cv.layers {
                        for n in &mut ly.nodes {
                            if n.id == caller.node_id {
                                if let NodeKind::Terminal(ref mut t) = n.kind {
                                    if permission {
                                        t.turn_state = TurnState::NeedsApproval(
                                            payload.clone().unwrap_or_default(),
                                        );
                                        notify_orch = t.recruited_by.clone();
                                    } else {
                                        t.turn_state = TurnState::Done;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(orch_id) = notify_orch {
            let _ = self.driver().paste_frame(
                &orch_id,
                &format!("\n[mao] {} needs approval\n", caller.node_title),
            );
        } else {
            self.deliver_pending_tasks_for(&caller.node_id);
        }
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_chat_say(
        &self,
        caller: &CallerContext,
        text: Option<String>,
        file: Option<PathBuf>,
        attachments: Vec<PathBuf>,
        progress: bool,
        progress_kind: Option<ChatProgressKind>,
    ) -> BridgeResponse {
        if progress && (!attachments.is_empty() || file.is_some()) {
            return BridgeResponse::fail(
                "InvalidInput",
                "`--progress` cannot be combined with `--file` or `--attach`; send files on your final reply.",
            );
        }
        if attachments.len() > 8 {
            return BridgeResponse::fail("InvalidInput", "at most 8 `--attach` files per message");
        }

        let mut body_text = text.unwrap_or_default();
        let mut copied_attachments = Vec::new();

        if let Some(ref fp) = file {
            if !fp.exists() {
                return BridgeResponse::fail(
                    "NotFound",
                    format!("file `{}` does not exist", fp.display()),
                );
            }
            let ext = fp
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if ext == "heic" {
                return BridgeResponse::fail(
                    "UnsupportedFormat",
                    "HEIC is refused: convert it to PNG first.",
                );
            }
            if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
                match copy_to_attachments(fp, true) {
                    Ok(att) => copied_attachments.push(att),
                    Err(e) => return BridgeResponse::fail("IoError", e.to_string()),
                }
            } else {
                match std::fs::read_to_string(fp) {
                    Ok(s) => body_text = s,
                    Err(e) => return BridgeResponse::fail("IoError", e.to_string()),
                }
            }
        }

        for att_path in &attachments {
            let ext = att_path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let is_img = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp");
            match copy_to_attachments(att_path, is_img) {
                Ok(att) => copied_attachments.push(att),
                Err(e) => return BridgeResponse::fail("IoError", e.to_string()),
            }
        }

        let mut nav = self.state.write().unwrap();
        for ws in &mut nav.workspaces {
            if ws.id != caller.ws_id {
                continue;
            }
            for cv in &mut ws.canvases {
                if cv.id != caller.canvas_id {
                    continue;
                }
                for ly in &mut cv.layers {
                    if ly.name != caller.layer_name {
                        continue;
                    }
                    if let Some(node) = ly.nodes.iter_mut().find(|n| n.id == caller.node_id) {
                        if let NodeKind::Terminal(ref mut t) = node.kind {
                            if !t.chat_mode {
                                return BridgeResponse::fail(
                                    "NotInChatMode",
                                    "this terminal is not in MAO Chat",
                                );
                            }
                            let thread = t.active_thread;
                            let entries = t.threads.entry(thread).or_default();
                            let now = chrono::Utc::now().timestamp();

                            if progress {
                                t.turn_state = TurnState::Working;
                                let step = ChatTraceStep {
                                    kind: progress_kind.unwrap_or(ChatProgressKind::Plain),
                                    text: body_text,
                                    timestamp: now,
                                };
                                if let Some(last) = entries.last_mut() {
                                    if !last.from_user && last.turn_open {
                                        last.trace_steps.push(step);
                                        drop(nav);
                                        self.persist();
                                        return BridgeResponse::success("ok");
                                    }
                                }
                                entries.push(ChatMessageEntry {
                                    id: uuid::Uuid::new_v4().to_string(),
                                    from_user: false,
                                    text: String::new(),
                                    workstream_id: t.active_workstream.clone(),
                                    trace_steps: vec![step],
                                    attachments: Vec::new(),
                                    turn_open: true,
                                    timestamp: now,
                                });
                            } else {
                                // Final plain `say` closes the open turn
                                for e in entries.iter_mut() {
                                    e.turn_open = false;
                                }
                                if let Some(last) = entries.last_mut() {
                                    if !last.from_user && last.text.is_empty() {
                                        last.text = body_text;
                                        last.attachments = copied_attachments;
                                        last.turn_open = false;
                                        last.timestamp = now;
                                        t.turn_state = TurnState::Done;
                                        t.last_answered_thread = Some(thread);
                                        drop(nav);
                                        self.persist();
                                        return BridgeResponse::success("ok");
                                    }
                                }
                                entries.push(ChatMessageEntry {
                                    id: uuid::Uuid::new_v4().to_string(),
                                    from_user: false,
                                    text: body_text,
                                    workstream_id: t.active_workstream.clone(),
                                    trace_steps: Vec::new(),
                                    attachments: copied_attachments,
                                    turn_open: false,
                                    timestamp: now,
                                });
                                t.turn_state = TurnState::Done;
                                t.last_answered_thread = Some(thread);
                            }
                            drop(nav);
                            self.persist();
                            return BridgeResponse::success("ok");
                        }
                    }
                }
            }
        }
        BridgeResponse::fail("NotFound", "caller terminal not found")
    }

    #[allow(clippy::too_many_arguments)]
    fn cmd_chat_recall(
        &self,
        caller: &CallerContext,
        color: Option<String>,
        list_threads: bool,
        turns: Option<usize>,
        all: bool,
        last_span: Option<String>,
        _from_date: Option<String>,
        _to_date: Option<String>,
        as_json: bool,
    ) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let Some(node) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter().find(|l| l.name == caller.layer_name))
            .and_then(|l| l.nodes.iter().find(|n| n.id == caller.node_id))
        else {
            return BridgeResponse::fail("NotFound", "terminal not found");
        };
        let NodeKind::Terminal(ref t) = node.kind else {
            return BridgeResponse::fail("InvalidNode", "not a terminal");
        };

        if list_threads {
            let mut lines = Vec::new();
            for c in ThreadColor::ALL {
                let items = t.threads.get(&c).cloned().unwrap_or_default();
                let waiting = items.last().map(|m| m.from_user).unwrap_or(false);
                let mark = if c == t.active_thread { " *" } else { "" };
                lines.push(format!(
                    "{:<7} — {} message(s){}{mark}",
                    c.as_str(),
                    items.len(),
                    if waiting { ", user waiting" } else { "" }
                ));
            }
            return BridgeResponse::success(lines.join("\n"));
        }

        let target_color = match color {
            Some(ref name) => match ThreadColor::from_name(name) {
                Some(c) => c,
                None => {
                    return BridgeResponse::fail(
                        "InvalidColor",
                        format!("unknown thread colour `{name}` (expected red, orange, yellow, green, blue, purple or grey)"),
                    )
                }
            },
            None => t.active_thread,
        };

        let mut items = t.threads.get(&target_color).cloned().unwrap_or_default();
        if let Some(span) = last_span {
            let now = chrono::Utc::now().timestamp();
            let cutoff = match span.as_str() {
                "day" => now - 86400,
                "week" => now - 7 * 86400,
                "month" => now - 30 * 86400,
                _ => 0,
            };
            items.retain(|m| m.timestamp >= cutoff);
        } else if !all {
            let limit = turns.unwrap_or(10).min(200) * 2;
            if items.len() > limit {
                items = items[items.len() - limit..].to_vec();
            }
        }

        if as_json {
            return BridgeResponse::success(
                serde_json::to_string_pretty(&items).unwrap_or_default(),
            );
        }

        if items.is_empty() {
            return BridgeResponse::success(format!(
                "(thread `{}` is empty)",
                target_color.as_str()
            ));
        }

        let mut out = Vec::new();
        for m in items {
            let speaker = if m.from_user { "[user]" } else { "[you]" };
            let mut line = format!("{speaker} {}", m.text);
            for att in &m.attachments {
                if att.is_image {
                    line.push_str(&format!(" [image: {}]", att.name));
                } else {
                    line.push_str(&format!(" [file: {}]", att.name));
                }
            }
            out.push(line);
        }
        BridgeResponse::success(out.join("\n"))
    }

    fn cmd_ask_person(
        &self,
        caller: &CallerContext,
        question: String,
        workstream: Option<String>,
        options: Vec<String>,
        decision: bool,
        blocking: bool,
    ) -> BridgeResponse {
        let mut nav = self.state.write().unwrap();
        let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) else {
            return BridgeResponse::fail("NotFound", "workspace not found");
        };
        let Some(cv) = ws.canvases.iter_mut().find(|c| c.id == caller.canvas_id) else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let Some(ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };

        // Rule: sub-agent wired to an Orchestrator is refused!
        if !caller.orchestrator {
            let wired_to_orch = ly.edges.iter().any(|e| {
                let peer_id = if e.from_id == caller.node_id {
                    Some(&e.to_id)
                } else if e.to_id == caller.node_id {
                    Some(&e.from_id)
                } else {
                    None
                };
                peer_id
                    .and_then(|pid| ly.nodes.iter().find(|n| &n.id == pid))
                    .map(|n| match &n.kind {
                        NodeKind::Terminal(t) => t.orchestrator,
                        _ => false,
                    })
                    .unwrap_or(false)
            });
            if wired_to_orch {
                return BridgeResponse::fail(
                    "Forbidden",
                    "Only your Orchestrator asks the person. Report this with `mao result` or `mao notify`.",
                );
            }
        }

        let open_count = cv
            .pending_asks
            .iter()
            .filter(|a| a.state.is_open())
            .count();
        if open_count >= 20 {
            return BridgeResponse::fail(
                "LimitExceeded",
                "20 open pending asks: close one first (mao ask-person --list, then --resolve or --withdraw)",
            );
        }

        let ask_id = format!("P{}", cv.next_ask_seq);
        cv.next_ask_seq += 1;
        let now = chrono::Utc::now().timestamp();

        if let Some(ref wsid) = workstream {
            if let Some(w) = cv
                .workstreams
                .iter_mut()
                .find(|w| w.id.eq_ignore_ascii_case(wsid))
            {
                w.status = WorkstreamStatus::WaitingOnYou;
                w.updated_at = now;
            }
        }

        cv.pending_asks.push(PendingAsk {
            id: ask_id.clone(),
            agent_id: caller.node_id.clone(),
            agent_name: caller.node_title.clone(),
            workstream_id: workstream,
            question: question.clone(),
            options,
            is_decision: decision,
            is_blocking: blocking,
            state: PendingAskState::Open,
            created_at: now,
            updated_at: now,
        });
        drop(nav);
        self.driver().notify_desktop(
            &format!("{} asks you ({ask_id})", caller.node_title),
            &question,
        );
        self.persist();
        BridgeResponse::success(ask_id)
    }

    fn cmd_ask_person_list(&self, caller: &CallerContext, show_all: bool) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let mut lines = Vec::new();
        for a in &cv.pending_asks {
            if !caller.has_external_caller && a.agent_id != caller.node_id {
                continue;
            }
            if !show_all && !a.state.is_open() {
                continue;
            }
            let st = match &a.state {
                PendingAskState::Open => "open".to_string(),
                PendingAskState::Answered(s) => format!("answered: {s}"),
                PendingAskState::Resolved(_) => "resolved".to_string(),
                PendingAskState::Withdrawn(r) => format!("withdrawn: {r}"),
                PendingAskState::Dismissed(_) => "dismissed".to_string(),
            };
            lines.push(format!("{} [{}] — {}", a.id, st, a.question));
        }
        if lines.is_empty() {
            BridgeResponse::success("(no pending asks)")
        } else {
            BridgeResponse::success(lines.join("\n"))
        }
    }

    fn cmd_ask_person_close(
        &self,
        caller: &CallerContext,
        ask_id: &str,
        reason: Option<String>,
        withdraw: bool,
    ) -> BridgeResponse {
        let mut nav = self.state.write().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let Some(ask) = cv
            .pending_asks
            .iter_mut()
            .find(|p| p.id.eq_ignore_ascii_case(ask_id))
        else {
            return BridgeResponse::fail(
                "NotFound",
                "no such pending ask (mao ask-person --list shows them)",
            );
        };
        if !caller.has_external_caller && ask.agent_id != caller.node_id {
            return BridgeResponse::fail("Forbidden", "not your pending ask");
        }
        if !ask.state.is_open() {
            return BridgeResponse::fail("AlreadyClosed", "that pending ask is already closed");
        }
        ask.state = if withdraw {
            PendingAskState::Withdrawn(reason.unwrap_or_default())
        } else {
            PendingAskState::Resolved(reason)
        };
        ask.updated_at = chrono::Utc::now().timestamp();
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Closed {ask_id}."))
    }

    fn cmd_workstream_new(&self, caller: &CallerContext, title: &str) -> BridgeResponse {
        if title.trim().is_empty() {
            return BridgeResponse::fail(
                "InvalidInput",
                "a workstream needs a title: mao workstream new \"Title\"",
            );
        }
        let mut nav = self.state.write().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let live = cv
            .workstreams
            .iter()
            .filter(|w| w.status != WorkstreamStatus::Done)
            .count();
        if live >= 100 {
            return BridgeResponse::fail(
                "LimitExceeded",
                "100 live workstreams are open; mark finished ones done first",
            );
        }
        let id = format!("W{}", cv.next_workstream_seq);
        cv.next_workstream_seq += 1;
        let now = chrono::Utc::now().timestamp();
        cv.workstreams.push(Workstream {
            id: id.clone(),
            title: title.trim().to_string(),
            owner_agent_id: Some(caller.node_id.clone()),
            status: WorkstreamStatus::InProgress,
            summary: String::new(),
            done_note: None,
            task_ids: Vec::new(),
            decisions: Vec::new(),
            created_at: now,
            updated_at: now,
        });
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("{id} · {}", title.trim()))
    }

    fn cmd_workstream_list(&self, caller: &CallerContext, show_all: bool) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let mut lines = Vec::new();
        for w in &cv.workstreams {
            if !show_all && w.status == WorkstreamStatus::Done {
                continue;
            }
            let sum = if w.summary.is_empty() {
                String::new()
            } else {
                format!(" — {}", w.summary)
            };
            lines.push(format!(
                "{} · {} [{}]{sum}",
                w.id,
                w.title,
                w.status.display()
            ));
        }
        if lines.is_empty() {
            BridgeResponse::success("(no active workstreams)")
        } else {
            BridgeResponse::success(lines.join("\n"))
        }
    }

    fn cmd_workstream_show(&self, caller: &CallerContext, id: &str) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let tasks = self.tasks.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let Some(w) = cv
            .workstreams
            .iter()
            .find(|w| w.id.eq_ignore_ascii_case(id))
        else {
            return BridgeResponse::fail("NotFound", format!("workstream `{id}` not found"));
        };
        let mut out = format!("{} · {}\nStatus: {}\n", w.id, w.title, w.status.display());
        if !w.summary.is_empty() {
            out.push_str(&format!("Summary: {}\n", w.summary));
        }
        if let Some(ref dn) = w.done_note {
            out.push_str(&format!("Done note: {dn}\n"));
        }
        out.push_str("Linked tasks:\n");
        if w.task_ids.is_empty() {
            out.push_str("  (none)\n");
        } else {
            for tid in &w.task_ids {
                if let Some(t) = tasks.get(tid) {
                    let prog = t
                        .progress
                        .as_ref()
                        .map(|p| format!(" [{}/{}]", p.done, p.total))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "  Task {} -> {} ({:?}){prog}\n",
                        t.id, t.recipient_name, t.state
                    ));
                }
            }
        }
        out.push_str("Decisions answered:\n");
        if w.decisions.is_empty() {
            out.push_str("  (none)");
        } else {
            for d in &w.decisions {
                out.push_str(&format!(
                    "  {} `{}` => {}\n",
                    d.ask_id, d.question, d.answer
                ));
            }
        }
        BridgeResponse::success(out.trim_end().to_string())
    }

    fn cmd_workstream_status(
        &self,
        caller: &CallerContext,
        id: &str,
        summary: &str,
        blocked: bool,
    ) -> BridgeResponse {
        let mut nav = self.state.write().unwrap();
        let Some(w) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.workstreams.iter_mut().find(|w| w.id.eq_ignore_ascii_case(id)))
        else {
            return BridgeResponse::fail("NotFound", format!("workstream `{id}` not found"));
        };
        w.summary = summary.to_string();
        w.status = if blocked {
            WorkstreamStatus::Blocked
        } else {
            WorkstreamStatus::InProgress
        };
        w.updated_at = chrono::Utc::now().timestamp();
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_workstream_rename(
        &self,
        caller: &CallerContext,
        id: &str,
        title: &str,
    ) -> BridgeResponse {
        let mut nav = self.state.write().unwrap();
        let Some(w) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.workstreams.iter_mut().find(|w| w.id.eq_ignore_ascii_case(id)))
        else {
            return BridgeResponse::fail("NotFound", format!("workstream `{id}` not found"));
        };
        w.title = title.trim().to_string();
        w.updated_at = chrono::Utc::now().timestamp();
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_workstream_done(
        &self,
        caller: &CallerContext,
        id: &str,
        note: Option<String>,
    ) -> BridgeResponse {
        let mut nav = self.state.write().unwrap();
        let Some(w) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.workstreams.iter_mut().find(|w| w.id.eq_ignore_ascii_case(id)))
        else {
            return BridgeResponse::fail("NotFound", format!("workstream `{id}` not found"));
        };
        w.status = WorkstreamStatus::Done;
        w.done_note = note;
        w.updated_at = chrono::Utc::now().timestamp();
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_workstream_attach(
        &self,
        caller: &CallerContext,
        id: &str,
        task_ids: &[u64],
    ) -> BridgeResponse {
        let mut nav = self.state.write().unwrap();
        let Some(w) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.workstreams.iter_mut().find(|w| w.id.eq_ignore_ascii_case(id)))
        else {
            return BridgeResponse::fail("NotFound", format!("workstream `{id}` not found"));
        };
        let canonical = w.id.clone();
        for tid in task_ids {
            if !w.task_ids.contains(tid) {
                w.task_ids.push(*tid);
            }
        }
        drop(nav);
        let mut tasks = self.tasks.write().unwrap();
        for tid in task_ids {
            if let Some(t) = tasks.get_mut(tid) {
                t.workstream_id = Some(canonical.clone());
            }
        }
        drop(tasks);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_note_list_json(&self, caller: &CallerContext) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let mut list = Vec::new();
        if let Some(ly) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter().find(|l| l.name == caller.layer_name))
        {
            for n in &ly.nodes {
                if let NodeKind::Note(nd) = &n.kind {
                    let wired = caller.has_external_caller
                        || ly.edges.iter().any(|e| {
                            (e.from_id == caller.node_id && e.to_id == n.id)
                                || (e.to_id == caller.node_id && e.from_id == n.id)
                        })
                        || nd
                            .binder_id
                            .as_ref()
                            .map(|bid| {
                                ly.edges.iter().any(|e| {
                                    (e.from_id == caller.node_id && &e.to_id == bid)
                                        || (e.to_id == caller.node_id && &e.from_id == bid)
                                })
                            })
                            .unwrap_or(false);
                    if wired {
                        list.push(serde_json::json!({
                            "id": n.id,
                            "name": n.title,
                            "locked": nd.locked || nd.has_flow(),
                            "binder_id": nd.binder_id,
                        }));
                    }
                }
            }
        }
        BridgeResponse::success(serde_json::to_string_pretty(&list).unwrap_or_default())
    }

    fn cmd_note_read(
        &self,
        caller: &CallerContext,
        name: &str,
        start_line: Option<usize>,
        line_count: Option<usize>,
    ) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let Some(ly) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter().find(|l| l.name == caller.layer_name))
        else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };
        let Some(n) = ly.nodes.iter().find(|n| {
            matches!(n.kind, NodeKind::Note(_))
                && (n.title.eq_ignore_ascii_case(name) || n.id == name)
        }) else {
            return BridgeResponse::fail("NotFound", format!("note `{name}` not found"));
        };
        let NodeKind::Note(ref nd) = n.kind else {
            unreachable!()
        };
        let wired = caller.has_external_caller
            || ly.edges.iter().any(|e| {
                (e.from_id == caller.node_id && e.to_id == n.id)
                    || (e.to_id == caller.node_id && e.from_id == n.id)
            })
            || nd
                .binder_id
                .as_ref()
                .map(|bid| {
                    ly.edges.iter().any(|e| {
                        (e.from_id == caller.node_id && &e.to_id == bid)
                            || (e.to_id == caller.node_id && &e.from_id == bid)
                    })
                })
                .unwrap_or(false);
        if !wired {
            return BridgeResponse::fail("Forbidden", format!("note `{name}` is not connected to you"));
        }

        let all_lines: Vec<&str> = nd.content.lines().collect();
        let start = start_line.unwrap_or(1).max(1);
        let skip = start - 1;
        let take = line_count.unwrap_or(all_lines.len());
        let mut formatted = Vec::new();
        for (idx, line) in all_lines.into_iter().enumerate().skip(skip).take(take) {
            formatted.push(format!("{:>4} | {line}", idx + 1));
        }
        BridgeResponse::success(formatted.join("\n"))
    }

    fn cmd_note_mutate(
        &self,
        caller: &CallerContext,
        name: &str,
        op: NoteMutOp,
    ) -> BridgeResponse {
        let mut nav = self.state.write().unwrap();
        let Some(ly) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter_mut().find(|l| l.name == caller.layer_name))
        else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };
        let edges_snapshot = ly.edges.clone();
        let Some(n) = ly.nodes.iter_mut().find(|n| {
            matches!(n.kind, NodeKind::Note(_))
                && (n.title.eq_ignore_ascii_case(name) || n.id == name)
        }) else {
            return BridgeResponse::fail("NotFound", format!("note `{name}` not found"));
        };
        let nid = n.id.clone();
        let NodeKind::Note(ref mut nd) = n.kind else {
            unreachable!()
        };
        let wired = caller.has_external_caller
            || edges_snapshot.iter().any(|e| {
                (e.from_id == caller.node_id && e.to_id == nid)
                    || (e.to_id == caller.node_id && e.from_id == nid)
            })
            || nd
                .binder_id
                .as_ref()
                .map(|bid| {
                    edges_snapshot.iter().any(|e| {
                        (e.from_id == caller.node_id && &e.to_id == bid)
                            || (e.to_id == caller.node_id && &e.from_id == bid)
                    })
                })
                .unwrap_or(false);
        if !wired {
            return BridgeResponse::fail("Forbidden", format!("note `{name}` is not connected to you"));
        }
        if nd.has_flow() {
            return BridgeResponse::fail(
                "Forbidden",
                "this note holds a flow; only the person edits a flow's plan",
            );
        }
        if nd.locked {
            return BridgeResponse::fail("Forbidden", format!("note `{name}` is locked"));
        }

        let candidate = match op {
            NoteMutOp::Write(c) => c,
            NoteMutOp::Append(suffix) => {
                if nd.content.ends_with('\n') || nd.content.is_empty() {
                    format!("{}{suffix}", nd.content)
                } else {
                    format!("{}\n{suffix}", nd.content)
                }
            }
            NoteMutOp::Edit(old_t, new_t) => {
                let matches_count = nd.content.matches(&old_t).count();
                if matches_count == 0 {
                    return BridgeResponse::fail(
                        "NotFound",
                        "old text was not found in the note",
                    );
                }
                if matches_count > 1 {
                    return BridgeResponse::fail(
                        "Ambiguous",
                        "old text occurs several times; quote more surrounding text",
                    );
                }
                nd.content.replacen(&old_t, &new_t, 1)
            }
        };

        if NoteNodeData::contains_flow_block(&candidate) {
            return BridgeResponse::fail(
                "Forbidden",
                "an agent's write cannot put a flow into a note; only the person writes a flow's plan",
            );
        }

        nd.content = candidate;
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    #[allow(clippy::too_many_arguments)]
    fn cmd_note_create(
        &self,
        caller: &CallerContext,
        name: String,
        content: String,
        stack: Option<Option<String>>,
        layer_opt: Option<String>,
        canvas_opt: Option<String>,
        connect: Vec<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if NoteNodeData::contains_flow_block(&content) {
            return BridgeResponse::fail(
                "Forbidden",
                "an agent's write cannot put a flow into a note; only the person writes a flow's plan",
            );
        }

        let mut nav = self.state.write().unwrap();
        let node_seq = nav.next_node_seq;
        nav.next_node_seq += 1;
        let note_id = format!("note-{node_seq}");

        let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) else {
            return BridgeResponse::fail("NotFound", "workspace not found");
        };
        let target_cv_id = if let Some(ref c_sel) = canvas_opt {
            match ws
                .canvases
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(c_sel) || c.id == *c_sel)
            {
                Some(c) => c.id.clone(),
                None => return BridgeResponse::fail("NotFound", format!("canvas `{c_sel}` not found")),
            }
        } else {
            caller.canvas_id.clone()
        };

        let Some(cv) = ws.canvases.iter_mut().find(|c| c.id == target_cv_id) else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let target_ly_name = layer_opt.unwrap_or_else(|| {
            if target_cv_id == caller.canvas_id {
                caller.layer_name.clone()
            } else {
                "Main".to_string()
            }
        });
        let Some(ly) = cv
            .layers
            .iter_mut()
            .find(|l| l.name.eq_ignore_ascii_case(&target_ly_name))
        else {
            return BridgeResponse::fail("NotFound", format!("layer `{target_ly_name}` not found"));
        };

        let mut binder_id_assigned = None;
        if let Some(binder_opt) = stack {
            let binder_name = binder_opt.unwrap_or_else(|| "Notes".to_string());
            if let Some(existing_b) = ly.nodes.iter_mut().find(|n| {
                matches!(n.kind, NodeKind::Binder(_)) && n.title.eq_ignore_ascii_case(&binder_name)
            }) {
                if let NodeKind::Binder(ref mut bd) = existing_b.kind {
                    bd.note_ids.push(note_id.clone());
                    bd.active_note_id = Some(note_id.clone());
                }
                binder_id_assigned = Some(existing_b.id.clone());
            } else {
                let b_id = format!("binder-{node_seq}b");
                ly.nodes.push(CanvasNode {
                    id: b_id.clone(),
                    title: binder_name,
                    x: 420.0,
                    y: 420.0,
                    width: 440.0,
                    height: 320.0,
                    color_hex: "#4685fe".to_string(),
                    z_index: 20,
                    kind: NodeKind::Binder(BinderNodeData {
                        note_ids: vec![note_id.clone()],
                        active_note_id: Some(note_id.clone()),
                    }),
                });
                ly.edges.push(CanvasEdge {
                    id: format!("edge-{}", uuid::Uuid::new_v4()),
                    from_id: caller.node_id.clone(),
                    to_id: b_id.clone(),
                    cross_target: None,
                });
                binder_id_assigned = Some(b_id);
            }
        }

        let offset = (ly.nodes.len() as f32) * 32.0;
        ly.nodes.push(CanvasNode {
            id: note_id.clone(),
            title: name.clone(),
            x: 200.0 + (offset % 400.0),
            y: 480.0 + (offset % 200.0),
            width: 400.0,
            height: 280.0,
            color_hex: "#4685fe".to_string(),
            z_index: 20,
            kind: NodeKind::Note(NoteNodeData {
                content,
                locked: false,
                binder_id: binder_id_assigned,
            }),
        });

        if target_cv_id == caller.canvas_id && ly.name == caller.layer_name && !caller.has_external_caller {
            ly.edges.push(CanvasEdge {
                id: format!("edge-{}", uuid::Uuid::new_v4()),
                from_id: caller.node_id.clone(),
                to_id: note_id.clone(),
                cross_target: None,
            });
        }
        for peer_name in connect {
            if let Some(p) = ly
                .nodes
                .iter()
                .find(|n| n.title.eq_ignore_ascii_case(&peer_name) || n.id == peer_name)
            {
                ly.edges.push(CanvasEdge {
                    id: format!("edge-{}", uuid::Uuid::new_v4()),
                    from_id: p.id.clone(),
                    to_id: note_id.clone(),
                    cross_target: None,
                });
            }
        }

        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Created note `{name}` [{note_id}]."))
    }

    fn cmd_note_stack(
        &self,
        caller: &CallerContext,
        note_sel: &str,
        binder_opt: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let b_seq = nav.next_node_seq;
        nav.next_node_seq += 1;
        let Some(ly) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter_mut().find(|l| l.name == caller.layer_name))
        else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };

        let Some(note_idx) = ly.nodes.iter().position(|n| {
            matches!(n.kind, NodeKind::Note(_))
                && (n.title.eq_ignore_ascii_case(note_sel) || n.id == note_sel)
        }) else {
            return BridgeResponse::fail("NotFound", format!("note `{note_sel}` not found"));
        };
        let note_id = ly.nodes[note_idx].id.clone();

        let binder_name = binder_opt.unwrap_or_else(|| "Specs".to_string());
        let binder_id = if let Some(bn) = ly.nodes.iter_mut().find(|n| {
            matches!(n.kind, NodeKind::Binder(_)) && n.title.eq_ignore_ascii_case(&binder_name)
        }) {
            if let NodeKind::Binder(ref mut bd) = bn.kind {
                if !bd.note_ids.contains(&note_id) {
                    bd.note_ids.push(note_id.clone());
                }
                bd.active_note_id = Some(note_id.clone());
            }
            bn.id.clone()
        } else {
            let bid = format!("binder-{b_seq}");
            let nx = ly.nodes[note_idx].x;
            let ny = ly.nodes[note_idx].y;
            ly.nodes.push(CanvasNode {
                id: bid.clone(),
                title: binder_name.clone(),
                x: nx,
                y: ny,
                width: 440.0,
                height: 320.0,
                color_hex: "#4685fe".to_string(),
                z_index: 22,
                kind: NodeKind::Binder(BinderNodeData {
                    note_ids: vec![note_id.clone()],
                    active_note_id: Some(note_id.clone()),
                }),
            });
            bid
        };

        if let NodeKind::Note(ref mut nd) = ly.nodes[note_idx].kind {
            nd.binder_id = Some(binder_id);
        }
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Filed `{note_sel}` into binder `{binder_name}`."))
    }

    fn cmd_note_unstack(&self, caller: &CallerContext, note_sel: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(ly) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter_mut().find(|l| l.name == caller.layer_name))
        else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };

        let mut old_binder: Option<String> = None;
        for n in &mut ly.nodes {
            if matches!(n.kind, NodeKind::Note(_))
                && (n.title.eq_ignore_ascii_case(note_sel) || n.id == note_sel)
            {
                if let NodeKind::Note(ref mut nd) = n.kind {
                    old_binder = nd.binder_id.take();
                }
            }
        }
        let Some(bid) = old_binder else {
            return BridgeResponse::fail("InvalidState", "note is not in a binder");
        };
        let mut remove_empty_binder = false;
        for n in &mut ly.nodes {
            if n.id == bid {
                if let NodeKind::Binder(ref mut bd) = n.kind {
                    bd.note_ids.retain(|x| !x.eq_ignore_ascii_case(note_sel));
                    remove_empty_binder = bd.note_ids.is_empty();
                }
            }
        }
        if remove_empty_binder {
            ly.nodes.retain(|n| n.id != bid);
            ly.edges.retain(|e| e.from_id != bid && e.to_id != bid);
        }
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Unstacked `{note_sel}`."))
    }

    fn cmd_note_delete(&self, caller: &CallerContext, note_sel: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let Some(ly) = cv.layers.iter_mut().find(|l| l.name == caller.layer_name) else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };
        let Some(idx) = ly.nodes.iter().position(|n| {
            matches!(n.kind, NodeKind::Note(_))
                && (n.title.eq_ignore_ascii_case(note_sel) || n.id == note_sel)
        }) else {
            return BridgeResponse::fail("NotFound", format!("note `{note_sel}` not found"));
        };
        if let NodeKind::Note(ref nd) = ly.nodes[idx].kind {
            if nd.has_flow() {
                return BridgeResponse::fail(
                    "Forbidden",
                    "this note holds a flow; only the person edits or deletes a flow's plan",
                );
            }
            if nd.locked {
                return BridgeResponse::fail("Forbidden", "note is locked");
            }
            cv.trashed_notes.push(TrashedNote {
                node_id: ly.nodes[idx].id.clone(),
                title: ly.nodes[idx].title.clone(),
                content: nd.content.clone(),
                deleted_at: chrono::Utc::now().timestamp(),
            });
        }
        let removed_id = ly.nodes.remove(idx).id;
        ly.edges
            .retain(|e| e.from_id != removed_id && e.to_id != removed_id);
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Moved note `{note_sel}` to trash (kept 7 days)."))
    }

    #[allow(clippy::too_many_arguments)]
    fn cmd_recruit(
        &self,
        caller: &CallerContext,
        name: Option<String>,
        preset_opt: Option<String>,
        role: Option<String>,
        replace: Option<String>,
        layer_opt: Option<String>,
        canvas_opt: Option<String>,
        dir_opt: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        connect: Vec<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if replace.is_some() && (layer_opt.is_some() || canvas_opt.is_some() || dir_opt.is_some()) {
            return BridgeResponse::fail(
                "InvalidInput",
                "`--replace` cannot be combined with `--layer`, `--canvas` or `--dir`",
            );
        }

        let resolved_preset = match preset_opt {
            Some(ref p) => match AgentPreset::from_label(p) {
                Some(ap) => ap,
                None => {
                    return BridgeResponse::fail(
                        "InvalidPreset",
                        format!(
                            "unknown preset `{p}`; valid presets: {}",
                            AgentPreset::BUILTIN_LABELS.join(", ")
                        ),
                    )
                }
            },
            None => AgentPreset::Shell,
        };

        // Check unapproved pack commands
        if let AgentPreset::PackAgent(ref pack_agent_id) = resolved_preset {
            let nav = self.state.read().unwrap();
            if let Some((pub_name, _)) = pack_agent_id.split_once('/') {
                if nav
                    .installed_packs
                    .iter()
                    .any(|p| p.id.starts_with(pub_name) && !p.commands_approved)
                {
                    return BridgeResponse::fail(
                        "UnapprovedCommand",
                        format!("pack agent `{pack_agent_id}` carries an unapproved command; ask the person to approve it"),
                    );
                }
            }
        }

        if let Some(old_name) = replace {
            let (ws_id, cv_id, ly_name, target_id) = {
                let mut nav = self.state.write().unwrap();
                let Some(ly) = nav
                    .workspaces
                    .iter_mut()
                    .find(|w| w.id == caller.ws_id)
                    .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
                    .and_then(|c| c.layers.iter_mut().find(|l| l.name == caller.layer_name))
                else {
                    return BridgeResponse::fail("NotFound", "layer not found");
                };
                let Some(n) = ly.nodes.iter_mut().find(|n| {
                    matches!(n.kind, NodeKind::Terminal(_))
                        && (n.title.eq_ignore_ascii_case(&old_name) || n.id == old_name)
                }) else {
                    return BridgeResponse::fail(
                        "NotFound",
                        format!("teammate `{old_name}` not found"),
                    );
                };
                if let Some(new_title) = name {
                    n.title = new_title;
                }
                n.color_hex = resolved_preset.accent_hex().to_string();
                if let NodeKind::Terminal(ref mut t) = n.kind {
                    t.preset = resolved_preset.clone();
                    if role.is_some() {
                        t.role = role;
                    }
                    t.model = model;
                    t.effort = effort;
                }
                (
                    caller.ws_id.clone(),
                    caller.canvas_id.clone(),
                    caller.layer_name.clone(),
                    n.id.clone(),
                )
            };
            let _ = self.driver().stop_terminal(&target_id);
            let _ = self.boot_terminal_node(&ws_id, &cv_id, &ly_name, &target_id);
            return BridgeResponse::success(format!(
                "Replaced `{old_name}` with {} [{target_id}].",
                resolved_preset.label()
            ));
        }

        let Some(recruit_name) = name.filter(|s| !s.trim().is_empty()) else {
            return BridgeResponse::fail("InvalidInput", "recruit requires a name");
        };

        let (ws_id, cv_id, ly_name, new_id) = {
            let mut nav = self.state.write().unwrap();
            let seq = nav.next_node_seq;
            nav.next_node_seq += 1;
            let new_id = format!("terminal-{seq}");

            let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) else {
                return BridgeResponse::fail("NotFound", "workspace not found");
            };
            let target_cv_id = if let Some(ref c_sel) = canvas_opt {
                let clean = c_sel.split('@').next().unwrap_or(c_sel);
                match ws
                    .canvases
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(clean) || c.id == clean)
                {
                    Some(c) => c.id.clone(),
                    None => {
                        let valid: Vec<_> = ws.canvases.iter().map(|c| c.name.clone()).collect();
                        return BridgeResponse::fail(
                            "NotFound",
                            format!(
                                "canvas `{c_sel}` not found in your workspace; valid canvases: {}",
                                valid.join(", ")
                            ),
                        );
                    }
                }
            } else {
                caller.canvas_id.clone()
            };

            let Some(cv) = ws.canvases.iter_mut().find(|c| c.id == target_cv_id) else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            let target_ly_name = layer_opt.unwrap_or_else(|| {
                if target_cv_id == caller.canvas_id {
                    caller.layer_name.clone()
                } else {
                    "Main".to_string()
                }
            });
            let Some(ly) = cv
                .layers
                .iter_mut()
                .find(|l| l.name.eq_ignore_ascii_case(&target_ly_name))
            else {
                return BridgeResponse::fail(
                    "NotFound",
                    format!("layer `{target_ly_name}` not found"),
                );
            };
            if ly.lifecycle != LayerLifecycle::Available {
                return BridgeResponse::fail(
                    "UnavailableLayer",
                    format!(
                        "layer `{}` is {}; restore it before recruiting there",
                        ly.name,
                        ly.lifecycle.as_str()
                    ),
                );
            }

            let start_cwd = if let Some(ref sub) = dir_opt {
                let p = PathBuf::from(sub);
                let joined = if p.is_absolute() {
                    p
                } else {
                    ly.worktree_path.join(p)
                };
                if !joined.starts_with(&ly.worktree_path) {
                    return BridgeResponse::fail(
                        "Forbidden",
                        "`--dir` must stay inside the canvas/layer project root",
                    );
                }
                joined
            } else {
                ly.worktree_path.clone()
            };

            let mut threads = BTreeMap::new();
            for c in ThreadColor::ALL {
                threads.insert(c, Vec::new());
            }

            let count = ly.nodes.len() as f32;
            let color = resolved_preset.accent_hex().to_string();
            ly.nodes.push(CanvasNode {
                id: new_id.clone(),
                title: recruit_name.clone(),
                x: 680.0 + ((count % 3.0) * 120.0),
                y: 90.0 + ((count % 4.0) * 90.0),
                width: 540.0,
                height: 380.0,
                color_hex: color,
                z_index: 25,
                kind: NodeKind::Terminal(TerminalNodeData {
                    preset: resolved_preset.clone(),
                    role,
                    model,
                    effort,
                    account_label: None,
                    cwd: start_cwd,
                    orchestrator: false, // Recruits are NEVER Orchestrators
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
                    recruited_by: Some(caller.node_id.clone()),
                    peer_token: uuid::Uuid::new_v4().to_string(),
                    provider_session_id: None,
                    active_workstream: None,
                }),
            });

            if target_cv_id == caller.canvas_id
                && ly.name == caller.layer_name
                && !caller.has_external_caller
            {
                ly.edges.push(CanvasEdge {
                    id: format!("edge-{}", uuid::Uuid::new_v4()),
                    from_id: caller.node_id.clone(),
                    to_id: new_id.clone(),
                    cross_target: None,
                });
            }
            for peer in connect {
                if let Some(pnode) = ly
                    .nodes
                    .iter()
                    .find(|n| n.title.eq_ignore_ascii_case(&peer) || n.id == peer)
                {
                    ly.edges.push(CanvasEdge {
                        id: format!("edge-{}", uuid::Uuid::new_v4()),
                        from_id: pnode.id.clone(),
                        to_id: new_id.clone(),
                        cross_target: None,
                    });
                }
            }

            (ws.id.clone(), cv.id.clone(), ly.name.clone(), new_id)
        };

        let _ = self.boot_terminal_node(&ws_id, &cv_id, &ly_name, &new_id);
        self.persist();
        BridgeResponse::success(format!(
            "Recruited `{recruit_name}` [{}] ({}) on {ly_name}.",
            new_id,
            resolved_preset.label()
        ))
    }

    fn cmd_dismiss(&self, caller: &CallerContext, name: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let target_id = {
            let mut nav = self.state.write().unwrap();
            let Some(ly) = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
                .and_then(|c| c.layers.iter_mut().find(|l| l.name == caller.layer_name))
            else {
                return BridgeResponse::fail("NotFound", "layer not found");
            };
            let Some(idx) = ly.nodes.iter().position(|n| {
                matches!(n.kind, NodeKind::Terminal(_))
                    && (n.title.eq_ignore_ascii_case(name) || n.id == name)
            }) else {
                return BridgeResponse::fail("NotFound", format!("recruit `{name}` not found"));
            };
            if ly.nodes[idx].id == caller.node_id {
                return BridgeResponse::fail("Forbidden", "You cannot dismiss yourself.");
            }
            if let NodeKind::Terminal(ref t) = ly.nodes[idx].kind {
                if t.orchestrator && !caller.has_external_caller {
                    return BridgeResponse::fail(
                        "Forbidden",
                        format!("`{name}` is an Orchestrator; only the person dismisses one"),
                    );
                }
            }
            let removed = ly.nodes.remove(idx);
            ly.edges
                .retain(|e| e.from_id != removed.id && e.to_id != removed.id);
            removed.id
        };
        let _ = self.driver().stop_terminal(&target_id);
        self.persist();
        BridgeResponse::success(format!("Dismissed `{name}` [{target_id}]."))
    }

    fn cmd_start_draft(&self, caller: &CallerContext, name: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let hit = {
            let nav = self.state.read().unwrap();
            let mut found = None;
            if let Some(ws) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) {
                if let Some(cv) = ws.canvases.iter().find(|c| c.id == caller.canvas_id) {
                    for ly in &cv.layers {
                        for n in &ly.nodes {
                            if matches!(n.kind, NodeKind::Terminal(_))
                                && (n.title.eq_ignore_ascii_case(name) || n.id == name)
                            {
                                found = Some((
                                    ws.id.clone(),
                                    cv.id.clone(),
                                    ly.name.clone(),
                                    n.id.clone(),
                                ));
                            }
                        }
                    }
                }
            }
            found
        };
        let Some((ws_id, cv_id, ly_name, nid)) = hit else {
            return BridgeResponse::fail("NotFound", format!("draft `{name}` not found"));
        };
        match self.boot_terminal_node(&ws_id, &cv_id, &ly_name, &nid) {
            Ok(()) => BridgeResponse::success(format!("Started `{name}` [{nid}].")),
            Err(e) => BridgeResponse::fail("StartFailed", e.to_string()),
        }
    }

    fn cmd_sleep_or_wake(
        &self,
        caller: &CallerContext,
        agent: Option<String>,
        canvas_opt: Option<Option<String>>,
        sleep: bool,
        now_immediate: bool,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if let Some(cv_sel_opt) = canvas_opt {
            let target_cv_id = if let Some(sel) = cv_sel_opt {
                let nav = self.state.read().unwrap();
                let Some(ws) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) else {
                    return BridgeResponse::fail("NotFound", "workspace not found");
                };
                match ws
                    .canvases
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&sel) || c.id == sel)
                {
                    Some(c) => c.id.clone(),
                    None => return BridgeResponse::fail("NotFound", format!("canvas `{sel}` not found")),
                }
            } else {
                caller.canvas_id.clone()
            };
            match self.set_canvas_agents_sleep(
                &target_cv_id,
                sleep,
                now_immediate,
                Some(&caller.node_id),
            ) {
                Ok(msg) => return BridgeResponse::success(msg),
                Err(e) => return BridgeResponse::fail("OperationFailed", e.to_string()),
            }
        }

        let Some(ag_name) = agent else {
            return BridgeResponse::fail(
                "InvalidInput",
                "Usage: mao sleep <agent> [--now] | mao sleep --canvas [<canvas>] [--now]",
            );
        };

        let mut boot_target = None;
        let mut stop_target = None;
        {
            let mut nav = self.state.write().unwrap();

            let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) else {
                return BridgeResponse::fail("NotFound", "workspace not found");
            };
            for cv in &mut ws.canvases {
                if cv.id != caller.canvas_id && !ag_name.contains('@') {
                    continue;
                }
                let pure_name = ag_name.split('@').next().unwrap_or(&ag_name);
                for ly in &mut cv.layers {
                    for n in &mut ly.nodes {
                        if let NodeKind::Terminal(ref mut t) = n.kind {
                            if n.title.eq_ignore_ascii_case(pure_name) || n.id == pure_name {
                                if sleep {
                                    if !now_immediate && matches!(t.turn_state, TurnState::Working) {
                                        t.lifecycle = AgentLifecycle::SleepPending;
                                        drop(nav);
                                        self.persist();
                                        return BridgeResponse::success(format!(
                                            "`{ag_name}` will sleep as soon as its current turn closes."
                                        ));
                                    }
                                    t.lifecycle = AgentLifecycle::Sleeping;
                                    stop_target = Some(n.id.clone());
                                } else {
                                    boot_target = Some((
                                        ws.id.clone(),
                                        cv.id.clone(),
                                        ly.name.clone(),
                                        n.id.clone(),
                                    ));
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }
        if let Some(nid) = stop_target {
            let _ = self.driver().stop_terminal(&nid);
            self.persist();
            return BridgeResponse::success(format!("Put `{ag_name}` to sleep."));
        }
        if let Some((ws_id, cv_id, ly_name, nid)) = boot_target {
            let _ = self.boot_terminal_node(&ws_id, &cv_id, &ly_name, &nid);
            return BridgeResponse::success(format!("Woke `{ag_name}`."));
        }
        BridgeResponse::fail("NotFound", format!("agent `{ag_name}` not found"))
    }

    fn cmd_connect(
        &self,
        caller: &CallerContext,
        from_sel: &str,
        to_sel: &str,
        layer_opt: Option<String>,
        canvas_opt: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) else {
            return BridgeResponse::fail("NotFound", "workspace not found");
        };
        let cv_id = if let Some(ref c_sel) = canvas_opt {
            match ws
                .canvases
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(c_sel) || c.id == *c_sel)
            {
                Some(c) => c.id.clone(),
                None => return BridgeResponse::fail("NotFound", format!("canvas `{c_sel}` not found")),
            }
        } else {
            caller.canvas_id.clone()
        };
        let Some(cv) = ws.canvases.iter_mut().find(|c| c.id == cv_id) else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let ly_name = layer_opt.unwrap_or_else(|| caller.layer_name.clone());
        let Some(ly) = cv
            .layers
            .iter_mut()
            .find(|l| l.name.eq_ignore_ascii_case(&ly_name))
        else {
            return BridgeResponse::fail("NotFound", format!("layer `{ly_name}` not found"));
        };

        let find_node = |sel: &str| -> Option<(String, &'static str)> {
            for n in &ly.nodes {
                if n.title.eq_ignore_ascii_case(sel) || n.id == sel {
                    return Some((n.id.clone(), n.kind.category()));
                }
                if let NodeKind::Note(ref nd) = n.kind {
                    if nd.has_flow() {
                        let rep = parse_and_check_flow_markdown(&nd.content, &n.title);
                        if rep
                            .flow
                            .as_ref()
                            .map(|f| f.name.eq_ignore_ascii_case(sel))
                            .unwrap_or(false)
                        {
                            return Some((n.id.clone(), "note"));
                        }
                    }
                }
            }
            None
        };

        let Some((id_a, cat_a)) = find_node(from_sel) else {
            return BridgeResponse::fail("NotFound", format!("endpoint `{from_sel}` not found"));
        };
        let Some((id_b, cat_b)) = find_node(to_sel) else {
            return BridgeResponse::fail("NotFound", format!("endpoint `{to_sel}` not found"));
        };

        // Enforce MAO canvas wiring rules: agent<->agent, agent<->note, agent<->portal.
        // Note<->note and portal<->portal are refused!
        if cat_a != "agent" && cat_b != "agent" {
            return BridgeResponse::fail(
                "InvalidConnection",
                format!("cannot wire {cat_a} to {cat_b}: at least one endpoint must be an agent terminal"),
            );
        }

        let already = ly.edges.iter().any(|e| {
            (e.from_id == id_a && e.to_id == id_b) || (e.from_id == id_b && e.to_id == id_a)
        });
        if !already {
            ly.edges.push(CanvasEdge {
                id: format!("edge-{}", uuid::Uuid::new_v4()),
                from_id: id_a,
                to_id: id_b,
                cross_target: None,
            });
        }
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Connected `{from_sel}` <-> `{to_sel}`."))
    }

    fn cmd_preset_list(&self) -> BridgeResponse {
        let mut lines: Vec<String> = AgentPreset::BUILTIN_LABELS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let nav = self.state.read().unwrap();
        for p in &nav.installed_packs {
            let agents_dir = p.local_path.join("agents");
            if let Ok(rd) = std::fs::read_dir(agents_dir) {
                for e in rd.flatten() {
                    let fname = e.file_name().to_string_lossy().to_string();
                    if let Some(stem) = fname.strip_suffix(".toml") {
                        let pub_name = p.id.split('/').next().unwrap_or(&p.id);
                        lines.push(format!("{pub_name}/{stem}"));
                    }
                }
            }
        }
        BridgeResponse::success(lines.join("\n"))
    }

    fn cmd_role_list(&self, caller: &CallerContext) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let mut lines = Vec::new();
        if let Some(ws) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) {
            for r in &ws.workspace_roles {
                lines.push(format!("{} (workspace)", r.name));
            }
        }
        for r in &nav.global_roles {
            let tag = match r.scope {
                RoleScope::BuiltIn => "built-in",
                RoleScope::Global => "global",
                _ => "role",
            };
            lines.push(format!("{} ({tag})", r.name));
        }
        for p in &nav.installed_packs {
            let roles_dir = p.local_path.join("roles");
            if let Ok(rd) = std::fs::read_dir(roles_dir) {
                for e in rd.flatten() {
                    let fname = e.file_name().to_string_lossy().to_string();
                    if let Some(stem) = fname.strip_suffix(".md") {
                        let pub_name = p.id.split('/').next().unwrap_or(&p.id);
                        lines.push(format!("{pub_name}/{stem} (pack, read-only)"));
                    }
                }
            }
        }
        BridgeResponse::success(lines.join("\n"))
    }

    fn cmd_role_show(&self, caller: &CallerContext, name: &str) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        if let Some(ws) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) {
            if let Some(r) = ws
                .workspace_roles
                .iter()
                .find(|r| r.name.eq_ignore_ascii_case(name) || r.id.eq_ignore_ascii_case(name))
            {
                return BridgeResponse::success(r.prompt.clone());
            }
        }
        if let Some(r) = nav
            .global_roles
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(name) || r.id.eq_ignore_ascii_case(name))
        {
            return BridgeResponse::success(r.prompt.clone());
        }
        if let Some((pub_name, role_stem)) = name.split_once('/') {
            for p in &nav.installed_packs {
                if p.id.starts_with(pub_name) {
                    let rp = p.local_path.join("roles").join(format!("{role_stem}.md"));
                    if let Ok(body) = std::fs::read_to_string(rp) {
                        return BridgeResponse::success(body);
                    }
                }
            }
        }
        BridgeResponse::fail("NotFound", format!("role `{name}` not found"))
    }

    fn cmd_role_create(
        &self,
        caller: &CallerContext,
        name: String,
        prompt: String,
        global: bool,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let entry = RoleEntry {
            id: format!("role/{}", name.to_ascii_lowercase().replace(' ', "-")),
            name: name.clone(),
            prompt,
            scope: if global {
                RoleScope::Global
            } else {
                RoleScope::Workspace
            },
        };
        if global {
            nav.global_roles.push(entry);
        } else if let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) {
            ws.workspace_roles.push(entry);
        }
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Created role `{name}`."))
    }

    fn cmd_role_edit(
        &self,
        caller: &CallerContext,
        name: &str,
        old_text: Option<String>,
        new_text: Option<String>,
        _global: bool,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if name.contains('/') {
            return BridgeResponse::fail("Forbidden", "pack roles are read-only");
        }
        let mut nav = self.state.write().unwrap();
        let mut target_role: Option<&mut RoleEntry> = None;
        if let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) {
            target_role = ws
                .workspace_roles
                .iter_mut()
                .find(|r| r.name.eq_ignore_ascii_case(name));
        }
        if target_role.is_none() {
            target_role = nav
                .global_roles
                .iter_mut()
                .find(|r| r.name.eq_ignore_ascii_case(name));
        }
        let Some(role) = target_role else {
            return BridgeResponse::fail("NotFound", format!("role `{name}` not found"));
        };
        if let (Some(old_t), Some(new_t)) = (old_text, new_text) {
            let cnt = role.prompt.matches(&old_t).count();
            if cnt == 0 {
                return BridgeResponse::fail("NotFound", "text not found in role");
            }
            if cnt > 1 {
                return BridgeResponse::fail(
                    "Ambiguous",
                    "text occurs several times in role; quote more context",
                );
            }
            role.prompt = role.prompt.replacen(&old_t, &new_t, 1);
        }
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_role_write(
        &self,
        caller: &CallerContext,
        name: &str,
        prompt: String,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if name.contains('/') {
            return BridgeResponse::fail("Forbidden", "pack roles are read-only");
        }
        let mut nav = self.state.write().unwrap();
        let mut updated = false;
        if let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) {
            if let Some(r) = ws
                .workspace_roles
                .iter_mut()
                .find(|r| r.name.eq_ignore_ascii_case(name))
            {
                r.prompt = prompt.clone();
                updated = true;
            }
        }
        if !updated {
            if let Some(r) = nav
                .global_roles
                .iter_mut()
                .find(|r| r.name.eq_ignore_ascii_case(name))
            {
                r.prompt = prompt;
                updated = true;
            }
        }
        if !updated {
            return BridgeResponse::fail("NotFound", format!("role `{name}` not found"));
        }
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_role_assign(
        &self,
        caller: &CallerContext,
        agent: &str,
        role: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(ly) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter_mut().find(|l| l.name == caller.layer_name))
        else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };
        let Some(node) = ly.nodes.iter_mut().find(|n| {
            matches!(n.kind, NodeKind::Terminal(_))
                && (n.title.eq_ignore_ascii_case(agent) || n.id == agent)
        }) else {
            return BridgeResponse::fail("NotFound", format!("agent `{agent}` not found"));
        };
        if let NodeKind::Terminal(ref mut t) = node.kind {
            t.role = role.clone();
        }
        drop(nav);
        self.persist();
        BridgeResponse::success(match role {
            Some(r) => format!("Assigned role `{r}` to `{agent}`."),
            None => format!("Cleared role on `{agent}`."),
        })
    }

    fn cmd_notify(&self, caller: &CallerContext, message: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if !self.settings.read().unwrap().allow_agent_notifications {
            return BridgeResponse::fail(
                "Forbidden",
                "Notifications are off: ask the user to enable \"Allow agents to notify you\" in Settings.",
            );
        }
        let clipped: String = message.chars().take(200).collect();
        self.driver()
            .notify_desktop(&format!("MAO · {}", caller.node_title), &clipped);
        BridgeResponse::success("Notification sent.")
    }

    fn cmd_flow_status(&self, caller: &CallerContext) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let Some(ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };
        let mut lines = Vec::new();
        for n in &ly.nodes {
            if let NodeKind::Note(ref nd) = n.kind {
                if nd.has_flow() {
                    let rep = parse_and_check_flow_markdown(&nd.content, &n.title);
                    if let Some(fl) = &rep.flow {
                        if !rep.ready {
                            let first_prob = rep
                                .problems
                                .first()
                                .map(|p| p.message.as_str())
                                .unwrap_or("validation error");
                            lines.push(format!("{} [{}] — cannot run: {first_prob}", fl.name, n.id));
                        } else if let Some(latest) =
                            cv.flow_runs.get(&fl.name).and_then(|v| v.first())
                        {
                            let st = match latest.state {
                                FlowRunState::Running => {
                                    format!("running at `{}`", latest.current_stage)
                                }
                                FlowRunState::NeedsPerson => {
                                    format!("needs the person at `{}`", latest.current_stage)
                                }
                                FlowRunState::Failed => format!(
                                    "failed at `{}`: {}",
                                    latest.current_stage,
                                    latest.error_message.as_deref().unwrap_or("error")
                                ),
                                FlowRunState::Ended => {
                                    format!("ended at `{}`", latest.current_stage)
                                }
                                FlowRunState::Stopped => {
                                    format!("stopped at `{}`", latest.current_stage)
                                }
                            };
                            lines.push(format!("{} [{}] — {st}", fl.name, n.id));
                        } else {
                            lines.push(format!("{} [{}] — ready", fl.name, n.id));
                        }
                    }
                }
            }
        }
        if lines.is_empty() {
            BridgeResponse::success("(no flow notes on this canvas)")
        } else {
            BridgeResponse::success(lines.join("\n"))
        }
    }

    fn cmd_flow_start(
        &self,
        caller: &CallerContext,
        name: &str,
        input: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        match self.start_flow_run(
            &caller.canvas_id,
            &caller.layer_name,
            name,
            input,
            false, // Agent Orchestrator start: refuses script flows per MAO specification!
        ) {
            Ok(msg) => BridgeResponse::success(msg),
            Err(e) => BridgeResponse::fail("FlowStartRefused", e.to_string()),
        }
    }

    fn cmd_flow_stop(&self, caller: &CallerContext, name: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let key = cv
            .flow_runs
            .keys()
            .find(|k| k.eq_ignore_ascii_case(name))
            .cloned();
        let Some(k) = key else {
            return BridgeResponse::fail("NotFound", format!("no runs for flow `{name}`"));
        };
        if let Some(run) = cv.flow_runs.get_mut(&k).and_then(|v| v.first_mut()) {
            if !matches!(run.state, FlowRunState::Running | FlowRunState::NeedsPerson) {
                return BridgeResponse::fail("NotRunning", format!("flow `{k}` is not running"));
            }
            let stg = run.current_stage.clone();
            run.state = FlowRunState::Stopped;
            run.finished_at = Some(chrono::Utc::now().timestamp());
            drop(nav);
            self.persist();
            return BridgeResponse::success(format!("Stopped flow `{k}` at stage `{stg}`."));
        }
        BridgeResponse::fail("NotFound", "no active run")
    }

    fn cmd_flow_runs(&self, caller: &CallerContext, name: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let Some((_, runs)) = cv
            .flow_runs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        else {
            return BridgeResponse::success("(no runs recorded)");
        };
        let mut lines = Vec::new();
        for (idx, r) in runs.iter().enumerate() {
            lines.push(format!(
                "#{idx}  {}  state={:?}  stage={}  steps={}",
                r.run_id,
                r.state,
                r.current_stage,
                r.history.len()
            ));
        }
        BridgeResponse::success(lines.join("\n"))
    }

    fn cmd_flow_show(
        &self,
        caller: &CallerContext,
        name: &str,
        run_back: Option<usize>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let Some((_, runs)) = cv
            .flow_runs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        else {
            return BridgeResponse::fail("NotFound", format!("no runs recorded for `{name}`"));
        };
        let idx = run_back.unwrap_or(0);
        let Some(r) = runs.get(idx) else {
            return BridgeResponse::fail("NotFound", format!("run #{idx} does not exist"));
        };
        let mut out = format!(
            "Flow: {} ({})\nState: {:?} at `{}`\n",
            r.flow_name, r.run_id, r.state, r.current_stage
        );
        if let Some(ref inp) = r.input {
            out.push_str(&format!("Input: {inp}\n"));
        }
        out.push_str("History:\n");
        for h in &r.history {
            out.push_str(&format!(
                "  - {} ({}) => {}: {}\n",
                h.stage,
                h.actor,
                h.outcome.as_deref().unwrap_or("done"),
                h.summary
            ));
        }
        BridgeResponse::success(out.trim_end().to_string())
    }

    fn cmd_workspace_list(&self, caller: &CallerContext) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let nav = self.state.read().unwrap();
        let mut out = Vec::new();
        for ws in &nav.workspaces {
            out.push(ws.name.clone());
            if ws.id == caller.ws_id {
                // Root canvases
                for cv in ws.canvases.iter().filter(|c| c.folder.is_none()) {
                    let star = if cv.id == caller.canvas_id { "  *" } else { "" };
                    let lcnt = cv.layers.len();
                    out.push(format!(
                        "  {}  ·  {}  ·  {} layer{}{star}",
                        cv.name,
                        cv.project_dir.display(),
                        lcnt,
                        if lcnt == 1 { "" } else { "s" }
                    ));
                }
                // Folders
                for f in &ws.folders {
                    out.push(format!("  {f}"));
                    for cv in ws
                        .canvases
                        .iter()
                        .filter(|c| c.folder.as_deref() == Some(f.as_str()))
                    {
                        let star = if cv.id == caller.canvas_id { "  *" } else { "" };
                        let lcnt = cv.layers.len();
                        out.push(format!(
                            "    {}  ·  {}  ·  {} layer{}{star}",
                            cv.name,
                            cv.project_dir.display(),
                            lcnt,
                            if lcnt == 1 { "" } else { "s" }
                        ));
                    }
                }
            }
        }
        BridgeResponse::success(out.join("\n"))
    }

    fn cmd_workspace_create(&self, caller: &CallerContext, name: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let clean = name.trim();
        if clean.is_empty() || clean.len() > 64 {
            return BridgeResponse::fail(
                "InvalidInput",
                "workspace name must be 1 to 64 characters",
            );
        }
        let mut nav = self.state.write().unwrap();
        if nav
            .workspaces
            .iter()
            .any(|w| w.name.eq_ignore_ascii_case(clean))
        {
            return BridgeResponse::fail(
                "AlreadyExists",
                format!("workspace `{clean}` already exists"),
            );
        }
        let id = format!("ws-{}", uuid::Uuid::new_v4());
        nav.workspaces.push(Workspace {
            id,
            name: clean.to_string(),
            folders: Vec::new(),
            canvases: Vec::new(),
            workspace_roles: Vec::new(),
        });
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Created workspace `{clean}`."))
    }

    fn cmd_workspace_rename(
        &self,
        caller: &CallerContext,
        old_name: &str,
        new_name: &str,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        if nav
            .workspaces
            .iter()
            .any(|w| w.name.eq_ignore_ascii_case(new_name) && !w.name.eq_ignore_ascii_case(old_name))
        {
            return BridgeResponse::fail(
                "AlreadyExists",
                format!("workspace `{new_name}` already exists"),
            );
        }
        let Some(ws) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.name.eq_ignore_ascii_case(old_name))
        else {
            let names: Vec<_> = nav.workspaces.iter().map(|w| w.name.clone()).collect();
            return BridgeResponse::fail(
                "NotFound",
                format!(
                    "workspace `{old_name}` not found; workspaces: {}",
                    names.join(", ")
                ),
            );
        };
        ws.name = new_name.trim().to_string();
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    #[allow(clippy::too_many_arguments)]
    fn cmd_canvas_create(
        &self,
        caller: &CallerContext,
        name: String,
        dir: PathBuf,
        workspace_opt: Option<String>,
        folder_opt: Option<String>,
        root: bool,
        from_opt: Option<String>,
        icon_opt: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let expanded_dir = expand_tilde(&dir.to_string_lossy());
        if !expanded_dir.is_dir() || !is_git_repo(&expanded_dir) {
            return BridgeResponse::fail(
                "InvalidDirectory",
                format!(
                    "`{}` must already exist and contain a Git repository (`.git`)",
                    expanded_dir.display()
                ),
            );
        }

        let mut nav = self.state.write().unwrap();
        for ws in &nav.workspaces {
            for cv in &ws.canvases {
                if cv.project_dir == expanded_dir {
                    return BridgeResponse::fail(
                        "AlreadyBound",
                        format!(
                            "directory `{}` already belongs to canvas `{}`",
                            expanded_dir.display(),
                            cv.name
                        ),
                    );
                }
            }
        }

        let mut cloned_nodes = Vec::new();
        let mut cloned_edges = Vec::new();
        if let Some(ref src_sel) = from_opt {
            let (c_part, w_part) = match src_sel.split_once('@') {
                Some((c, w)) => (c, Some(w)),
                None => (src_sel.as_str(), None),
            };
            let mut found_tpl = None;
            for w in &nav.workspaces {
                if let Some(wp) = w_part {
                    if !w.name.eq_ignore_ascii_case(wp) {
                        continue;
                    }
                }
                if let Some(c) = w
                    .canvases
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(c_part))
                {
                    found_tpl = Some((c.project_dir.clone(), c.layers.first().cloned()));
                    break;
                }
            }
            let Some((old_dir, Some(tpl_layer))) = found_tpl else {
                return BridgeResponse::fail(
                    "NotFound",
                    format!("template canvas `{src_sel}` not found"),
                );
            };
            cloned_nodes = tpl_layer.nodes;
            for n in &mut cloned_nodes {
                if let NodeKind::Terminal(ref mut t) = n.kind {
                    t.lifecycle = AgentLifecycle::Draft;
                    t.orchestrator = false;
                    t.chat_mode = false;
                    t.provider_session_id = None;
                    if let Ok(rel) = t.cwd.strip_prefix(&old_dir) {
                        t.cwd = expanded_dir.join(rel);
                    } else {
                        t.cwd = expanded_dir.clone();
                    }
                }
            }
            cloned_edges = tpl_layer.edges;
        }

        let target_ws_id = if let Some(ref w_name) = workspace_opt {
            if let Some(existing) = nav
                .workspaces
                .iter()
                .find(|w| w.name.eq_ignore_ascii_case(w_name))
            {
                existing.id.clone()
            } else {
                let wid = format!("ws-{}", uuid::Uuid::new_v4());
                nav.workspaces.push(Workspace {
                    id: wid.clone(),
                    name: w_name.clone(),
                    folders: Vec::new(),
                    canvases: Vec::new(),
                    workspace_roles: Vec::new(),
                });
                wid
            }
        } else {
            caller.ws_id.clone()
        };

        let ws = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == target_ws_id)
            .unwrap();
        if ws
            .canvases
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(&name))
        {
            return BridgeResponse::fail(
                "AlreadyExists",
                format!("canvas `{name}` already exists in workspace `{}`", ws.name),
            );
        }

        let folder_final = if root { None } else { folder_opt };
        if let Some(ref f_name) = folder_final {
            if !ws.folders.iter().any(|x| x == f_name) {
                ws.folders.push(f_name.clone());
            }
        }

        let cv_id = format!("canvas-{}", uuid::Uuid::new_v4());
        let branch = current_git_branch(&expanded_dir);
        ws.canvases.push(Canvas {
            id: cv_id.clone(),
            name: name.clone(),
            folder: folder_final,
            project_dir: expanded_dir.clone(),
            extra_repos: Vec::new(),
            icon: icon_opt.unwrap_or_else(|| "monitor".to_string()),
            remote_host: None,
            layers: vec![Layer {
                id: "layer-main".to_string(),
                name: "Main".to_string(),
                branch,
                worktree_path: expanded_dir,
                repo_names: vec!["main".to_string()],
                port_base: 4200,
                lifecycle: LayerLifecycle::Available,
                failure_reason: None,
                status_line: None,
                opened_this_session: false,
                nodes: cloned_nodes,
                edges: cloned_edges,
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

        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Created canvas `{name}` [{cv_id}]."))
    }

    fn cmd_canvas_move(
        &self,
        caller: &CallerContext,
        name: &str,
        folder: Option<String>,
        root: bool,
        _workspace: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) else {
            return BridgeResponse::fail("NotFound", "workspace not found");
        };
        if let Some(ref f) = folder {
            if !root && !ws.folders.iter().any(|x| x == f) {
                ws.folders.push(f.clone());
            }
        }
        let Some(cv) = ws
            .canvases
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(name))
        else {
            return BridgeResponse::fail("NotFound", format!("canvas `{name}` not found"));
        };
        cv.folder = if root { None } else { folder };
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_canvas_rename(
        &self,
        caller: &CallerContext,
        old_name: &str,
        new_name: &str,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(ws) = nav.workspaces.iter_mut().find(|w| w.id == caller.ws_id) else {
            return BridgeResponse::fail("NotFound", "workspace not found");
        };
        if ws
            .canvases
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(new_name) && !c.name.eq_ignore_ascii_case(old_name))
        {
            return BridgeResponse::fail(
                "AlreadyExists",
                format!("canvas `{new_name}` already exists"),
            );
        }
        let Some(cv) = ws
            .canvases
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(old_name))
        else {
            return BridgeResponse::fail("NotFound", format!("canvas `{old_name}` not found"));
        };
        cv.name = new_name.trim().to_string();
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_layer_list(&self, caller: &CallerContext) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let mut lines = Vec::new();
        for ly in &cv.layers {
            let yours = if ly.name == caller.layer_name {
                " (your layer)"
            } else {
                ""
            };
            let ncnt = if ly.opened_this_session {
                format!(" · {} nodes", ly.nodes.len())
            } else {
                String::new()
            };
            lines.push(format!(
                "{}{}  [{}]  branch={}  path={}{ncnt}",
                ly.name,
                yours,
                ly.lifecycle.as_str(),
                ly.branch,
                ly.worktree_path.display()
            ));
            if let Some(ref st) = ly.status_line {
                let prog = st
                    .progress
                    .map(|(a, b)| format!(" ({a}/{b})"))
                    .unwrap_or_default();
                lines.push(format!(
                    "    status: [{}]{prog} {}",
                    st.state.as_str(),
                    st.text
                ));
            }
        }
        BridgeResponse::success(lines.join("\n"))
    }

    fn cmd_layer_status(
        &self,
        caller: &CallerContext,
        text: Option<String>,
        state: Option<LayerWorkState>,
        progress: Option<(u32, u32)>,
        layer_opt: Option<String>,
        clear: bool,
    ) -> BridgeResponse {
        if layer_opt.is_some() {
            if let Err(r) = Self::require_orchestrator(caller) {
                return r;
            }
        }
        let target_layer = layer_opt.unwrap_or_else(|| caller.layer_name.clone());
        let mut notify_state: Option<(String, LayerWorkState)> = None;
        {
            let mut nav = self.state.write().unwrap();
            let active_ly = nav.active_layer_name.clone();
            let Some(ly) = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
                .and_then(|c| {
                    c.layers
                        .iter_mut()
                        .find(|l| l.name.eq_ignore_ascii_case(&target_layer))
                })
            else {
                return BridgeResponse::fail("NotFound", format!("layer `{target_layer}` not found"));
            };
            if clear {
                ly.status_line = None;
            } else {
                let new_state = state.unwrap_or(LayerWorkState::Working);
                let prev_state = ly.status_line.as_ref().map(|s| s.state);
                let clipped: String = text.unwrap_or_default().chars().take(120).collect();
                ly.status_line = Some(LayerStatusLine {
                    text: clipped,
                    state: new_state,
                    progress,
                    updated_at: chrono::Utc::now().timestamp(),
                });
                if matches!(new_state, LayerWorkState::Blocked | LayerWorkState::Review)
                    && prev_state != Some(new_state)
                    && active_ly != ly.name
                {
                    notify_state = Some((ly.name.clone(), new_state));
                }
            }
        }
        if let Some((lname, st)) = notify_state {
            self.driver().notify_desktop(
                &format!("Layer `{lname}` needs you"),
                &format!("Layer status changed to `{}`.", st.as_str()),
            );
        }
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_layer_create(
        &self,
        caller: &CallerContext,
        name: String,
        branch_opt: Option<String>,
        existing_branch: bool,
        copy_main: bool,
        repos: Vec<String>,
        only_main: bool,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let clean = name.trim();
        if clean.is_empty() || clean.eq_ignore_ascii_case("Main") {
            return BridgeResponse::fail("InvalidInput", "layer name cannot be empty or `Main`");
        }

        let (main_repo, cv_id, port_base, copied_nodes, copied_edges) = {
            let nav = self.state.read().unwrap();
            let Some(cv) = nav
                .workspaces
                .iter()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            if cv
                .layers
                .iter()
                .any(|l| l.name.eq_ignore_ascii_case(clean))
            {
                return BridgeResponse::fail(
                    "AlreadyExists",
                    format!("layer `{clean}` already exists"),
                );
            }
            let port_base = 4100 + (cv.layers.len() as u16) * 20;
            let (mut cn, mut ce) = (Vec::new(), Vec::new());
            if copy_main {
                if let Some(src_ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) {
                    cn = src_ly.nodes.clone();
                    for n in &mut cn {
                        if let NodeKind::Terminal(ref mut t) = n.kind {
                            t.lifecycle = AgentLifecycle::Draft;
                            t.orchestrator = false;
                        }
                    }
                    ce = src_ly.edges.clone();
                }
            }
            (cv.project_dir.clone(), cv.id.clone(), port_base, cn, ce)
        };

        let hex8 = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let branch = branch_opt.unwrap_or_else(|| slugify_branch(clean, hex8));
        let slug = slugify_branch(clean, hex8);

        let (wt_path, lifecycle, fail_reason) =
            match create_git_worktree(&main_repo, &cv_id, &slug, &branch, existing_branch) {
                Ok(p) => (p, LayerLifecycle::Available, None),
                Err(e) => (
                    main_repo.clone(),
                    LayerLifecycle::Failed,
                    Some(e.to_string()),
                ),
            };

        let repo_names = if only_main || repos.is_empty() {
            vec!["main".to_string()]
        } else {
            repos
        };

        {
            let mut nav = self.state.write().unwrap();
            if let Some(cv) = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
            {
                cv.layers.push(Layer {
                    id: format!("layer-{hex8}"),
                    name: clean.to_string(),
                    branch: branch.clone(),
                    worktree_path: wt_path.clone(),
                    repo_names,
                    port_base,
                    lifecycle,
                    failure_reason: fail_reason.clone(),
                    status_line: None,
                    opened_this_session: false,
                    nodes: copied_nodes,
                    edges: copied_edges,
                    camera: CameraState::default(),
                });
            }
        }
        self.persist();

        if let Some(err) = fail_reason {
            BridgeResponse::fail("GitWorktreeFailed", err)
        } else {
            BridgeResponse::success(format!(
                "Created layer `{clean}` on branch `{branch}` at `{}`.",
                wt_path.display()
            ))
        }
    }

    fn cmd_layer_archive(
        &self,
        caller: &CallerContext,
        name: &str,
        save_changes: bool,
        force: bool,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if name.eq_ignore_ascii_case("Main") {
            return BridgeResponse::fail("Forbidden", "Main cannot be archived");
        }
        let (main_repo, wt_path, running_ids) = {
            let nav = self.state.read().unwrap();
            if nav.active_canvas_id == caller.canvas_id
                && nav.active_layer_name.eq_ignore_ascii_case(name)
            {
                return BridgeResponse::fail(
                    "Forbidden",
                    "cannot archive the layer the user is currently looking at",
                );
            }
            let Some(cv) = nav
                .workspaces
                .iter()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            let Some(ly) = cv
                .layers
                .iter()
                .find(|l| l.name.eq_ignore_ascii_case(name))
            else {
                return BridgeResponse::fail("NotFound", format!("layer `{name}` not found"));
            };
            let running: Vec<String> = ly
                .nodes
                .iter()
                .filter_map(|n| match &n.kind {
                    NodeKind::Terminal(t) if t.lifecycle == AgentLifecycle::Running => {
                        Some(n.id.clone())
                    }
                    _ => None,
                })
                .collect();
            if !running.is_empty() && !force {
                return BridgeResponse::fail(
                    "AgentsRunning",
                    "agents are running on that layer; pass --force to stop them first",
                );
            }
            (cv.project_dir.clone(), ly.worktree_path.clone(), running)
        };

        for id in running_ids {
            let _ = self.driver().stop_terminal(&id);
        }
        if let Err(e) = archive_git_worktree(&main_repo, &wt_path, save_changes) {
            return BridgeResponse::fail("ArchiveFailed", e.to_string());
        }
        {
            let mut nav = self.state.write().unwrap();
            if let Some(ly) = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
                .and_then(|c| c.layers.iter_mut().find(|l| l.name.eq_ignore_ascii_case(name)))
            {
                ly.lifecycle = LayerLifecycle::Archived;
            }
        }
        self.persist();
        BridgeResponse::success(format!("Archived layer `{name}` (branch preserved)."))
    }

    fn cmd_layer_restore(&self, caller: &CallerContext, name: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let (main_repo, cv_id, branch) = {
            let nav = self.state.read().unwrap();
            let Some(cv) = nav
                .workspaces
                .iter()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            let Some(ly) = cv
                .layers
                .iter()
                .find(|l| l.name.eq_ignore_ascii_case(name))
            else {
                return BridgeResponse::fail("NotFound", format!("layer `{name}` not found"));
            };
            (cv.project_dir.clone(), cv.id.clone(), ly.branch.clone())
        };
        let hex8 = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let slug = slugify_branch(name, hex8);
        let wt_path = match create_git_worktree(&main_repo, &cv_id, &slug, &branch, true) {
            Ok(p) => p,
            Err(e) => return BridgeResponse::fail("RestoreFailed", e.to_string()),
        };
        {
            let mut nav = self.state.write().unwrap();
            if let Some(ly) = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
                .and_then(|c| c.layers.iter_mut().find(|l| l.name.eq_ignore_ascii_case(name)))
            {
                ly.worktree_path = wt_path.clone();
                ly.lifecycle = LayerLifecycle::Available;
            }
        }
        self.persist();
        BridgeResponse::success(format!(
            "Restored layer `{name}` at `{}`.",
            wt_path.display()
        ))
    }

    fn cmd_layer_merge(
        &self,
        caller: &CallerContext,
        name: &str,
        into_branch: Option<String>,
        keep_layer: bool,
        dry_run: bool,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if caller.layer_name != "Main" {
            return BridgeResponse::fail(
                "Forbidden",
                "`mao layer merge` must be run from an Orchestrator terminal on Main",
            );
        }
        let (main_repo, wt_path, branch) = {
            let nav = self.state.read().unwrap();
            let Some(cv) = nav
                .workspaces
                .iter()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            let Some(ly) = cv
                .layers
                .iter()
                .find(|l| l.name.eq_ignore_ascii_case(name))
            else {
                return BridgeResponse::fail("NotFound", format!("layer `{name}` not found"));
            };
            (
                cv.project_dir.clone(),
                ly.worktree_path.clone(),
                ly.branch.clone(),
            )
        };

        let summary = match merge_layer_branch(
            &main_repo,
            &wt_path,
            &branch,
            into_branch.as_deref(),
            dry_run,
        ) {
            Ok(s) => s,
            Err(e) => return BridgeResponse::fail("MergeRefused", e.to_string()),
        };

        if dry_run {
            return BridgeResponse::success(summary);
        }

        if !keep_layer {
            let _ = archive_git_worktree(&main_repo, &wt_path, false);
        }
        {
            let mut nav = self.state.write().unwrap();
            if let Some(ly) = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
                .and_then(|c| c.layers.iter_mut().find(|l| l.name.eq_ignore_ascii_case(name)))
            {
                ly.lifecycle = if keep_layer {
                    LayerLifecycle::Merged
                } else {
                    LayerLifecycle::Archived
                };
            }
        }
        self.persist();
        BridgeResponse::success(summary)
    }

    fn cmd_layer_repos(&self, caller: &CallerContext) -> BridgeResponse {
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        if cv.extra_repos.is_empty() {
            return BridgeResponse::success(
                "This canvas has no other repositories; add one with mao layer repo add PATH.",
            );
        }
        let lines: Vec<String> = cv
            .extra_repos
            .iter()
            .map(|r| format!("{}  ·  {}", r.name, r.path.display()))
            .collect();
        BridgeResponse::success(lines.join("\n"))
    }

    fn cmd_layer_repo_add(
        &self,
        caller: &CallerContext,
        path: PathBuf,
        name: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let p = expand_tilde(&path.to_string_lossy());
        if !is_git_repo(&p) {
            return BridgeResponse::fail("InvalidRepo", "path is not a Git repository");
        }
        let rname = name.unwrap_or_else(|| {
            p.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "repo".to_string())
        });
        let mut nav = self.state.write().unwrap();
        if let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        {
            cv.extra_repos.push(RepoEntry {
                name: rname.clone(),
                path: p,
            });
        }
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Added repository `{rname}`."))
    }

    fn cmd_layer_repo_remove(&self, caller: &CallerContext, name: &str) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        if let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        {
            cv.extra_repos
                .retain(|r| !r.name.eq_ignore_ascii_case(name));
        }
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Removed repository `{name}`."))
    }

    fn cmd_routine_list(&self, caller: &CallerContext) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        if cv.routines.is_empty() {
            return BridgeResponse::success("(no routines scheduled)");
        }
        let lines: Vec<String> = cv
            .routines
            .iter()
            .map(|r| {
                let st = if r.enabled { "enabled" } else { "disabled" };
                format!(
                    "[{}] {} — {} -> {} ({st}, fires={})",
                    r.id,
                    r.name,
                    r.schedule.summary(),
                    r.target.summary(),
                    r.fire_count
                )
            })
            .collect();
        BridgeResponse::success(lines.join("\n"))
    }

    fn cmd_routine_show(
        &self,
        caller: &CallerContext,
        name: &str,
        id_prefix: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let nav = self.state.read().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        match find_routine_index(&cv.routines, name, id_prefix.as_deref()) {
            Ok(idx) => {
                BridgeResponse::success(serde_json::to_string_pretty(&cv.routines[idx]).unwrap_or_default())
            }
            Err(msg) => BridgeResponse::fail("NotFound", msg),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cmd_routine_create(
        &self,
        caller: &CallerContext,
        name: String,
        command: String,
        schedule: RoutineSchedule,
        mut target: RoutineTarget,
        pre_run: Option<String>,
        max_count: Option<u32>,
        until_date: Option<String>,
        skip_if_busy: bool,
        notify: bool,
        enabled: bool,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if let RoutineTarget::SelfTerminal(ref mut s) = target {
            if s.is_empty() {
                *s = caller.node_id.clone();
            }
        }
        let now = chrono::Utc::now().timestamp();
        let next_fire = compute_next_fire_timestamp(&schedule, now);
        let short_id = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();

        let mut nav = self.state.write().unwrap();
        if let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        {
            if let RoutineTarget::Flow(ref fname) = target {
                for ly in &cv.layers {
                    for n in &ly.nodes {
                        if let NodeKind::Note(ref nd) = n.kind {
                            if nd.has_flow() {
                                let rep = parse_and_check_flow_markdown(&nd.content, &n.title);
                                if let Some(fl) = rep.flow {
                                    if (fl.name.eq_ignore_ascii_case(fname)
                                        || n.title.eq_ignore_ascii_case(fname))
                                        && fl.has_script_stage
                                    {
                                        return BridgeResponse::fail(
                                            "Forbidden",
                                            "a script flow cannot be started by a routine; starting one is the user's to do",
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            cv.routines.push(Routine {
                id: short_id.clone(),
                name: name.clone(),
                command,
                schedule,
                target,
                pre_run,
                max_count,
                until_date,
                skip_if_busy,
                notify,
                enabled,
                fire_count: 0,
                last_fired_at: None,
                next_fire_at: next_fire,
            });
        }
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Created routine `{name}` [{short_id}]."))
    }

    #[allow(clippy::too_many_arguments)]
    fn cmd_routine_edit(
        &self,
        caller: &CallerContext,
        name: &str,
        id_prefix: Option<String>,
        new_name: Option<String>,
        command: Option<String>,
        schedule: Option<RoutineSchedule>,
        target: Option<RoutineTarget>,
        pre_run: Option<Option<String>>,
        max_count: Option<Option<u32>>,
        until_date: Option<Option<String>>,
        skip_if_busy: Option<bool>,
        notify: Option<bool>,
        enabled: Option<bool>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let idx = match find_routine_index(&cv.routines, name, id_prefix.as_deref()) {
            Ok(i) => i,
            Err(m) => return BridgeResponse::fail("NotFound", m),
        };
        let r = &mut cv.routines[idx];
        if let Some(nn) = new_name {
            r.name = nn;
        }
        if let Some(c) = command {
            r.command = c;
        }
        if let Some(sch) = schedule {
            r.next_fire_at = compute_next_fire_timestamp(&sch, chrono::Utc::now().timestamp());
            r.schedule = sch;
            r.fire_count = 0;
        }
        if let Some(mut t) = target {
            if let RoutineTarget::SelfTerminal(ref mut s) = t {
                if s.is_empty() {
                    *s = caller.node_id.clone();
                }
            }
            r.target = t;
        }
        if let Some(pr) = pre_run {
            r.pre_run = pr;
        }
        if let Some(mc) = max_count {
            r.max_count = mc;
        }
        if let Some(ud) = until_date {
            r.until_date = ud;
        }
        if let Some(sb) = skip_if_busy {
            r.skip_if_busy = sb;
        }
        if let Some(nf) = notify {
            r.notify = nf;
        }
        if let Some(en) = enabled {
            r.enabled = en;
        }
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_routine_set_enabled(
        &self,
        caller: &CallerContext,
        name: &str,
        id_prefix: Option<String>,
        enabled: bool,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let idx = match find_routine_index(&cv.routines, name, id_prefix.as_deref()) {
            Ok(i) => i,
            Err(m) => return BridgeResponse::fail("NotFound", m),
        };
        cv.routines[idx].enabled = enabled;
        drop(nav);
        self.persist();
        BridgeResponse::success("ok")
    }

    fn cmd_routine_run(
        &self,
        caller: &CallerContext,
        name: &str,
        id_prefix: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let (proj_dir, routine) = {
            let nav = self.state.read().unwrap();
            let Some(cv) = nav
                .workspaces
                .iter()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            let idx = match find_routine_index(&cv.routines, name, id_prefix.as_deref()) {
                Ok(i) => i,
                Err(m) => return BridgeResponse::fail("NotFound", m),
            };
            (cv.project_dir.clone(), cv.routines[idx].clone())
        };
        let res =
            self.execute_routine_fire(&caller.ws_name, &caller.canvas_id, &proj_dir, &routine);
        BridgeResponse::success(res)
    }

    fn cmd_routine_delete(
        &self,
        caller: &CallerContext,
        name: &str,
        id_prefix: Option<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let mut nav = self.state.write().unwrap();
        let Some(cv) = nav
            .workspaces
            .iter_mut()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
        else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let idx = match find_routine_index(&cv.routines, name, id_prefix.as_deref()) {
            Ok(i) => i,
            Err(m) => return BridgeResponse::fail("NotFound", m),
        };
        let removed = cv.routines.remove(idx);
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Deleted routine `{}` [{}].", removed.name, removed.id))
    }

    fn cmd_backup_create(
        &self,
        caller: &CallerContext,
        workspace_opt: Option<String>,
        out: Option<PathBuf>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if let Some(ref named) = workspace_opt {
            if !named.eq_ignore_ascii_case(&caller.ws_name) {
                return BridgeResponse::fail(
                    "Forbidden",
                    "Only your own workspace may be backed up; naming another is refused.",
                );
            }
        }
        let ws = {
            let nav = self.state.read().unwrap();
            let Some(w) = nav.workspaces.iter().find(|w| w.id == caller.ws_id) else {
                return BridgeResponse::fail("NotFound", "workspace not found");
            };
            w.clone()
        };
        match create_workspace_backup(&ws, out.as_deref()) {
            Ok(path) => BridgeResponse::success(format!("Created backup `{}`.", path.display())),
            Err(e) => BridgeResponse::fail("BackupFailed", e.to_string()),
        }
    }

    fn cmd_backup_list(&self, caller: &CallerContext) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        match list_workspace_backups() {
            Ok(items) if items.is_empty() => BridgeResponse::success("(no backups yet)"),
            Ok(items) => {
                let lines: Vec<String> = items
                    .into_iter()
                    .map(|(p, sz, ts)| format!("{}  ({} bytes, {})", p.display(), sz, ts))
                    .collect();
                BridgeResponse::success(lines.join("\n"))
            }
            Err(e) => BridgeResponse::fail("BackupError", e.to_string()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cmd_portal_create_browser(
        &self,
        caller: &CallerContext,
        url: String,
        name: Option<String>,
        size: Option<(u32, u32)>,
        layer: Option<String>,
        canvas: Option<String>,
        connect: Vec<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        if url.trim().to_ascii_lowercase().starts_with("file://") {
            return BridgeResponse::fail(
                "Forbidden",
                "The browser does not open local files (file:// is not allowed).",
            );
        }
        let (vw, vh) = size.unwrap_or((1280, 800));
        let title = name.unwrap_or_else(|| "Portal".to_string());
        self.insert_portal_node(
            caller,
            title,
            520.0,
            380.0,
            "#20c6eb",
            NodeKind::Portal(BrowserPortalData {
                url: url.clone(),
                title: url,
                viewport_w: vw,
                viewport_h: vh,
                ua_preset: "desktop".to_string(),
                logs_capturing: false,
                console_logs: Vec::new(),
                last_snapshot: Vec::new(),
                last_screenshot: None,
                placed_by: Some(caller.node_id.clone()),
            }),
            layer,
            canvas,
            connect,
        )
    }

    fn cmd_portal_create_simulator(
        &self,
        caller: &CallerContext,
        device_id: String,
        name: Option<String>,
        layer: Option<String>,
        canvas: Option<String>,
        connect: Vec<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let is_ios = uuid::Uuid::parse_str(&device_id).is_ok();
        let platform = if is_ios {
            DevicePlatform::IosSimulator
        } else {
            DevicePlatform::Android
        };
        let title = name.unwrap_or_else(|| device_id.clone());
        self.insert_portal_node(
            caller,
            title.clone(),
            340.0,
            640.0,
            "#0df1b7",
            NodeKind::Device(DevicePortalData {
                device_id,
                platform,
                model_name: title,
                os_version: if is_ios {
                    "iOS Simulator".to_string()
                } else {
                    "Android".to_string()
                },
                screen_w: 1080,
                screen_h: 2400,
                booted: true,
                booted_by_mao: false,
                orientation: "portrait".to_string(),
                active_app: None,
                ax_agent_port: None,
                last_snapshot: Vec::new(),
                last_screenshot: None,
                placed_by: Some(caller.node_id.clone()),
            }),
            layer,
            canvas,
            connect,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn cmd_portal_create_app(
        &self,
        caller: &CallerContext,
        program: String,
        args: Vec<String>,
        name: Option<String>,
        size: Option<(u32, u32)>,
        layer: Option<String>,
        canvas: Option<String>,
        connect: Vec<String>,
    ) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let (sw, sh) = size.unwrap_or((960, 640));
        let title = name.unwrap_or_else(|| {
            std::path::Path::new(&program)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| program.clone())
        });
        let cwd = {
            let nav = self.state.read().unwrap();
            nav.workspaces
                .iter()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
                .map(|c| c.project_dir.clone())
                .unwrap_or_else(|| PathBuf::from("."))
        };
        let mut app_data = HostedAppData {
            program: program.clone(),
            args,
            desktop_id: if program.ends_with(".desktop") {
                Some(program)
            } else {
                None
            },
            cwd: cwd.clone(),
            window_title: title.clone(),
            screen_w: sw,
            screen_h: sh,
            state: HostedAppState::NotStarted,
            pid: None,
            last_snapshot: Vec::new(),
            last_screenshot: None,
            agent_pointers: Vec::new(),
            placed_by: Some(caller.node_id.clone()),
        };

        let mut tmp_node = CanvasNode {
            id: "portal-init".to_string(),
            title: title.clone(),
            x: 0.0,
            y: 0.0,
            width: 500.0,
            height: 380.0,
            color_hex: "#febb34".to_string(),
            z_index: 20,
            kind: NodeKind::HostedApp(app_data.clone()),
        };
        let _ = self.driver().portal_op(
            "relaunch",
            &mut tmp_node,
            &[],
            &caller.node_title,
            &caller.node_color,
            &cwd,
        );
        if let NodeKind::HostedApp(updated) = tmp_node.kind {
            app_data = updated;
        }

        self.insert_portal_node(
            caller,
            title,
            520.0,
            380.0,
            "#febb34",
            NodeKind::HostedApp(app_data),
            layer,
            canvas,
            connect,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_portal_node(
        &self,
        caller: &CallerContext,
        title: String,
        w: f32,
        h: f32,
        color: &str,
        kind: NodeKind,
        layer_opt: Option<String>,
        canvas_opt: Option<String>,
        connect: Vec<String>,
    ) -> BridgeResponse {
        let mut nav = self.state.write().unwrap();
        let seq = nav.next_node_seq;
        nav.next_node_seq += 1;
        let pid = format!("portal-{seq}");

        let Some(ws) = nav.workspaces.iter_mut().find(|ws| ws.id == caller.ws_id) else {
            return BridgeResponse::fail("NotFound", "workspace not found");
        };
        let target_cv_id = if let Some(ref cs) = canvas_opt {
            match ws
                .canvases
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(cs) || c.id == *cs)
            {
                Some(c) => c.id.clone(),
                None => return BridgeResponse::fail("NotFound", format!("canvas `{cs}` not found")),
            }
        } else {
            caller.canvas_id.clone()
        };
        let Some(cv) = ws.canvases.iter_mut().find(|c| c.id == target_cv_id) else {
            return BridgeResponse::fail("NotFound", "canvas not found");
        };
        let ly_name = layer_opt.unwrap_or_else(|| {
            if target_cv_id == caller.canvas_id {
                caller.layer_name.clone()
            } else {
                "Main".to_string()
            }
        });
        let Some(ly) = cv
            .layers
            .iter_mut()
            .find(|l| l.name.eq_ignore_ascii_case(&ly_name))
        else {
            return BridgeResponse::fail("NotFound", format!("layer `{ly_name}` not found"));
        };

        let offset = (ly.nodes.len() as f32) * 30.0;
        ly.nodes.push(CanvasNode {
            id: pid.clone(),
            title: title.clone(),
            x: 780.0 + (offset % 240.0),
            y: 160.0 + (offset % 200.0),
            width: w,
            height: h,
            color_hex: color.to_string(),
            z_index: 24,
            kind,
        });

        if target_cv_id == caller.canvas_id
            && ly.name == caller.layer_name
            && !caller.has_external_caller
        {
            ly.edges.push(CanvasEdge {
                id: format!("edge-{}", uuid::Uuid::new_v4()),
                from_id: caller.node_id.clone(),
                to_id: pid.clone(),
                cross_target: None,
            });
        }
        for peer in connect {
            if let Some(pn) = ly
                .nodes
                .iter()
                .find(|n| n.title.eq_ignore_ascii_case(&peer) || n.id == peer)
            {
                ly.edges.push(CanvasEdge {
                    id: format!("edge-{}", uuid::Uuid::new_v4()),
                    from_id: pn.id.clone(),
                    to_id: pid.clone(),
                    cross_target: None,
                });
            }
        }
        let suffix = if target_cv_id != caller.canvas_id {
            format!("@{}", cv.name)
        } else if ly.name != caller.layer_name {
            format!("@{}", ly.name)
        } else {
            String::new()
        };
        drop(nav);
        self.persist();
        BridgeResponse::success(format!("Created portal `{title}` [{pid}{suffix}]."))
    }

    fn cmd_portal_list_all(&self, caller: &CallerContext) -> BridgeResponse {
        if let Err(r) = Self::require_orchestrator(caller) {
            return r;
        }
        let nav = self.state.read().unwrap();
        let Some(ly) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter().find(|l| l.name == caller.layer_name))
        else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };
        let mut lines = Vec::new();
        for n in &ly.nodes {
            match &n.kind {
                NodeKind::Portal(p) => lines.push(format!("{} [{}] — browser ({})", n.title, n.id, p.url)),
                NodeKind::HostedApp(a) => lines.push(format!(
                    "{} [{}] — desktop app ({}, {})",
                    n.title,
                    n.id,
                    a.program,
                    a.state.display()
                )),
                NodeKind::Device(d) => lines.push(format!(
                    "{} [{}] — device ({} [{}])",
                    n.title, n.id, d.model_name, d.device_id
                )),
                _ => {}
            }
        }
        if lines.is_empty() {
            BridgeResponse::success("(no portals on this layer)")
        } else {
            BridgeResponse::success(lines.join("\n"))
        }
    }

    fn cmd_portal_apps(&self, caller: &CallerContext, available: bool) -> BridgeResponse {
        if available {
            if let Err(r) = Self::require_orchestrator(caller) {
                return r;
            }
            return match self.driver().list_available_apps() {
                Ok(s) => BridgeResponse::success(s),
                Err(e) => BridgeResponse::fail("AppListError", e.to_string()),
            };
        }
        let nav = self.state.read().unwrap();
        let Some(ly) = nav
            .workspaces
            .iter()
            .find(|w| w.id == caller.ws_id)
            .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            .and_then(|c| c.layers.iter().find(|l| l.name == caller.layer_name))
        else {
            return BridgeResponse::fail("NotFound", "layer not found");
        };
        let mut lines = vec!["Desktop apps".to_string()];
        for n in &ly.nodes {
            if let NodeKind::HostedApp(ref a) = n.kind {
                let wired = caller.has_external_caller
                    || ly.edges.iter().any(|e| {
                        (e.from_id == caller.node_id && e.to_id == n.id)
                            || (e.to_id == caller.node_id && e.from_id == n.id)
                    });
                if wired {
                    lines.push(format!(
                        "  {}  [{}]  — {}, {}x{}, window \"{}\", runs {}",
                        n.title,
                        n.id,
                        a.state.display(),
                        a.screen_w,
                        a.screen_h,
                        a.window_title,
                        a.program
                    ));
                }
            }
        }
        if lines.len() == 1 {
            lines.push("  (none connected)".to_string());
        }
        BridgeResponse::success(lines.join("\n"))
    }

    fn cmd_portal_op(
        &self,
        caller: &CallerContext,
        verb: &str,
        portal_sel: &str,
        args: &[String],
    ) -> BridgeResponse {
        if verb == "close" {
            let mut nav = self.state.write().unwrap();
            let Some(ly) = nav
                .workspaces
                .iter_mut()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
                .and_then(|c| c.layers.iter_mut().find(|l| l.name == caller.layer_name))
            else {
                return BridgeResponse::fail("NotFound", "layer not found");
            };
            let Some(idx) = ly.nodes.iter().position(|n| {
                n.kind.category() == "portal"
                    && (n.title.eq_ignore_ascii_case(portal_sel) || n.id == portal_sel)
            }) else {
                return BridgeResponse::fail("NotFound", format!("portal `{portal_sel}` not found"));
            };
            if let NodeKind::HostedApp(ref ap) = ly.nodes[idx].kind {
                if !caller.has_external_caller
                    && ap.placed_by.as_deref() != Some(caller.node_id.as_str())
                {
                    return BridgeResponse::fail(
                        "Forbidden",
                        "only the user removes a desktop app they placed on the canvas",
                    );
                }
            }
            let removed = ly.nodes.remove(idx);
            ly.edges
                .retain(|e| e.from_id != removed.id && e.to_id != removed.id);
            drop(nav);
            self.persist();
            return BridgeResponse::success(format!("Closed portal `{portal_sel}`."));
        }

        let (mut node_clone, proj_dir) = {
            let nav = self.state.read().unwrap();
            let Some(cv) = nav
                .workspaces
                .iter()
                .find(|w| w.id == caller.ws_id)
                .and_then(|w| w.canvases.iter().find(|c| c.id == caller.canvas_id))
            else {
                return BridgeResponse::fail("NotFound", "canvas not found");
            };
            let Some(ly) = cv.layers.iter().find(|l| l.name == caller.layer_name) else {
                return BridgeResponse::fail("NotFound", "layer not found");
            };
            let Some(n) = ly.nodes.iter().find(|n| {
                n.kind.category() == "portal"
                    && (n.title.eq_ignore_ascii_case(portal_sel) || n.id == portal_sel)
            }) else {
                return BridgeResponse::fail("NotFound", format!("portal `{portal_sel}` not found"));
            };
            let wired = caller.has_external_caller
                || ly.edges.iter().any(|e| {
                    (e.from_id == caller.node_id && e.to_id == n.id)
                        || (e.to_id == caller.node_id && e.from_id == n.id)
                });
            if !wired {
                return BridgeResponse::fail(
                    "Forbidden",
                    format!("portal `{portal_sel}` is not connected to your terminal"),
                );
            }
            (n.clone(), cv.project_dir.clone())
        };

        let result = self.driver().portal_op(
            verb,
            &mut node_clone,
            args,
            &caller.node_title,
            &caller.node_color,
            &proj_dir,
        );

        match result {
            Ok(out) => {
                {
                    let mut nav = self.state.write().unwrap();
                    if let Some(ly) = nav
                        .workspaces
                        .iter_mut()
                        .find(|w| w.id == caller.ws_id)
                        .and_then(|w| w.canvases.iter_mut().find(|c| c.id == caller.canvas_id))
                        .and_then(|c| c.layers.iter_mut().find(|l| l.name == caller.layer_name))
                    {
                        if let Some(existing) = ly.nodes.iter_mut().find(|x| x.id == node_clone.id)
                        {
                            *existing = node_clone;
                        }
                    }
                }
                self.persist();
                BridgeResponse::success(out)
            }
            Err(e) => BridgeResponse::fail("InvalidRequest", e.to_string()),
        }
    }
}

enum NoteMutOp {
    Write(String),
    Edit(String, String),
    Append(String),
}

fn find_routine_index(
    routines: &[Routine],
    name: &str,
    id_prefix: Option<&str>,
) -> std::result::Result<usize, String> {
    let matches: Vec<usize> = routines
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            let name_ok = r.name.eq_ignore_ascii_case(name) || r.id.starts_with(name);
            let id_ok = id_prefix.map(|p| r.id.starts_with(p)).unwrap_or(true);
            name_ok && id_ok
        })
        .map(|(i, _)| i)
        .collect();
    match matches.len() {
        0 => Err(format!("routine `{name}` not found")),
        1 => Ok(matches[0]),
        _ => {
            let ids: Vec<String> = matches
                .into_iter()
                .map(|i| format!("[{}] {}", routines[i].id, routines[i].name))
                .collect();
            Err(format!(
                "multiple routines match `{name}`; pass `--id <prefix>`: {}",
                ids.join(", ")
            ))
        }
    }
}

fn copy_to_attachments(src: &PathBuf, is_image: bool) -> anyhow::Result<ChatAttachment> {
    let meta = std::fs::metadata(src)?;
    if meta.len() > 25 * 1024 * 1024 {
        anyhow::bail!("attachment exceeds 25 MB limit");
    }
    let fname = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file.bin".to_string());
    let dest_name = format!("{}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8], fname);
    let dest = attachments_dir().join(dest_name);
    std::fs::copy(src, &dest)?;
    Ok(ChatAttachment {
        name: fname,
        stored_path: dest,
        is_image,
        size_bytes: meta.len(),
    })
}

fn decode_raw_escapes(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                }
                b'e' => {
                    out.push(0x1b);
                    i += 2;
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                }
                b'x' if i + 3 < bytes.len() => {
                    if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 2..i + 4]) {
                        if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                            out.push(val);
                            i += 4;
                            continue;
                        }
                    }
                    out.push(bytes[i]);
                    i += 1;
                }
                _ => {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}
