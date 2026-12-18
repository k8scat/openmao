pub mod browser;
pub mod desktop_app;
pub mod device;

use anyhow::{bail, Result};
use browser::BrowserController;
use desktop_app::DesktopAppController;
use device::DeviceController;
use openmao_protocol::model::{CanvasNode, NodeKind};
use std::path::Path;
use std::sync::Arc;

pub struct PortalManager {
    browser: BrowserController,
}

impl Default for PortalManager {
    fn default() -> Self {
        Self {
            browser: BrowserController::new(),
        }
    }
}

impl PortalManager {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn list_devices(&self) -> Result<String> {
        DeviceController::list_devices()
    }

    pub fn list_available_apps(&self) -> Result<String> {
        DesktopAppController::list_available_apps()
    }

    pub fn execute_portal_op(
        &self,
        verb: &str,
        node: &mut CanvasNode,
        args: &[String],
        caller_name: &str,
        caller_color: &str,
        project_dir: &Path,
    ) -> Result<String> {
        let nid = node.id.clone();
        match &mut node.kind {
            NodeKind::Portal(ref mut bp) => self.browser.execute(&nid, bp, verb, args),
            NodeKind::HostedApp(ref mut ap) => DesktopAppController::execute(
                &nid,
                ap,
                verb,
                args,
                caller_name,
                caller_color,
                project_dir,
            ),
            NodeKind::Device(ref mut dp) => DeviceController::execute(&nid, dp, verb, args),
            _ => bail!("node `{}` is not a portal", node.title),
        }
    }
}
