//! Linux.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::Modifiers;

pub use super::unix::*;

/// The keys of the shortcuts, which leave Ctrl alone to the terminal.
pub const SHORTCUT: Modifiers = Modifiers { ctrl: true, shift: true, ..Modifiers::NONE };
pub const SHORTCUT_NAME: &str = "Ctrl+Shift+";
/// Ctrl+C both copies and interrupts, depending on the selection.
pub const COPY_INTERRUPTS: bool = true;
pub const SECRET_STORE: &str = "the system keyring";
pub const SERIAL_PORT_HINT: &str = "/dev/ttyUSB0";

/// Where collections, settings and logs are.
pub fn data_dir() -> Option<PathBuf> {
    // The specification ignores relative paths.
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    Some(config.or_else(|| Some(std::env::home_dir()?.join(".config")))?.join("piggyterm"))
}

pub fn show_folder(dir: &Path) -> io::Result<()> {
    start(Command::new("xdg-open").arg(dir))
}

/// Opens the folder of a file. Selecting the file is not possible everywhere.
pub fn show_file(file: &Path) -> io::Result<()> {
    show_folder(file.parent().unwrap_or(file))
}

/// None is on every distribution, so the ones of egui are used.
pub fn fonts() -> [PathBuf; 0] {
    []
}

pub fn jlink_library() -> Option<PathBuf> {
    jlink_library_in("/opt/SEGGER", "libjlinkarm.so")
}

/// Passwords in the keyring of the desktop, such as GNOME Keyring or KWallet.
pub mod credentials {
    use std::collections::HashMap;
    use std::io;

    use secret_service::blocking::{Item, SecretService};
    use secret_service::{EncryptionType, Error};

    fn connect() -> Result<SecretService<'static>, Error> {
        SecretService::connect(EncryptionType::Dh)
    }

    fn attributes(name: &str) -> HashMap<&str, &str> {
        HashMap::from([("application", "piggyterm"), ("name", name)])
    }

    /// Unlocking may ask the user for the password of the keyring.
    fn find<'a>(service: &'a SecretService<'_>, name: &str) -> Result<Vec<Item<'a>>, Error> {
        let found = service.search_items(attributes(name))?;
        for item in &found.locked {
            item.unlock()?;
        }
        Ok(found.unlocked.into_iter().chain(found.locked).collect())
    }

    pub fn read(name: &str) -> Option<String> {
        let service = connect().ok()?;
        let secret = find(&service, name).ok()?.first()?.get_secret().ok()?;
        String::from_utf8(secret).ok()
    }

    pub fn write(name: &str, secret: &str) -> io::Result<()> {
        let save = || {
            let service = connect()?;
            let collection = service.get_default_collection()?;
            collection.unlock()?;
            collection.create_item(name, attributes(name), secret.as_bytes(), true, "text/plain")?;
            Ok::<_, Error>(())
        };
        save().map_err(io::Error::other)
    }

    pub fn delete(name: &str) -> io::Result<()> {
        let remove = || {
            let service = connect()?;
            find(&service, name)?.iter().try_for_each(Item::delete)
        };
        remove().map_err(io::Error::other)
    }
}
