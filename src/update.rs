//! Looks for a newer version on GitHub, and installs it when the user asks.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::platform;

/// Leads to the page of the latest version, whose address ends with its number.
pub const PAGE: &str = "https://github.com/ing-barbiz/piggyterm/releases/latest";
const DOWNLOADS: &str = "https://github.com/ing-barbiz/piggyterm/releases/download";
const API: &str = "https://api.github.com/repos/ing-barbiz/piggyterm/releases/tags";
/// More than any release, so that a wrong answer cannot fill the memory.
const MAX_SIZE: u64 = 300 << 20;

/// Folders with this name, beside the program, hold the new version and then the previous one.
const FOLDER: &str = ".piggyterm-update-";
const PREVIOUS: &str = "previous";

/// What to replace, found at the start because the path of a running program changes when it is moved.
static INSTALLED: OnceLock<Option<PathBuf>> = OnceLock::new();
/// What to start once this program has ended.
static RESTART: OnceLock<PathBuf> = OnceLock::new();

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Latest,
    Available(String),
    /// With the percentage.
    Downloading(u8),
    /// The new version is in place, and starts the next time.
    Ready,
    /// The version is still available, but not from here.
    Failed(String, String),
}

/// The state of the search and of the download, which go on in the background.
#[derive(Clone, Default)]
pub struct Updates(Arc<Mutex<State>>);

impl Updates {
    pub fn state(&self) -> State {
        self.0.lock().unwrap().clone()
    }

    pub fn set(&self, state: State) {
        *self.0.lock().unwrap() = state;
    }

    /// True when a new search would lose what was done.
    pub fn started(&self) -> bool {
        matches!(self.state(), State::Downloading(_) | State::Ready)
    }

    /// Looks once. Without a network, or when GitHub does not answer, nothing happens.
    pub fn check(repaint: impl FnOnce() + Send + 'static) -> Self {
        let updates = Self::default();
        let result = updates.clone();
        std::thread::spawn(move || {
            if let Some(version) = latest().filter(|v| is_newer(v, env!("CARGO_PKG_VERSION"))) {
                result.set(State::Available(version));
                repaint();
            }
        });
        updates
    }

    /// Downloads a version and puts it in the place of this one, which keeps running.
    pub fn install(&self, version: String, repaint: impl Fn() + Send + 'static) {
        self.set(State::Downloading(0));
        let updates = self.clone();
        std::thread::spawn(move || {
            let progress = |percent| {
                if updates.state() != State::Downloading(percent) {
                    updates.set(State::Downloading(percent));
                    repaint();
                }
            };
            let installed = INSTALLED.get().and_then(Option::as_deref);
            let result = match installed {
                Some(installed) => replace(installed, &version, || download(&version, progress)),
                None => Err(io::Error::other("this copy does not come from the page of the releases")),
            };
            updates.set(match result {
                Ok(()) => State::Ready,
                Err(e) => State::Failed(version, e.to_string()),
            });
            repaint();
        });
    }
}

