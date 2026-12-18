use crate::model::{ChatProgressKind, LayerWorkState, RoutineSchedule, RoutineTarget};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeEnvelope {
    pub caller_peer_id: Option<String>,
    pub caller_peer_token: Option<String>,
    pub request: BridgeRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", rename_all = "snake_case")]
pub enum BridgeRequest {
    Ping,
    List {
        all: bool,
    },
    PeersJson,
    SendTask {
        recipient: String,
        prompt: String,
        workstream: Option<String>,
        wait: bool,
    },
    AskBatch {
        targets: BTreeMap<String, String>,
        workstream: Option<String>,
    },
    AskRaw {
        recipient: String,
        raw_input: String,
    },
    WaitTask {
        task_id: u64,
    },
    CheckAgent {
        agent: String,
    },
    TasksJson,
    NextTask {
        timeout_ms: Option<u64>,
    },
    CompleteTask {
        task_id: u64,
        summary: String,
        outcome: Option<String>,
        failed: bool,
    },
    TaskProgress {
        task_id: u64,
        done: u32,
        total: u32,
        title: Option<String>,
        now: Option<String>,
    },
    AgentState {
        state: String,
    },
    AgentEvent {
        permission: bool,
        payload: Option<String>,
    },
    ChatSay {
        text: Option<String>,
        file: Option<PathBuf>,
        attachments: Vec<PathBuf>,
        progress: bool,
        progress_kind: Option<ChatProgressKind>,
    },
    ChatRecall {
        color: Option<String>,
        list_threads: bool,
        turns: Option<usize>,
        all: bool,
        last_span: Option<String>,
        from_date: Option<String>,
        to_date: Option<String>,
        as_json: bool,
    },
    AskPerson {
        question: String,
        workstream: Option<String>,
        options: Vec<String>,
        decision: bool,
        blocking: bool,
    },
    AskPersonList {
        all: bool,
    },
    AskPersonResolve {
        ask_id: String,
        reason: Option<String>,
    },
    AskPersonWithdraw {
        ask_id: String,
        reason: String,
    },
    WorkstreamNew {
        title: String,
    },
    WorkstreamList {
        all: bool,
    },
    WorkstreamShow {
        id: String,
    },
    WorkstreamStatus {
        id: String,
        summary: String,
        blocked: bool,
    },
    WorkstreamRename {
        id: String,
        title: String,
    },
    WorkstreamDone {
        id: String,
        note: Option<String>,
    },
    WorkstreamAttach {
        id: String,
        task_ids: Vec<u64>,
    },
    NoteListJson,
    NoteRead {
        name: String,
        start_line: Option<usize>,
        line_count: Option<usize>,
    },
    NoteWrite {
        name: String,
        content: String,
    },
    NoteEdit {
        name: String,
        old_text: String,
        new_text: String,
    },
    NoteAppend {
        name: String,
        content: String,
    },
    NoteCreate {
        name: String,
        content: String,
        stack: Option<Option<String>>,
        layer: Option<String>,
        canvas: Option<String>,
        connect: Vec<String>,
    },
    NoteStack {
        note: String,
        binder: Option<String>,
    },
    NoteUnstack {
        note: String,
    },
    NoteDelete {
        note: String,
    },
    Recruit {
        name: Option<String>,
        preset: Option<String>,
        role: Option<String>,
        replace: Option<String>,
        layer: Option<String>,
        canvas: Option<String>,
        dir: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        connect: Vec<String>,
    },
    Dismiss {
        name: String,
    },
    StartDraft {
        name: String,
    },
    Sleep {
        agent: Option<String>,
        canvas: Option<Option<String>>,
        now: bool,
    },
    Wake {
        agent: Option<String>,
        canvas: Option<Option<String>>,
    },
    Connect {
        from: String,
        to: String,
        layer: Option<String>,
        canvas: Option<String>,
    },
    PresetList,
    RoleList,
    RoleShow {
        name: String,
    },
    RoleCreate {
        name: String,
        prompt: String,
        global: bool,
    },
    RoleEdit {
        name: String,
        old_text: Option<String>,
        new_text: Option<String>,
        global: bool,
    },
    RoleWrite {
        name: String,
        prompt: String,
    },
    RoleAssign {
        agent: String,
        role: Option<String>,
    },
    Notify {
        message: String,
    },
    FlowStatus,
    FlowStart {
        name: String,
        input: Option<String>,
    },
    FlowStop {
        name: String,
    },
    FlowRuns {
        name: String,
    },
    FlowShow {
        name: String,
        run_back: Option<usize>,
    },
    WorkspaceList,
    WorkspaceCreate {
        name: String,
    },
    WorkspaceRename {
        old_name: String,
        new_name: String,
    },
    CanvasCreate {
        name: String,
        dir: PathBuf,
        workspace: Option<String>,
        folder: Option<String>,
        root: bool,
        from: Option<String>,
        icon: Option<String>,
    },
    CanvasMove {
        name: String,
        folder: Option<String>,
        root: bool,
        workspace: Option<String>,
    },
    CanvasRename {
        old_name: String,
        new_name: String,
    },
    LayerList,
    LayerStatus {
        text: Option<String>,
        state: Option<LayerWorkState>,
        progress: Option<(u32, u32)>,
        layer: Option<String>,
        clear: bool,
    },
    LayerCreate {
        name: String,
        branch: Option<String>,
        existing_branch: bool,
        copy_main: bool,
        repos: Vec<String>,
        only_main: bool,
    },
    LayerArchive {
        name: String,
        save_changes: bool,
        force: bool,
    },
    LayerRestore {
        name: String,
    },
    LayerMerge {
        name: String,
        into_branch: Option<String>,
        keep_layer: bool,
        dry_run: bool,
    },
    LayerRepos,
    LayerRepoAdd {
        path: PathBuf,
        name: Option<String>,
    },
    LayerRepoRemove {
        name: String,
    },
    RoutineList,
    RoutineShow {
        name: String,
        id_prefix: Option<String>,
    },
    RoutineCreate {
        name: String,
        command: String,
        schedule: RoutineSchedule,
        target: RoutineTarget,
        pre_run: Option<String>,
        max_count: Option<u32>,
        until_date: Option<String>,
        skip_if_busy: bool,
        notify: bool,
        enabled: bool,
    },
    RoutineEdit {
        name: String,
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
    },
    RoutineSetEnabled {
        name: String,
        id_prefix: Option<String>,
        enabled: bool,
    },
    RoutineRun {
        name: String,
        id_prefix: Option<String>,
    },
    RoutineDelete {
        name: String,
        id_prefix: Option<String>,
    },
    BackupCreate {
        workspace: Option<String>,
        out: Option<PathBuf>,
    },
    BackupList,
    PortalCreateBrowser {
        url: String,
        name: Option<String>,
        size: Option<(u32, u32)>,
        layer: Option<String>,
        canvas: Option<String>,
        connect: Vec<String>,
    },
    PortalCreateSimulator {
        device_id: String,
        name: Option<String>,
        layer: Option<String>,
        canvas: Option<String>,
        connect: Vec<String>,
    },
    PortalCreateApp {
        program: String,
        args: Vec<String>,
        name: Option<String>,
        size: Option<(u32, u32)>,
        layer: Option<String>,
        canvas: Option<String>,
        connect: Vec<String>,
    },
    PortalListAll,
    PortalDevices,
    PortalApps {
        available: bool,
    },
    PortalOp {
        verb: String,
        portal: String,
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeResponse {
    pub ok: bool,
    pub output: String,
    pub error_kind: Option<String>,
    pub exit_code: i32,
}

impl BridgeResponse {
    pub fn success(output: impl Into<String>) -> Self {
        Self {
            ok: true,
            output: output.into(),
            error_kind: None,
            exit_code: 0,
        }
    }

    pub fn fail(kind: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            output: message.into(),
            error_kind: Some(kind.to_string()),
            exit_code: 1,
        }
    }

    pub fn fail_with_code(kind: &str, message: impl Into<String>, exit_code: i32) -> Self {
        Self {
            ok: false,
            output: message.into(),
            error_kind: Some(kind.to_string()),
            exit_code,
        }
    }
}
