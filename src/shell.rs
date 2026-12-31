//! Shells of this PC.

use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{self, EventedPty, EventedReadWrite, Options, Pty};

use crate::connection::{Halt, Port};
use crate::platform;

const IDLE: Duration = Duration::from_millis(5);
/// The last output can come just after the end of the shell.
const LAST_OUTPUT: Duration = Duration::from_millis(150);

/// A shell found on this PC.
pub struct Installed {
    /// How collections call it.
    pub id: String,
    pub name: String,
    pub program: tty::Shell,
}

/// Collections can be shared, so this names one of the installed shells and never a program to run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellConfig {
    /// The `id` of an installed one. Empty for the usual shell of the system.
    pub shell: String,
    /// Where it starts. Empty for the home folder.
    pub folder: String,
}

impl ShellConfig {
    pub fn default_name(&self) -> String {
        if self.shell.is_empty() { "Shell".into() } else { self.shell.clone() }
    }

    pub fn summary(&self) -> String {
        let name = if self.shell.is_empty() { "Default shell" } else { &self.shell };
        if self.folder.is_empty() { name.into() } else { format!("{name} · {}", self.folder) }
    }

    fn folder(&self) -> PathBuf {
        let home = std::env::home_dir().unwrap_or_default();
        match self.folder.strip_prefix('~') {
            Some(rest) => home.join(rest.trim_start_matches(['/', '\\'])),
            None => home.join(&self.folder),
        }
    }

    pub fn open(&self) -> io::Result<Box<dyn Port>> {
        let shell = if self.shell.is_empty() {
            platform::default_shell()
        } else {
            let found = platform::shells().into_iter().find(|s| s.id == self.shell);
            Some(found.ok_or_else(|| stop(format!("The shell {} is not installed", self.shell)))?.program)
        };
        let folder = self.folder();
        if !folder.is_dir() {
            return Err(stop(format!("The folder {} does not exist", folder.display())));
        }
        let options = Options {
            shell,
            working_directory: Some(folder),
            env: platform::shell_environment(),
            ..Default::default()
        };
        // The real size follows right after opening.
        let pty =
            tty::new(&options, window_size(80, 24), 0).map_err(|e| stop(format!("Cannot start the shell: {e}")))?;
        Ok(Box::new(ShellPort { pty, exited: None }))
    }
}

/// Trying again would not help, and a shell that ended is not started again by itself.
fn stop(message: impl Into<String>) -> io::Error {
    Halt { message: message.into(), ask: None }.into()
}

fn window_size(columns: usize, lines: usize) -> WindowSize {
    let cells = |n: usize| n.clamp(1, 1000) as u16;
    WindowSize { num_cols: cells(columns), num_lines: cells(lines), cell_width: 1, cell_height: 1 }
}

/// Dropping it ends the shell.
struct ShellPort {
    pty: Pty,
    exited: Option<Instant>,
}

impl Drop for ShellPort {
    fn drop(&mut self) {
        platform::hang_up(&mut self.pty);
    }
}

impl Port for ShellPort {
    fn resize(&mut self, columns: usize, lines: usize) {
        self.pty.on_resize(window_size(columns, lines));
    }
}

impl Read for ShellPort {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // Systems tell in different ways that there is nothing to read, or that the shell ended.
        if let Ok(n @ 1..) = self.pty.reader().read(buffer) {
            return Ok(n);
        }
        match self.exited {
            None => self.exited = self.pty.next_child_event().map(|_| Instant::now()),
            Some(end) if end.elapsed() > LAST_OUTPUT => return Err(stop("The shell ended")),
            Some(_) => {}
        }
        std::thread::sleep(IDLE);
        Err(ErrorKind::TimedOut.into())
    }
}

impl Write for ShellPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.exited.is_some() { Ok(bytes.len()) } else { self.pty.writer().write(bytes) }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{Connection, RETRY_LOCAL, Status};
    use crate::storage::tests::TempDir;
    use crate::terminal::Terminal;
    use std::sync::{Arc, Mutex};

    fn wait(what: &str, terminal: &Mutex<Terminal>, condition: impl Fn(&str) -> bool) {
        let start = Instant::now();
        while !condition(&terminal.lock().unwrap().text()) {
            let shown = terminal.lock().unwrap().text();
            assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}\n{shown}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn start(config: ShellConfig) -> (Arc<Mutex<Terminal>>, Connection) {
        let terminal = Arc::new(Mutex::new(Terminal::new(false)));
        let connection = Connection::start(terminal.clone(), move || config.open(), RETRY_LOCAL, || {});
        (terminal, connection)
    }

    #[test]
    fn a_shell_runs_commands_and_ends() {
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.0.join("lab")).unwrap();
        let (shell, sum) =
            if cfg!(windows) { ("cmd", "dir /b & set /a 40+2\r") } else { ("sh", "ls; echo $((40+2))\r") };
        let folder = dir.0.to_string_lossy().into_owned();
        let (terminal, connection) = start(ShellConfig { shell: shell.into(), folder });
        wait("prompt", &terminal, |s| !s.trim().is_empty());
        connection.send(sum.into());
        wait("answer", &terminal, |s| s.contains("42") && s.lines().any(|l| l.trim() == "lab"));
        connection.send(b"exit\r".to_vec());
        let ended = Status::Stopped(Halt { message: "The shell ended".into(), ask: None });
        wait("end", &terminal, |_| connection.status() == ended);
    }

    #[test]
    fn the_usual_shell_starts() {
        let (terminal, connection) = start(ShellConfig::default());
        wait("prompt", &terminal, |s| !s.trim().is_empty());
        assert_eq!(connection.status(), Status::Connected);
        // Dropping the connection ends the worker, and the shell with it.
        drop(connection);
        wait("worker exit", &terminal, |_| Arc::strong_count(&terminal) == 1);
    }

    #[test]
    fn a_shell_closed_while_it_starts_ends() {
        for delay in (0..400).step_by(20) {
            let (terminal, connection) = start(ShellConfig::default());
            std::thread::sleep(Duration::from_millis(delay));
            drop(connection);
            wait("worker exit", &terminal, |_| Arc::strong_count(&terminal) == 1);
        }
    }

    #[test]
    fn what_cannot_start_says_why() {
        let error = |shell: &str, folder: &str| {
            ShellConfig { shell: shell.into(), folder: folder.into() }.open().err().unwrap()
        };
        assert!(error("", "~/no-such-folder").to_string().ends_with("no-such-folder does not exist"));
        // Only the names of installed shells work, not programs.
        for shell in ["no-such-shell", "cmd.exe", "/bin/sh", "cmd /c dir", "sh -c ls"] {
            let error = error(shell, "");
            assert_eq!(error.to_string(), format!("The shell {shell} is not installed"));
            assert!(Halt::of(&error).is_some());
        }
    }

    /// WSL needs a distribution, which is not on every PC.
    #[test]
    #[ignore]
    fn every_installed_shell_starts() {
        for shell in platform::shells() {
            let (terminal, connection) = start(ShellConfig { shell: shell.id, ..Default::default() });
            wait(&shell.name, &terminal, |s| !s.trim().is_empty());
            std::thread::sleep(Duration::from_secs(3));
            println!("{}: {:?}\n{}\n", shell.name, connection.status(), terminal.lock().unwrap().text().trim());
        }
    }
}
