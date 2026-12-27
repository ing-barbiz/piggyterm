//! What macOS and Linux have in common.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::{SystemTheme, ViewportCommand};
use russh::keys::agent::client::AgentClient;

use crate::ssh::Agent;

pub const AGENT_NOTE: &str = "Uses the keys in the SSH agent.";
pub const NO_AGENT: &str = "No SSH agent is running";
pub const LINE_END: &str = "\n";

/// Starts a program and leaves it running.
pub(super) fn start(command: &mut Command) -> io::Result<()> {
    let mut child = command.spawn()?;
    // Otherwise it would stay in the list of processes after its end.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Date and time, such as 2026-01-31 and 23:59:59.999.
pub fn local_time() -> (String, String) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let seconds = now.as_secs() as libc::time_t;
    // SAFETY: plain data that the system fills.
    let t = unsafe {
        let mut time = std::mem::zeroed();
        libc::localtime_r(&seconds, &mut time);
        time
    };
    let date = format!("{:04}-{:02}-{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday);
    (date, format!("{:02}:{:02}:{:02}.{:03}", t.tm_hour, t.tm_min, t.tm_sec, now.subsec_millis()))
}

/// The library of the SEGGER software installed in a folder.
pub(super) fn jlink_library_in(root: &str, file: &str) -> Option<PathBuf> {
    let root = Path::new(root);
    // A link to the version in use.
    let current = root.join("JLink").join(file);
    if current.is_file() {
        return Some(current);
    }
    let dirs = std::fs::read_dir(root).ok()?.filter_map(|e| Some(e.ok()?.path().join(file)));
    // The folder names end with the version.
    dirs.filter(|p| p.is_file()).max()
}

/// The SSH agents that are running.
pub async fn ssh_agents() -> Vec<Agent> {
    AgentClient::connect_env().await.map(|agent| agent.dynamic()).into_iter().collect()
}

/// The title bar follows the system otherwise.
pub fn darken(cc: &eframe::CreationContext) {
    cc.egui_ctx.send_viewport_cmd(ViewportCommand::SetTheme(SystemTheme::Dark));
}
