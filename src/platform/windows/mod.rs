//! Windows.

pub mod credentials;
mod titlebar;

use std::collections::HashMap;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use alacritty_terminal::tty::Shell;
use eframe::egui::Modifiers;
use russh::keys::agent::client::AgentClient;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

pub use titlebar::darken;

use crate::ssh::Agent;

/// The keys of the shortcuts, which leave Ctrl alone to the terminal.
pub const SHORTCUT: Modifiers = Modifiers { ctrl: true, shift: true, ..Modifiers::NONE };
pub const SHORTCUT_NAME: &str = "Ctrl+Shift+";
/// Ctrl+C both copies and interrupts, depending on the selection.
pub const COPY_INTERRUPTS: bool = true;
pub const SECRET_STORE: &str = "Windows Credential Manager";
pub const SERIAL_PORT_HINT: &str = "COM3";
pub const AGENT_NOTE: &str = "Uses the keys in the OpenSSH agent or in Pageant.";
pub const NO_AGENT: &str = "No SSH agent is running. Start the OpenSSH agent or Pageant";
pub const LINE_END: &str = "\r\n";

/// Where collections, settings and logs are.
pub fn data_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("piggyterm"))
}

pub fn show_folder(dir: &Path) -> io::Result<()> {
    Command::new("explorer").arg(dir).spawn().map(drop)
}

/// Opens the folder of a file, with the file selected.
pub fn show_file(file: &Path) -> io::Result<()> {
    // Explorer wants the quotes around the path only.
    Command::new("explorer").raw_arg(format!("/select,\"{}\"", file.display())).spawn().map(drop)
}

/// The proportional and the monospace font.
pub fn fonts() -> [PathBuf; 2] {
    let dir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    [dir.join("segoeui.ttf"), dir.join("consola.ttf")]
}

/// Date and time, such as 2026-01-31 and 23:59:59.999.
pub fn local_time() -> (String, String) {
    // SAFETY: plain data that Windows fills.
    let t = unsafe {
        let mut time = std::mem::zeroed();
        GetLocalTime(&mut time);
        time
    };
    let date = format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay);
    (date, format!("{:02}:{:02}:{:02}.{:03}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds))
}

/// The shells installed here: a name and the command that starts them.
pub fn shells() -> Vec<(String, String)> {
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let system = folder("WINDIR").unwrap_or_else(|| r"C:\Windows".into()).join("System32");
    let programs = folder("ProgramFiles");
    let mut shells = vec![
        ("Windows PowerShell".to_owned(), "powershell.exe".to_owned()),
        ("Command Prompt".into(), "cmd.exe".into()),
    ];
    if programs.as_ref().is_some_and(|dir| dir.join(r"PowerShell\7\pwsh.exe").is_file()) {
        shells.insert(0, ("PowerShell 7".into(), "pwsh.exe".into()));
    }
    let git = [programs, folder("LOCALAPPDATA").map(|dir| dir.join("Programs"))];
    let git = git.into_iter().flatten().map(|dir| dir.join(r"Git\bin\bash.exe")).find(|file| file.is_file());
    if let Some(bash) = git {
        shells.push(("Git Bash".into(), format!("\"{}\" -li", bash.display())));
    }
    if system.join("wsl.exe").is_file() {
        shells.push(("WSL".into(), "wsl.exe".into()));
    }
    shells
}

/// What starts a shell. Windows splits the command by itself.
pub fn shell_command(command: &str) -> Option<Shell> {
    let command = if command.is_empty() { "powershell.exe" } else { command };
    Some(Shell::new(command.to_owned(), Vec::new()))
}

pub fn shell_environment() -> HashMap<String, String> {
    HashMap::from([("COLORTERM".into(), "truecolor".into())])
}

/// The library of the installed SEGGER software.
pub fn jlink_library() -> Option<PathBuf> {
    const FILE: &str = "JLink_x64.dll";
    let registered = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\SEGGER\J-Link")
        .and_then(|key| key.get_value::<String, _>("InstallPath"))
        .map(|dir| PathBuf::from(dir).join(FILE));
    if let Some(path) = registered.ok().filter(|p| p.is_file()) {
        return Some(path);
    }
    let root = PathBuf::from(std::env::var_os("ProgramFiles")?).join("SEGGER");
    let dirs = std::fs::read_dir(root).ok()?.filter_map(|e| Some(e.ok()?.path().join(FILE)));
    // The folder names end with the version.
    dirs.filter(|p| p.is_file()).max()
}

/// The SSH agents that are running.
pub async fn ssh_agents() -> Vec<Agent> {
    let mut agents: Vec<Agent> = Vec::new();
    if let Ok(agent) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        agents.push(agent.dynamic());
    }
    if let Ok(agent) = AgentClient::connect_pageant().await {
        agents.push(agent.dynamic());
    }
    agents
}