/// To call when the program starts.
pub fn prepare() {
    let installed = INSTALLED.get_or_init(platform::installed);
    if let Some(folder) = installed.as_ref().and_then(|path| path.parent()).map(Path::to_owned) {
        std::thread::spawn(move || {
            // The previous version may still be closing.
            for _ in 0..10 {
                if clean(&folder) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }
}

/// Starts the new version once this one has ended.
pub fn restart_at_end() {
    if let Some(Some(installed)) = INSTALLED.get() {
        let _ = RESTART.set(installed.clone());
    }
}

/// To call when the program ends.
pub fn finish() {
    if let Some(installed) = RESTART.get() {
        let _ = platform::start_installed(installed);
    }
}

fn agent(timeout: Duration, redirects: u32) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .user_agent("piggyterm")
        .https_only(true)
        .max_redirects(redirects)
        .max_redirects_will_error(redirects > 0)
        .build();
    config.into()
}

fn latest() -> Option<String> {
    // The address it leads to is all that is needed.
    let answer = agent(Duration::from_secs(20), 0).head(PAGE).call().ok()?;
    let address = answer.headers().get("location")?.to_str().ok()?;
    address.rsplit_once("/tag/v").map(|(_, version)| version.to_owned())
}

/// Only numbers and dots are accepted, so a version can be part of a path.
fn is_newer(version: &str, than: &str) -> bool {
    let parse = |text: &str| -> Option<Vec<u32>> { text.split('.').map(|n| n.parse().ok()).collect() };
    parse(version).zip(parse(than)).is_some_and(|(a, b)| a > b)
}

/// The file of a release for this system, checked against the digest that GitHub has for it.
fn download(version: &str, progress: impl Fn(u8)) -> io::Result<Vec<u8>> {
    #[derive(Deserialize)]
    struct Release {
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        digest: Option<String>,
    }

    let name = platform::release_file(version);
    let mut answer =
        agent(Duration::from_secs(20), 5).get(format!("{API}/v{version}")).call().map_err(io::Error::other)?;
    let release: Release = serde_json::from_str(&answer.body_mut().read_to_string().map_err(io::Error::other)?)?;
    let digest = release.assets.into_iter().find(|asset| asset.name == name).and_then(|asset| asset.digest);
    let digest = digest.ok_or_else(|| io::Error::other(format!("the release has no {name}")))?;

    let url = format!("{DOWNLOADS}/v{version}/{name}");
    let answer = agent(Duration::from_secs(15 * 60), 5).get(url).call().map_err(io::Error::other)?;
    let body = answer.into_body();
    let size = body.content_length().unwrap_or(0);
    let mut reader = body.into_reader().take(MAX_SIZE);
    let mut data = Vec::new();
    while reader.by_ref().take(64 << 10).read_to_end(&mut data)? > 0 {
        progress((data.len() as u64 * 100).checked_div(size).unwrap_or(0).min(100) as u8);
    }
    if !matches(&data, &digest) {
        return Err(io::Error::other("the downloaded file is damaged"));
    }
    Ok(data)
}

fn matches(data: &[u8], digest: &str) -> bool {
    let found: String = Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect();
    digest.strip_prefix("sha256:").is_some_and(|expected| expected.eq_ignore_ascii_case(&found))
}

/// Puts the program of a release in the place of the installed one. If something fails, the installed one stays.
fn replace(installed: &Path, version: &str, archive: impl FnOnce() -> io::Result<Vec<u8>>) -> io::Result<()> {
    let parent = installed.parent().ok_or(io::ErrorKind::NotFound)?;
    let folder = parent.join(format!("{FOLDER}{}", std::process::id()));
    // Before the download, to know at once whether the place can be written.
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir(&folder)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot write in {}: {e}", parent.display())))?;
    let result = (|| {
        let file = folder.join(platform::release_file(version));
        fs::write(&file, archive()?)?;
        let output = platform::unpack(&file, &folder).output()?;
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(io::Error::other(format!("cannot extract the file: {error}")));
        }
        fs::remove_file(&file)?;
        let new = folder.join(platform::release_program(version));
        if !new.exists() {
            return Err(io::Error::other("the program is not in the file"));
        }
        let previous = folder.join(PREVIOUS);
        rename(installed, &previous)?;
        rename(&new, installed).inspect_err(|_| {
            let _ = rename(&previous, installed);
        })
    })();
    // The previous version is still running, so it is deleted at the next start. It is there also if it could not
    // go back to its place, and then it must stay.
    if result.is_err() && !folder.join(PREVIOUS).exists() {
        let _ = fs::remove_dir_all(&folder);
    }
    result
}

/// An antivirus may hold a new file for a moment.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..10 {
        match fs::rename(from, to) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(32) => {
                std::thread::sleep(Duration::from_millis(300));
            }
            result => return result,
        }
    }
    fs::rename(from, to)
}

