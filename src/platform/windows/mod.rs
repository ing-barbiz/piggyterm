//! Windows.

pub mod credentials;
mod titlebar;

use std::collections::HashMap;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use alacritty_terminal::tty::{Pty, Shell};
use eframe::egui::Modifiers;
use russh::keys::agent::client::AgentClient;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub use titlebar::darken;

use crate::shell::Installed;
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

/// The device behind a serial port now, such as `\Device\USBSER000` for COM3. It changes when the device comes back,
/// as the old name is taken until the port is closed.
pub fn port_device(port: &str) -> Option<String> {
    let ports =
        winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(r"HARDWARE\DEVICEMAP\SERIALCOMM").ok()?;
    let mut devices = ports.enum_values().flatten();
    devices.find(|(_, value)| value.to_string().trim_matches('"').eq_ignore_ascii_case(port)).map(|(name, _)| name)
}

/// The shells installed here.
pub fn shells() -> Vec<Installed> {
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let system = folder("WINDIR").unwrap_or_else(|| r"C:\Windows".into()).join("System32");
    let programs = folder("ProgramFiles");
    let user = folder("LOCALAPPDATA").map(|dir| dir.join("Programs"));
    let git = |dir: &Option<PathBuf>| Some(dir.as_ref()?.join(r"Git\bin\bash.exe"));
    let git = [git(&programs), git(&user)].into_iter().flatten().find(|file| file.is_file());
    let all = [
        ("powershell", "Windows PowerShell", Some(system.join(r"WindowsPowerShell\v1.0\powershell.exe")), ""),
        ("pwsh", "PowerShell 7", programs.map(|dir| dir.join(r"PowerShell\7\pwsh.exe")), ""),
        ("cmd", "Command Prompt", Some(system.join("cmd.exe")), ""),
        ("git_bash", "Git Bash", git, "-li"),
        ("wsl", "WSL", Some(system.join("wsl.exe")), ""),
    ];
    let found = all.into_iter().filter_map(|(id, name, file, argument)| {
        let file = file.filter(|file| file.is_file())?;
        let arguments = Some(argument.to_owned()).filter(|a| !a.is_empty()).into_iter().collect();
        // The quotes are for the spaces, as Windows splits the line by itself.
        let program = Shell::new(format!("\"{}\"", file.display()), arguments);
        Some(Installed { id: id.into(), name: name.into(), program })
    });
    found.collect()
}

/// The shell of sessions that do not choose one.
pub fn default_shell() -> Option<Shell> {
    shells().into_iter().find(|s| s.id == "powershell").map(|s| s.program)
}

/// Windows closes the terminal together with its shell.
pub fn hang_up(_pty: &mut Pty) {}

pub fn shell_environment() -> HashMap<String, String> {
    HashMap::from([("COLORTERM".into(), "truecolor".into())])
}

/// The program to replace with a new version. The releases are for one kind of processor.
pub fn installed() -> Option<PathBuf> {
    std::env::current_exe().ok().filter(|_| cfg!(target_arch = "x86_64"))
}

pub fn start_installed(program: &Path) -> io::Result<()> {
    Command::new(program).spawn().map(drop)
}

/// The name of the file of a release, and the path of the program in it.
pub fn release_file(version: &str) -> String {
    format!("piggyterm-{version}-windows-x64.zip")
}

pub fn release_program(_version: &str) -> PathBuf {
    "piggyterm.exe".into()
}

pub fn unpack(archive: &Path, to: &Path) -> Command {
    let system = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("System32");
    let mut command = Command::new(system.join("tar.exe"));
    command.arg("-xf").arg(archive).arg("-C").arg(to).creation_flags(CREATE_NO_WINDOW);
    command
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
