//! Background worker that keeps a session connected, whatever the transport is.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::terminal::Terminal;

/// How long to wait before connecting again: first and longest delay.
pub type Retry = (Duration, Duration);
/// For devices on this PC, which come back at any moment.
pub const RETRY_LOCAL: Retry = (Duration::from_millis(500), Duration::from_millis(500));
/// For servers, which should not be flooded.
pub const RETRY_REMOTE: Retry = (Duration::from_secs(1), Duration::from_secs(30));
/// Small writes keep reads flowing while a large paste is being sent.
const WRITE_CHUNK: usize = 256;

/// A byte stream. Reads must return within a few milliseconds, with `TimedOut` when idle.
pub trait Port: Read + Write {
    /// False when there is nobody to read what is written.
    fn accepts_input(&self) -> bool {
        true
    }

    /// Sets the control lines of a serial port. Others have none.
    fn set_lines(&mut self, _lines: Lines) -> io::Result<()> {
        Ok(())
    }

    /// The terminal has a new size.
    fn resize(&mut self, _columns: usize, _lines: usize) {}
}

/// The control lines of a serial port. `None` leaves one as the system sets it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lines {
    pub dtr: Option<bool>,
    pub rts: Option<bool>,
}

/// What the user has to answer before connecting.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// A password or passphrase, saved under `name`.
    Secret { name: String, label: String },
    /// Whether a server is the right one.
    Trust { host: String, port: u16, fingerprint: String, key: String },
}

/// An error that trying again would not solve.
#[derive(Clone, Debug, PartialEq)]
pub struct Halt {
    pub message: String,
    pub ask: Option<Ask>,
}

impl Halt {
    pub fn of(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref::<Self>().cloned()
    }
}

impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Halt {}

impl From<Halt> for io::Error {
    fn from(halt: Halt) -> Self {
        Self::other(halt)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Disconnected,
    Connected,
    /// Not reachable right now: the worker keeps trying.
    Waiting(String),
    /// Not trying any more until the user does something.
    Stopped(Halt),
}

/// A running worker. Dropping it closes the connection.
pub struct Connection {
    tx: Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    accepts_input: Arc<AtomicBool>,
    lines: Arc<Mutex<Lines>>,
}

impl Connection {
    /// `open` is called until it succeeds, and again whenever the port goes away.
    pub fn start(
        terminal: Arc<Mutex<Terminal>>,
        open: impl Fn() -> io::Result<Box<dyn Port>> + Send + 'static,
        retry: Retry,
        repaint: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(Status::Waiting("Connecting".into())));
        terminal.lock().unwrap().set_reply_channel(tx.clone());
        let accepts_input = Arc::new(AtomicBool::new(true));
        let lines = Arc::new(Mutex::new(Lines::default()));
        let worker = Worker {
            terminal,
            rx,
            stop: stop.clone(),
            status: status.clone(),
            accepts_input: accepts_input.clone(),
            lines: lines.clone(),
        };
        std::thread::spawn(move || worker.run(open, retry, repaint));
        Self { tx, stop, status, accepts_input, lines }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Whether the other side reads input. True until connected.
    pub fn accepts_input(&self) -> bool {
        self.accepts_input.load(Ordering::Relaxed)
    }

    pub fn lines(&self) -> Lines {
        *self.lines.lock().unwrap()
    }

    /// Applied now, and again whenever the port comes back.
    pub fn set_lines(&self, lines: Lines) {
        *self.lines.lock().unwrap() = lines;
    }

