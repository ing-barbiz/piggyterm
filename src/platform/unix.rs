//! What macOS and Linux have in common.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use alacritty_terminal::tty::{EventedReadWrite, Pty, Shell};
use eframe::egui::{SystemTheme, ViewportCommand};
use russh::keys::agent::client::AgentClient;

use crate::shell::Installed;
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

/// Here reading from a port tells when its device is gone.
pub fn port_device(_port: &str) -> Option<String> {
    None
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

/// The shells installed here.
pub fn shells() -> Vec<Installed> {
    let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let mut shells: Vec<Installed> = Vec::new();
    for path in listed.lines().map(str::trim).chain(["/bin/sh"]) {
        let name = path.rsplit('/').next().unwrap_or(path);
        // The same shell is often in two folders.
        if path.starts_with('/') && Path::new(path).is_file() && !shells.iter().any(|s| s.id == name) {
            // On macOS, only a login shell knows where the installed programs are.
            let arguments = if cfg!(target_os = "macos") { vec!["-l".into()] } else { Vec::new() };
            let program = Shell::new(path.to_owned(), arguments);
            shells.push(Installed { id: name.into(), name: name.into(), program });
        }
    }
    shells
}

/// The shell of sessions that do not choose one. `None` is the one of the user.
pub fn default_shell() -> Option<Shell> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    // Otherwise it would start through `login`, which can stay open when it is closed while it starts.
    let program = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    Some(Shell::new(program, vec!["-l".into()]))
}

/// Closes the terminal of a shell. On macOS, a program that ends waits for its last output to be read, and without
/// this nobody would read it.
pub fn hang_up(pty: &mut Pty) {
    if let Ok(nothing) = File::open("/dev/null") {
        *pty.reader() = nothing;
    }
}

pub fn shell_environment() -> HashMap<String, String> {
    let mut environment =
        HashMap::from([("TERM".into(), "xterm-256color".into()), ("COLORTERM".into(), "truecolor".into())]);
    // Apps of macOS have no language, and without one the shells show only ASCII.
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if cfg!(target_os = "macos") && !["LC_ALL", "LC_CTYPE", "LANG"].into_iter().any(set) {
        environment.insert("LC_CTYPE".into(), "UTF-8".into());
    }
    environment
}

/// The SSH agents that are running.
pub async fn ssh_agents() -> Vec<Agent> {
    AgentClient::connect_env().await.map(|agent| agent.dynamic()).into_iter().collect()
}

/// The title bar follows the system otherwise.
pub fn darken(cc: &eframe::CreationContext) {
    cc.egui_ctx.send_viewport_cmd(ViewportCommand::SetTheme(SystemTheme::Dark));
}