/// Deletes the previous versions, and tells whether none is left. Folders without one belong to a running update.
fn clean(folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else { return true };
    let mut done = true;
    for path in entries.flatten().map(|entry| entry.path()) {
        let ours = path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(FOLDER));
        if ours && path.join(PREVIOUS).exists() {
            done &= fs::remove_dir_all(path).is_ok();
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    /// An empty folder, and the path of a program or app in it that contains "old".
    fn installed(test: &str) -> (PathBuf, PathBuf) {
        let folder = std::env::temp_dir().join(format!("piggyterm-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let program = platform::release_program("0.0.0");
        let installed = folder.join("place").join(program.file_name().unwrap());
        write_program(&installed, "old");
        (folder, installed)
    }

    /// Apps of macOS are folders.
    fn write_program(path: &Path, text: &str) {
        let file = content(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn content(path: &Path) -> PathBuf {
        if cfg!(target_os = "macos") { path.join("Contents/MacOS/piggyterm") } else { path.to_owned() }
    }

    fn text(path: &Path) -> String {
        fs::read_to_string(content(path)).unwrap()
    }

    fn release(folder: &Path, version: &str) -> Vec<u8> {
        let files = folder.join("files");
        let program = platform::release_program(version);
        write_program(&files.join(&program), "new");
        let first = program.components().next().unwrap();
        let file = folder.join(platform::release_file(version));
        let tar = if cfg!(windows) { r"C:\Windows\System32\tar.exe" } else { "tar" };
        // The format depends on the name of the file.
        let status = Command::new(tar).arg("-acf").arg(&file).arg("-C").arg(&files).arg(first).status().unwrap();
        assert!(status.success());
        fs::read(file).unwrap()
    }

    fn entries(folder: &Path) -> usize {
        fs::read_dir(folder).unwrap().count()
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("1.0.0", "0.9.3"));
        assert!(!is_newer("0.5.1", "0.5.1"));
        assert!(!is_newer("0.5.0", "0.5.1"));
        assert!(!is_newer("0.6.0-beta", "0.5.1"));
        assert!(!is_newer("9/../..", "0.5.1"));
    }

    #[test]
    fn a_damaged_file_is_noticed() {
        let digest = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(matches(b"abc", digest));
        assert!(!matches(b"abd", digest));
        assert!(!matches(b"abc", "sha256:"));
        assert!(!matches(b"abc", &digest[7..]));
    }

    #[test]
    fn the_new_version_takes_the_place_of_the_old_one() {
        let (folder, installed) = installed("replace");
        let archive = release(&folder, "9.8.7");
        replace(&installed, "9.8.7", || Ok(archive)).unwrap();
        assert_eq!(text(&installed), "new");
        let place = installed.parent().unwrap();
        assert_eq!(entries(place), 2);
        assert!(clean(place));
        assert_eq!((entries(place), text(&installed).as_str()), (1, "new"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_old_version_stays_when_the_update_fails() {
        let (folder, installed) = installed("failure");
        let other = release(&folder, "9.8.7").split_off(20);
        let results = [
            replace(&installed, "9.8.7", || Err(io::Error::other("no network"))),
            replace(&installed, "9.8.7", || Ok(other)),
        ];
        assert!(results.iter().all(Result::is_err), "{results:?}");
        assert_eq!((entries(installed.parent().unwrap()), text(&installed).as_str()), (1, "old"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_running_update_is_not_cleaned() {
        let (folder, installed) = installed("clean");
        let place = installed.parent().unwrap();
        fs::create_dir(place.join(format!("{FOLDER}1"))).unwrap();
        assert!(clean(place));
        assert_eq!(entries(place), 2);
        fs::remove_dir_all(folder).unwrap();
    }

    /// Needs the network: `cargo test -- --ignored github`.
    #[test]
    #[ignore]
    fn github_tells_the_latest_version() {
        let version = latest().unwrap();
        assert!(is_newer(&version, "0.5.0"), "{version}");
    }

    /// Needs the network: `cargo test -- --ignored github`.
    #[test]
    #[ignore]
    fn the_latest_version_of_github_is_installed() {
        let (folder, installed) = installed("github");
        let version = latest().unwrap();
        let last = std::cell::Cell::new(0);
        replace(&installed, &version, || download(&version, |percent| last.set(percent))).unwrap();
        assert_eq!(last.get(), 100);
        assert!(fs::metadata(content(&installed)).unwrap().len() > 10 << 20);
        fs::remove_dir_all(folder).unwrap();
    }
}
