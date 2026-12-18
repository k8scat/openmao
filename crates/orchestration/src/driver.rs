use anyhow::Result;
use openmao_protocol::model::{CanvasNode, TerminalNodeData};
use std::path::Path;

pub struct SpawnTerminalSpec {
    pub node_id: String,
    pub node_title: String,
    pub workspace_name: String,
    pub canvas_id: String,
    pub canvas_name: String,
    pub layer_name: String,
    pub layer_path: std::path::PathBuf,
    pub port_base: u16,
    pub data: TerminalNodeData,
    pub role_prompt: Option<String>,
}

/// Pluggable runtime driver implemented by `openmao-pty` + `openmao-portals` in the app/server.
pub trait RuntimeDriver: Send + Sync {
    fn spawn_terminal(&self, spec: SpawnTerminalSpec) -> Result<()>;
    fn stop_terminal(&self, node_id: &str) -> Result<()>;
    fn paste_frame(&self, node_id: &str, text: &str) -> Result<()>;
    fn write_raw(&self, node_id: &str, bytes: &[u8]) -> Result<()>;
    fn read_screen(&self, node_id: &str) -> Result<String>;
    fn is_terminal_alive(&self, node_id: &str) -> bool;

    fn list_devices(&self) -> Result<String>;
    fn list_available_apps(&self) -> Result<String>;
    fn portal_op(
        &self,
        verb: &str,
        node: &mut CanvasNode,
        args: &[String],
        caller_name: &str,
        caller_color: &str,
        project_dir: &Path,
    ) -> Result<String>;

    fn notify_desktop(&self, title: &str, body: &str);
}

pub struct NoopRuntimeDriver;

impl RuntimeDriver for NoopRuntimeDriver {
    fn spawn_terminal(&self, _spec: SpawnTerminalSpec) -> Result<()> {
        Ok(())
    }
    fn stop_terminal(&self, _node_id: &str) -> Result<()> {
        Ok(())
    }
    fn paste_frame(&self, _node_id: &str, _text: &str) -> Result<()> {
        Ok(())
    }
    fn write_raw(&self, _node_id: &str, _bytes: &[u8]) -> Result<()> {
        Ok(())
    }
    fn read_screen(&self, _node_id: &str) -> Result<String> {
        Ok(String::from("(terminal buffer empty)"))
    }
    fn is_terminal_alive(&self, _node_id: &str) -> bool {
        false
    }
    fn list_devices(&self) -> Result<String> {
        Ok(String::from("No devices detected."))
    }
    fn list_available_apps(&self) -> Result<String> {
        Ok(String::from("No desktop apps listed."))
    }
    fn portal_op(
        &self,
        verb: &str,
        _node: &mut CanvasNode,
        _args: &[String],
        _caller_name: &str,
        _caller_color: &str,
        _project_dir: &Path,
    ) -> Result<String> {
        Ok(format!("ok ({verb})"))
    }
    fn notify_desktop(&self, _title: &str, _body: &str) {}
}
