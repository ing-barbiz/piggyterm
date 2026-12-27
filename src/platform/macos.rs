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
