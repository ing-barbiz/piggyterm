//! macOS.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::{Modifiers, SystemTheme, ViewportCommand};
use russh::keys::agent::client::AgentClient;

use crate::ssh::Agent;

/// Command, which terminals never receive.
pub const SHORTCUT: Modifiers = Modifiers::COMMAND;
pub const SHORTCUT_NAME: &str = "Cmd+";
/// Cmd+C copies, and Ctrl+C interrupts.
pub const COPY_INTERRUPTS: bool = false;
pub const SECRET_STORE: &str = "the Keychain";
pub const SERIAL_PORT_HINT: &str = "/dev/cu.usbserial";
pub const AGENT_NOTE: &str = "Uses the keys in the SSH agent.";
pub const NO_AGENT: &str = "No SSH agent is running";
pub const LINE_END: &str = "\n";

/// Where collections, settings and logs are.
pub fn data_dir() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library/Application Support/piggyterm"))
}

pub fn show_folder(dir: &Path) -> io::Result<()> {
    Command::new("open").arg(dir).spawn().map(drop)
}

/// Opens the folder of a file, with the file selected.
pub fn show_file(file: &Path) -> io::Result<()> {
    Command::new("open").arg("-R").arg(file).spawn().map(drop)
}

/// The proportional and the monospace font.
pub fn fonts() -> [PathBuf; 2] {
    ["/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/Menlo.ttc"].map(PathBuf::from)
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

/// The library of the installed SEGGER software.
pub fn jlink_library() -> Option<PathBuf> {
    const FILE: &str = "libjlinkarm.dylib";
    let root = Path::new("/Applications/SEGGER");
    // A link to the version in use.
    let current = root.join("JLink").join(FILE);
    if current.is_file() {
        return Some(current);
    }
    let dirs = std::fs::read_dir(root).ok()?.filter_map(|e| Some(e.ok()?.path().join(FILE)));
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

/// Passwords in the Keychain of the user.
pub mod credentials {
    use std::io;

    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    const ACCOUNT: &str = "piggyterm";
    const NOT_FOUND: i32 = -25300;

    pub fn read(name: &str) -> Option<String> {
        String::from_utf8(get_generic_password(name, ACCOUNT).ok()?).ok()
    }

    pub fn write(name: &str, secret: &str) -> io::Result<()> {
        set_generic_password(name, ACCOUNT, secret.as_bytes()).map_err(io::Error::other)
    }

    pub fn delete(name: &str) -> io::Result<()> {
        match delete_generic_password(name, ACCOUNT) {
            Err(e) if e.code() != NOT_FOUND => Err(io::Error::other(e)),
            _ => Ok(()),
        }
    }
}
