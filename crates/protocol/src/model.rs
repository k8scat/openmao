use crate::theme::{RoomMode, ThreadColor};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub theme_mode: RoomMode,
    pub allow_agent_notifications: bool,
    pub keep_workspaces_alive: bool,
    pub allow_microphone_for_agents: bool,
    pub companion_enabled: bool,
    pub companion_port: u16,
    /// OpenMAO unlocks all Pro features locally with zero telemetry.
    pub telemetry_enabled: bool,
    pub external_editor: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_mode: RoomMode::Dark,
            allow_agent_notifications: true,
            keep_workspaces_alive: true,
            allow_microphone_for_agents: true,
            companion_enabled: true,
            companion_port: 19420,
            telemetry_enabled: false,
            external_editor: "code".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NavigatorState {
    pub workspaces: Vec<Workspace>,
    pub active_workspace_id: String,
    pub active_canvas_id: String,
    pub active_layer_name: String,
    pub next_task_seq: u64,
    pub next_node_seq: u64,
    pub global_roles: Vec<RoleEntry>,
    pub pack_sources: Vec<PackSource>,
    pub installed_packs: Vec<InstalledPack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    /// Virtual folders inside the navigator (even empty folders are preserved per `mao-workspace`).
    pub folders: Vec<String>,
    pub canvases: Vec<Canvas>,
    pub workspace_roles: Vec<RoleEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoEntry {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Canvas {
    pub id: String,
    pub name: String,
    pub folder: Option<String>,
    pub project_dir: PathBuf,
    pub extra_repos: Vec<RepoEntry>,
    pub icon: String,
    /// Optional SSH remote workspace host (`user@host`), powered by `mao-server`.
    pub remote_host: Option<String>,
    pub layers: Vec<Layer>,
    pub routines: Vec<Routine>,
    pub workstreams: Vec<Workstream>,
    pub next_workstream_seq: u32,
    pub pending_asks: Vec<PendingAsk>,
    pub next_ask_seq: u32,
    pub flow_runs: BTreeMap<String, Vec<FlowRunRecord>>,
    pub saved_views: Vec<SavedView>,
    pub trashed_notes: Vec<TrashedNote>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayerLifecycle {
    Available,
    Provisioning,
    Merged,
    Archived,
    Failed,
}

impl LayerLifecycle {
    pub fn as_str(&self) -> &'static str {
        match self {
            LayerLifecycle::Available => "available",
            LayerLifecycle::Provisioning => "provisioning",
            LayerLifecycle::Merged => "merged",
            LayerLifecycle::Archived => "archived",
            LayerLifecycle::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LayerWorkState {
    #[default]
    Working,
    Blocked,
    Review,
    Done,
}

impl LayerWorkState {
    pub fn as_str(&self) -> &'static str {
        match self {
            LayerWorkState::Working => "working",
            LayerWorkState::Blocked => "blocked",
            LayerWorkState::Review => "review",
            LayerWorkState::Done => "done",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "working" => Some(Self::Working),
            "blocked" => Some(Self::Blocked),
            "review" => Some(Self::Review),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerStatusLine {
    pub text: String,
    pub state: LayerWorkState,
    pub progress: Option<(u32, u32)>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraState {
    pub pan_x: f32,
    pub pan_y: f32,
    pub zoom: f32,
}

impl Default for CameraState {
    fn default() -> Self {
        Self {
            pan_x: 60.0,
            pan_y: 60.0,
            zoom: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedView {
    pub id: String,
    pub name: String,
    pub camera: CameraState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layer {
    pub id: String,
    /// `"Main"` for base layer, or custom layer name.
    pub name: String,
    pub branch: String,
    pub worktree_path: PathBuf,
    pub repo_names: Vec<String>,
    pub port_base: u16,
    pub lifecycle: LayerLifecycle,
    pub failure_reason: Option<String>,
    pub status_line: Option<LayerStatusLine>,
    pub opened_this_session: bool,
    pub nodes: Vec<CanvasNode>,
    pub edges: Vec<CanvasEdge>,
    pub camera: CameraState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasEdge {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub cross_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasNode {
    pub id: String,
    pub title: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color_hex: String,
    pub z_index: i32,
    pub kind: NodeKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeKind {
    Terminal(TerminalNodeData),
    Note(NoteNodeData),
    Binder(BinderNodeData),
    Portal(BrowserPortalData),
    HostedApp(HostedAppData),
    Device(DevicePortalData),
    FileTree(FileTreeNodeData),
    ProjectFile(ProjectFileNodeData),
    Changes(ChangesNodeData),
    Team(TeamNodeData),
    Rectangle(RectNodeData),
    Stroke(StrokeNodeData),
    Label(LabelNodeData),
    TextBlock(TextBlockNodeData),
}

impl NodeKind {
    pub fn category(&self) -> &'static str {
        match self {
            NodeKind::Terminal(_) => "agent",
            NodeKind::Note(_) | NodeKind::Binder(_) => "note",
            NodeKind::Portal(_) | NodeKind::HostedApp(_) | NodeKind::Device(_) => "portal",
            _ => "canvas",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentPreset {
    ClaudeCode,
    Codex,
    OpenCode,
    Grok,
    Antigravity,
    KimiCode,
    Gemini,
    Aider,
    Shell,
    Custom(String),
    PackAgent(String),
}

impl AgentPreset {
    pub const BUILTIN_LABELS: &'static [&'static str] = &[
        "Claude Code",
        "Codex",
        "OpenCode",
        "Grok",
        "Antigravity",
        "Kimi Code",
        "Gemini",
        "Aider",
        "Shell",
    ];

    pub fn label(&self) -> String {
        match self {
            AgentPreset::ClaudeCode => "Claude Code".to_string(),
            AgentPreset::Codex => "Codex".to_string(),
            AgentPreset::OpenCode => "OpenCode".to_string(),
            AgentPreset::Grok => "Grok".to_string(),
            AgentPreset::Antigravity => "Antigravity".to_string(),
            AgentPreset::KimiCode => "Kimi Code".to_string(),
            AgentPreset::Gemini => "Gemini".to_string(),
            AgentPreset::Aider => "Aider".to_string(),
            AgentPreset::Shell => "Shell".to_string(),
            AgentPreset::Custom(cmd) => {
                let trimmed = cmd.trim();
                if trimmed.len() <= 22 && !trimmed.contains('\n') && !trimmed.contains(';') {
                    format!("Custom ({trimmed})")
                } else {
                    "Agent Shell".to_string()
                }
            }
            AgentPreset::PackAgent(id) => id.clone(),
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude code" | "claude" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            "opencode" => Some(Self::OpenCode),
            "grok" => Some(Self::Grok),
            "antigravity" | "agy" => Some(Self::Antigravity),
            "kimi code" | "kimi" => Some(Self::KimiCode),
            "gemini" => Some(Self::Gemini),
            "aider" => Some(Self::Aider),
            "shell" | "zsh" | "bash" => Some(Self::Shell),
            other if other.contains('/') => Some(Self::PackAgent(s.trim().to_string())),
            _ => None,
        }
    }

    pub fn default_command(&self, model: Option<&str>, effort: Option<&str>) -> Vec<String> {
        match self {
            AgentPreset::ClaudeCode => {
                let mut v = vec!["claude".to_string()];
                if let Some(m) = model {
                    v.push("--model".to_string());
                    v.push(m.to_string());
                }
                if let Some(e) = effort {
                    v.push("--effort".to_string());
                    v.push(e.to_string());
                }
                v
            }
            AgentPreset::Codex => {
                let mut v = vec!["codex".to_string()];
                if let Some(m) = model {
                    v.push("-m".to_string());
                    v.push(m.to_string());
                }
                v
            }
            AgentPreset::OpenCode => vec!["opencode".to_string()],
            AgentPreset::Grok => vec!["grok".to_string()],
            AgentPreset::Antigravity => vec!["agy".to_string()],
            AgentPreset::KimiCode => vec!["kimi".to_string()],
            AgentPreset::Gemini => vec!["gemini".to_string()],
            AgentPreset::Aider => vec!["aider".to_string()],
            AgentPreset::Shell => {
                let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
                vec![sh]
            }
            AgentPreset::Custom(cmd) => vec!["/bin/sh".to_string(), "-c".to_string(), cmd.clone()],
            AgentPreset::PackAgent(_) => {
                let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
                vec![sh]
            }
        }
    }

    pub fn accent_hex(&self) -> &'static str {
        match self {
            AgentPreset::ClaudeCode => "#ff7850",
            AgentPreset::Codex => "#31ef54",
            AgentPreset::OpenCode => "#20c6eb",
            AgentPreset::Grok => "#d6d7d9",
            AgentPreset::Antigravity => "#4685fe",
            AgentPreset::KimiCode => "#8351fc",
            AgentPreset::Gemini => "#32affb",
            AgentPreset::Aider => "#febb34",
            AgentPreset::Shell => "#9ca3af",
            AgentPreset::Custom(_) => "#e043e3",
            AgentPreset::PackAgent(_) => "#0df1b7",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLifecycle {
    Draft,
    Running,
    SleepPending,
    Sleeping,
    Exited,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TurnState {
    #[default]
    Idle,
    Working,
    Waiting,
    NeedsApproval(String),
    Done,
    Failed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpTraceStep {
    pub kind: String,
    pub label: String,
    pub detail: Option<String>,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatProgressKind {
    Plain,
    Read { path: String },
    Ran { command: String, failed: Option<String> },
    Asked { peer: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatTraceStep {
    pub kind: ChatProgressKind,
    pub text: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatAttachment {
    pub name: String,
    pub stored_path: PathBuf,
    pub is_image: bool,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessageEntry {
    pub id: String,
    pub from_user: bool,
    pub text: String,
    pub workstream_id: Option<String>,
    pub trace_steps: Vec<ChatTraceStep>,
    pub attachments: Vec<ChatAttachment>,
    pub turn_open: bool,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalNodeData {
    pub preset: AgentPreset,
    pub role: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub account_label: Option<String>,
    pub cwd: PathBuf,
    pub orchestrator: bool,
    pub lead: bool,
    pub lifecycle: AgentLifecycle,
    pub turn_state: TurnState,
    pub chat_mode: bool,
    pub active_thread: ThreadColor,
    pub last_answered_thread: Option<ThreadColor>,
    pub threads: BTreeMap<ThreadColor, Vec<ChatMessageEntry>>,
    pub acp_mode: bool,
    pub acp_steps: Vec<AcpTraceStep>,
    pub changed_files: Vec<String>,
    pub recruited_by: Option<String>,
    pub peer_token: String,
    pub provider_session_id: Option<String>,
    pub active_workstream: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteNodeData {
    pub content: String,
    pub locked: bool,
    pub binder_id: Option<String>,
}

impl NoteNodeData {
    pub fn contains_flow_block(text: &str) -> bool {
        text.lines().any(|line| {
            let trimmed = line.trim();
            trimmed == "```flow" || trimmed.starts_with("```flow ")
        })
    }

    pub fn has_flow(&self) -> bool {
        Self::contains_flow_block(&self.content)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashedNote {
    pub node_id: String,
    pub title: String,
    pub content: String,
    pub deleted_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BinderNodeData {
    pub note_ids: Vec<String>,
    pub active_note_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortalSnapshotElement {
    pub ref_id: String,
    pub role: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub attrs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserPortalData {
    pub url: String,
    pub title: String,
    pub viewport_w: u32,
    pub viewport_h: u32,
    pub ua_preset: String,
    pub logs_capturing: bool,
    pub console_logs: Vec<String>,
    pub last_snapshot: Vec<PortalSnapshotElement>,
    pub last_screenshot: Option<PathBuf>,
    pub placed_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostedAppState {
    NotStarted,
    Starting,
    Running,
    Exited(i32),
    StoppedBySignal(i32),
    Failed(String),
}

impl HostedAppState {
    pub fn display(&self) -> String {
        match self {
            Self::NotStarted => "not started".to_string(),
            Self::Starting => "starting".to_string(),
            Self::Running => "running".to_string(),
            Self::Exited(c) => format!("exited with code {c}"),
            Self::StoppedBySignal(s) => format!("stopped by a signal ({s})"),
            Self::Failed(why) => format!("failed: {why}"),
        }
    }
}

/// Satin Decision `agent_pointer`: rounded paper-plane cursor in the agent's color with name tag,
/// remaining visible for 10 seconds (`pointer_gone_after = 10000ms`) after last agent action.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentPointerOverlay {
    pub agent_id: String,
    pub agent_name: String,
    pub color_hex: String,
    pub x: f32,
    pub y: f32,
    pub action_label: String,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostedAppData {
    pub program: String,
    pub args: Vec<String>,
    pub desktop_id: Option<String>,
    pub cwd: PathBuf,
    pub window_title: String,
    pub screen_w: u32,
    pub screen_h: u32,
    pub state: HostedAppState,
    pub pid: Option<u32>,
    pub last_snapshot: Vec<PortalSnapshotElement>,
    pub last_screenshot: Option<PathBuf>,
    pub agent_pointers: Vec<AgentPointerOverlay>,
    pub placed_by: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    Android,
    IosSimulator,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicePortalData {
    pub device_id: String,
    pub platform: DevicePlatform,
    pub model_name: String,
    pub os_version: String,
    pub screen_w: u32,
    pub screen_h: u32,
    pub booted: bool,
    pub booted_by_mao: bool,
    pub orientation: String,
    pub active_app: Option<String>,
    pub ax_agent_port: Option<u16>,
    pub last_snapshot: Vec<PortalSnapshotElement>,
    pub last_screenshot: Option<PathBuf>,
    pub placed_by: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTreeNodeData {
    pub root_subpath: String,
    pub show_hidden: bool,
    pub filter: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectFileNodeData {
    pub rel_path: String,
    pub scroll_line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewComment {
    pub id: String,
    pub file_path: String,
    pub line: usize,
    pub quote: String,
    pub comment: String,
    pub sent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangesNodeData {
    pub selected_file: Option<String>,
    pub commit_message: String,
    pub review_comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamNodeData {
    pub filter_workstream: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RectNodeData {
    pub subtitle: String,
    pub fill_alpha: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrokeNodeData {
    pub points: Vec<[f32; 2]>,
    pub stroke_width: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelNodeData {
    pub font_size: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextBlockNodeData {
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskState {
    Pending,
    Delivered,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskProgress {
    pub done: u32,
    pub total: u32,
    pub title: Option<String>,
    pub now: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: u64,
    pub canvas_id: String,
    pub layer_name: String,
    pub sender_id: String,
    pub sender_name: String,
    pub recipient_id: String,
    pub recipient_name: String,
    pub workstream_id: Option<String>,
    pub prompt: String,
    pub state: TaskState,
    pub waiting_for_wake: bool,
    pub progress: Option<TaskProgress>,
    pub allowed_outcomes: Vec<String>,
    pub chosen_outcome: Option<String>,
    pub flow_name: Option<String>,
    pub flow_run_id: Option<String>,
    pub flow_stage: Option<String>,
    pub result: Option<String>,
    pub result_unread: bool,
    pub pasted_to_pty: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkstreamStatus {
    InProgress,
    WaitingOnYou,
    WaitingOnAgent,
    Blocked,
    Done,
}

impl WorkstreamStatus {
    pub fn display(&self) -> &'static str {
        match self {
            Self::InProgress => "In progress",
            Self::WaitingOnYou => "Waiting on you",
            Self::WaitingOnAgent => "Waiting on agent",
            Self::Blocked => "Blocked",
            Self::Done => "Done",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamDecision {
    pub ask_id: String,
    pub question: String,
    pub answer: String,
    pub answered_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workstream {
    pub id: String, // e.g. "W1"
    pub title: String,
    pub owner_agent_id: Option<String>,
    pub status: WorkstreamStatus,
    pub summary: String,
    pub done_note: Option<String>,
    pub task_ids: Vec<u64>,
    pub decisions: Vec<WorkstreamDecision>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum PendingAskState {
    Open,
    Answered(String),
    Resolved(Option<String>),
    Withdrawn(String),
    Dismissed(Option<String>),
}

impl PendingAskState {
    pub fn is_open(&self) -> bool {
        matches!(self, PendingAskState::Open)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingAsk {
    pub id: String, // e.g. "P1"
    pub agent_id: String,
    pub agent_name: String,
    pub workstream_id: Option<String>,
    pub question: String,
    pub options: Vec<String>,
    pub is_decision: bool,
    pub is_blocking: bool,
    pub state: PendingAskState,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RoutineSchedule {
    Every { seconds: u64, spec: String },
    Daily { hhmm: String },
    Weekly { days: Vec<String>, hhmm: String },
    Once { datetime: String },
    GitHub {
        repo: String,
        event: String,
        cooldown_secs: u64,
        max_per_hour: u32,
    },
}

impl RoutineSchedule {
    pub fn summary(&self) -> String {
        match self {
            Self::Every { spec, .. } => format!("every {spec}"),
            Self::Daily { hhmm } => format!("daily at {hhmm}"),
            Self::Weekly { days, hhmm } => format!("weekly {}@{}", days.join(","), hhmm),
            Self::Once { datetime } => format!("once at {datetime}"),
            Self::GitHub { repo, event, .. } => format!("github {repo} on {event}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "target", rename_all = "snake_case")]
pub enum RoutineTarget {
    SelfTerminal(String),
    Terminal(String),
    Reminder,
    Flow(String),
    SpawnAgent(String),
    SleepAgents,
    WakeAgents,
}

impl RoutineTarget {
    pub fn summary(&self) -> String {
        match self {
            Self::SelfTerminal(t) => format!("self ({t})"),
            Self::Terminal(t) => format!("terminal \"{t}\""),
            Self::Reminder => "desktop reminder".to_string(),
            Self::Flow(f) => format!("flow \"{f}\""),
            Self::SpawnAgent(a) => format!("new agent ({a})"),
            Self::SleepAgents => "sleep canvas agents".to_string(),
            Self::WakeAgents => "wake canvas agents".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub command: String,
    pub schedule: RoutineSchedule,
    pub target: RoutineTarget,
    pub pre_run: Option<String>,
    pub max_count: Option<u32>,
    pub until_date: Option<String>,
    pub skip_if_busy: bool,
    pub notify: bool,
    pub enabled: bool,
    pub fire_count: u32,
    pub last_fired_at: Option<i64>,
    pub next_fire_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowStageVisit {
    pub stage: String,
    pub actor: String,
    pub outcome: Option<String>,
    pub summary: String,
    pub failed: bool,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowRunState {
    Running,
    NeedsPerson,
    Ended,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowRunRecord {
    pub run_id: String,
    pub flow_name: String,
    pub note_id: String,
    pub input: Option<String>,
    pub current_stage: String,
    pub current_task_id: Option<u64>,
    pub state: FlowRunState,
    pub error_message: Option<String>,
    pub person_prompt: Option<String>,
    pub person_outcomes: Vec<String>,
    pub arrow_counts: BTreeMap<String, u32>,
    pub stage_outputs: BTreeMap<String, String>,
    pub stage_outcomes: BTreeMap<String, String>,
    pub history: Vec<FlowStageVisit>,
    pub snapshot_markdown: String,
    pub started_by_person: bool,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleScope {
    Workspace,
    Global,
    BuiltIn,
    Pack(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleEntry {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub scope: RoleScope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackSource {
    pub id: String,
    pub name: String,
    pub url: String,
    pub enabled: bool,
    pub official: bool,
    pub last_refreshed: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledPack {
    pub id: String, // publisher/name
    pub version: String,
    pub source_id: String,
    pub local_path: PathBuf,
    pub sha256: String,
    pub has_unapproved_commands: bool,
    pub commands_approved: bool,
}
