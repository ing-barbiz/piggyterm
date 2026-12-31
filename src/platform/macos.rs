//! macOS.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::Modifiers;

pub use super::unix::*;

/// Command, which terminals never receive.
pub const SHORTCUT: Modifiers = Modifiers::COMMAND;
pub const SHORTCUT_NAME: &str = "Cmd+";
/// Cmd+C copies, and Ctrl+C interrupts.
pub const COPY_INTERRUPTS: bool = false;
pub const SECRET_STORE: &str = "the Keychain";
pub const SERIAL_PORT_HINT: &str = "/dev/cu.usbserial";

/// Where collections, settings and logs are.
pub fn data_dir() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library/Application Support/piggyterm"))
}

pub fn show_folder(dir: &Path) -> io::Result<()> {
    start(Command::new("open").arg(dir))
}

/// Opens the folder of a file, with the file selected.
pub fn show_file(file: &Path) -> io::Result<()> {
    start(Command::new("open").arg("-R").arg(file))
}

/// The proportional and the monospace font.
pub fn fonts() -> [PathBuf; 2] {
    ["/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/Menlo.ttc"].map(PathBuf::from)
}

pub fn jlink_library() -> Option<PathBuf> {
    jlink_library_in("/Applications/SEGGER", "libjlinkarm.dylib")
}

/// The app to replace with a new version. The releases are for one kind of processor.
pub fn installed() -> Option<PathBuf> {
    let program = std::env::current_exe().ok().filter(|_| cfg!(target_arch = "aarch64"))?;
    // piggyterm.app/Contents/MacOS/piggyterm
    program.ancestors().nth(3).filter(|app| app.extension().is_some_and(|e| e == "app")).map(Path::to_owned)
}

pub fn start_installed(app: &Path) -> io::Result<()> {
    // Without -n, it would only show the one that is closing.
    start(Command::new("open").arg("-n").arg(app))
}

/// The name of the file of a release, and the path of the app in it.
pub fn release_file(version: &str) -> String {
    format!("piggyterm-{version}-macos-arm64.zip")
}

pub fn release_program(_version: &str) -> PathBuf {
    "piggyterm.app".into()
}

/// Keeps the signature valid, unlike other programs.
pub fn unpack(archive: &Path, to: &Path) -> Command {
    let mut command = Command::new("/usr/bin/ditto");
    command.arg("-xk").arg(archive).arg(to);
    command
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