    pub fn send(&self, bytes: Vec<u8>) {
        // Keys typed while waiting would reach the device later, out of context.
        if self.status() == Status::Connected {
            let _ = self.tx.send(bytes);
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct Worker {
    terminal: Arc<Mutex<Terminal>>,
    rx: Receiver<Vec<u8>>,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    accepts_input: Arc<AtomicBool>,
    lines: Arc<Mutex<Lines>>,
}

impl Worker {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn run(&self, open: impl Fn() -> io::Result<Box<dyn Port>>, (first, longest): Retry, repaint: impl Fn()) {
        let mut delay = first;
        let set_status = |status: Status| {
            let mut current = self.status.lock().unwrap();
            if *current != status {
                *current = status;
                drop(current);
                repaint();
            }
        };
        while !self.stopped() {
            let error = match open() {
                Ok(mut port) => {
                    self.accepts_input.store(port.accepts_input(), Ordering::Relaxed);
                    set_status(Status::Connected);
                    delay = first;
                    self.log("Connected");
                    match self.pump(port.as_mut(), &repaint) {
                        Ok(()) => return self.log("Disconnected"),
                        Err(e) => {
                            self.log(&format!("Disconnected: {e}"));
                            e
                        }
                    }
                }
                Err(e) => e,
            };
            if let Some(halt) = Halt::of(&error) {
                return set_status(Status::Stopped(halt));
            }
            set_status(Status::Waiting(error.to_string()));
            // Wait before trying again, and discard stale input.
            let end = Instant::now() + delay;
            while !self.stopped() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(100).min(end.saturating_duration_since(Instant::now())));
            }
            while self.rx.try_recv().is_ok() {}
            delay = (delay * 2).min(longest);
        }
    }

    fn log(&self, event: &str) {
        if let Some(log) = &mut self.terminal.lock().unwrap().log {
            log.event(event);
        }
    }

    /// Moves bytes both ways until the port fails, or returns `Ok` when stopped.
    fn pump(&self, port: &mut dyn Port, repaint: &impl Fn()) -> io::Result<()> {
        let mut pending: VecDeque<u8> = VecDeque::new();
        let mut buffer = [0; 4096];
        let mut size = None;
        let mut lines = Lines::default();
        while !self.stopped() {
            let now = self.terminal.lock().unwrap().size();
            if size != Some(now) {
                size = Some(now);
                port.resize(now.0, now.1);
            }
            let wanted = *self.lines.lock().unwrap();
            if lines != wanted {
                port.set_lines(wanted)?;
                lines = wanted;
            }
            pending.extend(self.rx.try_iter().flatten());
            if !pending.is_empty() {
                let (head, _) = pending.as_slices();
                match port.write(&head[..head.len().min(WRITE_CHUNK)]) {
                    Ok(n) => drop(pending.drain(..n)),
                    Err(e) if is_idle(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            match port.read(&mut buffer) {
                Ok(0) => {
                    return Err(io::Error::new(ErrorKind::UnexpectedEof, "Connection closed"));
                }
                Ok(n) => {
                    self.terminal.lock().unwrap().feed(&buffer[..n]);
                    repaint();
                }
                Err(e) if is_idle(&e) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// Nothing to read or write right now.
pub fn is_idle(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct Device {
        output: VecDeque<u8>,
        received: Vec<u8>,
        unplugged: bool,
        lines: Vec<Lines>,
    }

    struct FakePort(Arc<Mutex<Device>>);

    impl Port for FakePort {
        fn set_lines(&mut self, lines: Lines) -> io::Result<()> {
            self.0.lock().unwrap().lines.push(lines);
            Ok(())
        }
    }

    impl Read for FakePort {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut device = self.0.lock().unwrap();
            if device.unplugged {
                return Err(io::Error::new(ErrorKind::BrokenPipe, "unplugged"));
            }
            if device.output.is_empty() {
                drop(device);
                std::thread::sleep(Duration::from_millis(1));
                return Err(ErrorKind::TimedOut.into());
            }
            device.output.read(buf)
        }
    }

    impl Write for FakePort {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            // Accept a few bytes at a time, like a slow serial line.
            let n = buf.len().min(7);
            self.0.lock().unwrap().received.extend(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(5), "timed out: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn start(device: &Arc<Mutex<Device>>, opens: &Arc<AtomicUsize>) -> (Arc<Mutex<Terminal>>, Connection) {
        let terminal = Arc::new(Mutex::new(Terminal::new(true)));
        let (device, opens) = (device.clone(), opens.clone());
        let open = move || -> io::Result<Box<dyn Port>> {
            if device.lock().unwrap().unplugged {
                return Err(io::Error::new(ErrorKind::NotFound, "COM7 not found"));
            }
            opens.fetch_add(1, Ordering::Relaxed);
            Ok(Box::new(FakePort(device.clone())))
        };
        let connection = Connection::start(terminal.clone(), open, RETRY_LOCAL, || {});
        (terminal, connection)
    }

    #[test]
    fn moves_bytes_both_ways() {
        let device = Arc::new(Mutex::new(Device::default()));
        let (terminal, connection) = start(&device, &Default::default());
        wait_until("connect", || connection.status() == Status::Connected);

        device.lock().unwrap().output.extend(b"boot ok\nready");
        wait_until("output", || terminal.lock().unwrap().text().starts_with("boot ok\nready"));

        let paste: Vec<u8> = (0..1000).map(|i| i as u8).collect();
        connection.send(paste.clone());
        wait_until("paste", || device.lock().unwrap().received.len() >= paste.len());
        assert_eq!(device.lock().unwrap().received, paste);
    }

    #[test]
    fn answers_terminal_queries() {
        let device = Arc::new(Mutex::new(Device::default()));
        let (_terminal, connection) = start(&device, &Default::default());
        wait_until("connect", || connection.status() == Status::Connected);
        device.lock().unwrap().output.extend(b"\x1b[6n");
        wait_until("reply", || device.lock().unwrap().received == b"\x1b[1;1R");
    }

    #[test]
    fn reconnects_after_unplug() {
        let device = Arc::new(Mutex::new(Device::default()));
        let opens = Arc::new(AtomicUsize::new(0));
        let (_terminal, connection) = start(&device, &opens);
        wait_until("connect", || connection.status() == Status::Connected);

        device.lock().unwrap().unplugged = true;
        wait_until("not found", || connection.status() == Status::Waiting("COM7 not found".into()));
        connection.send(b"lost".to_vec());

        device.lock().unwrap().unplugged = false;
        wait_until("reconnect", || connection.status() == Status::Connected);
        assert_eq!(opens.load(Ordering::Relaxed), 2);
        assert!(device.lock().unwrap().received.is_empty());
    }

    #[test]
    fn dropping_releases_the_port() {
        let device = Arc::new(Mutex::new(Device::default()));
        let (terminal, connection) = start(&device, &Default::default());
        wait_until("connect", || connection.status() == Status::Connected);
        drop(connection);
        wait_until("worker exit", || Arc::strong_count(&terminal) == 1);
    }

    #[test]
    fn control_lines_are_set_again_when_the_port_comes_back() {
        let device = Arc::new(Mutex::new(Device::default()));
        let (_terminal, connection) = start(&device, &Arc::default());
        wait_until("connected", || connection.status() == Status::Connected);
        std::thread::sleep(Duration::from_millis(20));
        assert!(device.lock().unwrap().lines.is_empty(), "untouched until the user asks");
        let lines = Lines { dtr: Some(true), rts: None };
        connection.set_lines(lines);
        wait_until("first", || device.lock().unwrap().lines == [lines]);
        device.lock().unwrap().unplugged = true;
        wait_until("waiting", || connection.status() != Status::Connected);
        device.lock().unwrap().unplugged = false;
        wait_until("again", || device.lock().unwrap().lines == [lines, lines]);
    }
}
