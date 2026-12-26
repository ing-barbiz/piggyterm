//! Virtual terminals: SEGGER firmware can split one channel into 16 terminals, by sending 0xFF
//! and a digit. They are shown together, with a label such as `[1]` before the text.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};

use crate::connection::Port;

const SWITCH: u8 = 0xff;

/// Replaces the switches in what a port receives with labels.
pub struct Labeled {
    port: Box<dyn Port>,
    labels: Labels,
    ready: VecDeque<u8>,
}

impl Labeled {
    pub fn new(port: Box<dyn Port>) -> Self {
        Self { port, labels: Labels::default(), ready: VecDeque::new() }
    }
}

struct Labels {
    terminal: u8,
    /// The terminal of the last text shown.
    shown: u8,
    line_start: bool,
    /// The switch byte came, and the digit did not yet.
    switching: bool,
}

impl Default for Labels {
    fn default() -> Self {
        Self { terminal: b'0', shown: b'0', line_start: true, switching: false }
    }
}

impl Labels {
    fn feed(&mut self, bytes: &[u8], out: &mut VecDeque<u8>) {
        for &byte in bytes {
            if std::mem::take(&mut self.switching) {
                if matches!(byte, b'0'..=b'9' | b'A'..=b'F') {
                    self.terminal = byte;
                    continue;
                }
                // Not a switch after all.
                self.text(SWITCH, out);
            }
            if byte == SWITCH {
                self.switching = true;
            } else {
                self.text(byte, out);
            }
        }
    }

    fn text(&mut self, byte: u8, out: &mut VecDeque<u8>) {
        if matches!(byte, b'\n' | b'\r') {
            self.line_start = true;
        } else {
            // Terminal 0 is the usual one: it only needs a label in the middle of a line.
            let label = if self.line_start { self.terminal != b'0' } else { self.terminal != self.shown };
            if label {
                out.extend([b'[', self.terminal, b']', b' ']);
            }
            self.shown = self.terminal;
            self.line_start = false;
        }
        out.push_back(byte);
    }
}

impl Port for Labeled {
    fn accepts_input(&self) -> bool {
        self.port.accepts_input()
    }
    fn resize(&mut self, columns: usize, lines: usize) {
        self.port.resize(columns, lines);
    }
}

impl Read for Labeled {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.ready.is_empty() {
            let n = self.port.read(buffer)?;
            if n == 0 {
                return Ok(0);
            }
            self.labels.feed(&buffer[..n], &mut self.ready);
            if self.ready.is_empty() {
                // Only a switch: zero would mean that the connection closed.
                return Err(ErrorKind::TimedOut.into());
            }
        }
        self.ready.read(buffer)
    }
}

impl Write for Labeled {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.port.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.port.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(chunks: &[&[u8]]) -> String {
        let (mut labels, mut out) = (Labels::default(), VecDeque::new());
        for chunk in chunks {
            labels.feed(chunk, &mut out);
        }
        String::from_utf8_lossy(out.make_contiguous()).into_owned()
    }

    #[test]
    fn lines_of_other_terminals_get_a_label() {
        assert_eq!(show(&[b"boot\n\xff1temp 1\n\ntemp 2\r\n\xff0ok\n"]), "boot\n[1] temp 1\n\n[1] temp 2\r\nok\n");
        // SEGGER_RTT_TerminalOut switches for one text, here in the middle of a line.
        assert_eq!(show(&[b"wait...\xffAerror\xff0 done\n"]), "wait...[A] error[0]  done\n");
    }

    #[test]
    fn switches_can_be_split_between_reads() {
        assert_eq!(show(&[b"a\n\xff", b"2b\n"]), "a\n[2] b\n");
        assert_eq!(show(&["perché\n".as_bytes()]), "perché\n");
        assert_eq!(show(&[b"\xffz\n"]), "\u{fffd}z\n");
    }
}
