//! Log files: what a session receives, one timestamp per line, without colors.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use alacritty_terminal::vte::{Parser, Perform};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

/// Longer lines are split, so that binary data cannot fill the memory.
const LONGEST_LINE: usize = 64 * 1024;

/// Where a session is logged. Every day has its own file.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub dir: PathBuf,
    pub name: String,
}

impl Target {
    pub fn new(root: &Path, collection: &str, session: &str) -> Self {
        Self { dir: root.join(file_name(collection)), name: file_name(session) }
    }

    /// Today's file.
    pub fn file(&self) -> PathBuf {
        self.file_of(&now().0)
    }

    fn file_of(&self, date: &str) -> PathBuf {
        self.dir.join(format!("{} {date}.log", self.name))
    }
}

/// Session names can have characters that files cannot.
fn file_name(name: &str) -> String {
    let clean = |c: char| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c };
    let name: String = name.chars().map(clean).take(100).collect();
    let name = name.trim().trim_matches('.');
    if name.is_empty() { "session".into() } else { name.into() }
}

/// Local date and time.
fn now() -> (String, String) {
    // SAFETY: plain data that Windows fills.
    let t = unsafe {
        let mut time = std::mem::zeroed();
        GetLocalTime(&mut time);
        time
    };
    let date = format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay);
    (date, format!("{:02}:{:02}:{:02}.{:03}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds))
}

pub struct Log {
    parser: Parser,
    lines: Lines,
}

impl Log {
    pub fn new(target: Target) -> Self {
        Self { parser: Parser::new(), lines: Lines { target, ..Default::default() } }
    }

    pub fn target(&self) -> &Target {
        &self.lines.target
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.lines, bytes);
    }

    /// Writes a line about the session itself.
    pub fn event(&mut self, text: &str) {
        self.lines.end_partial();
        self.lines.start = Some(now());
        self.lines.text = format!("--- {text} ---");
        self.lines.end();
    }

    /// The reason why the log stopped, once.
    pub fn take_error(&mut self) -> Option<String> {
        self.lines.error.take()
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        self.lines.end_partial();
    }
}

impl Default for Target {
    fn default() -> Self {
        Self { dir: PathBuf::new(), name: String::new() }
    }
}

#[derive(Default)]
struct Lines {
    target: Target,
    /// The open file and its date.
    file: Option<(String, File)>,
    text: String,
    /// When the first character of the line came.
    start: Option<(String, String)>,
    /// A carriage return came: what follows is a new line, unless it is a line feed.
    returned: bool,
    failed: bool,
    error: Option<String>,
}

impl Lines {
    fn end_partial(&mut self) {
        if !self.text.is_empty() {
            self.end();
        }
        self.returned = false;
    }

    fn end(&mut self) {
        let (date, time) = self.start.take().unwrap_or_else(now);
        let line = format!("{date} {time}  {}\r\n", self.text);
        self.text.clear();
        self.returned = false;
        if self.failed {
            return;
        }
        if let Err(e) = self.write(date, &line) {
            self.failed = true;
            self.file = None;
            self.error = Some(format!("Logging of {} stopped: {e}", self.target.name));
        }
    }

    fn write(&mut self, date: String, line: &str) -> io::Result<()> {
        if self.file.as_ref().is_none_or(|(open, _)| *open != date) {
            std::fs::create_dir_all(&self.target.dir)?;
            let file = OpenOptions::new().create(true).append(true).open(self.target.file_of(&date))?;
            self.file = Some((date, file));
        }
        self.file.as_mut().unwrap().1.write_all(line.as_bytes())
    }
}

impl Perform for Lines {
    fn print(&mut self, c: char) {
        if self.returned {
            self.end_partial();
        }
        self.start.get_or_insert_with(now);
        self.text.push(c);
        if self.text.len() >= LONGEST_LINE {
            self.end();
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.end(),
            b'\r' => self.returned = true,
            b'\t' => self.print('\t'),
            // Backspace, when a shell corrects what was typed.
            8 => drop(self.text.pop()),
            _ => {}
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::storage::tests::TempDir;

    /// The lines of a log, after checking and removing the timestamps.
    pub fn read(target: &Target) -> Vec<String> {
        let text = std::fs::read_to_string(target.file()).unwrap_or_default();
        let line = |line: &str| {
            let (time, text) = line.split_at(25);
            let shape: String = time.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
            assert_eq!(shape, "0000-00-00 00:00:00.000  ");
            text.to_owned()
        };
        text.lines().map(line).collect()
    }

    #[test]
    fn lines_get_timestamps_and_lose_colors() {
        let dir = TempDir::new();
        let target = Target::new(&dir.0, "Lab", "localhost:19021");
        let mut log = Log::new(target.clone());
        log.event("Connected");
        log.feed(b"\x1b[32m[I]\x1b[0m boot\r\n\r\ntemp \xc3");
        log.feed(b"\xa8 ok\n10%\r20%\rlx\x08s\n\x1b[3");
        log.feed(b"1mpartial");
        assert_eq!(read(&target), ["--- Connected ---", "[I] boot", "", "temp è ok", "10%", "20%", "ls"]);
        drop(log);
        // Later logs of the same day go on in the same file.
        Log::new(target.clone()).event("Connected");
        assert_eq!(read(&target)[7..], ["partial", "--- Connected ---"]);
        assert!(target.file().starts_with(dir.0.join("Lab")));
    }

    #[test]
    fn names_become_valid_files() {
        assert_eq!(file_name("../a:b\\c"), "_a_b_c");
        assert_eq!(file_name(" .. "), "session");
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_reported_once() {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("Lab"), "a file, not a folder").unwrap();
        let mut log = Log::new(Target::new(&dir.0, "Lab", "uart"));
        log.feed(b"one\ntwo\n");
        assert!(log.take_error().unwrap().contains("uart"));
        log.feed(b"three\n");
        assert_eq!(log.take_error(), None);
    }
}
