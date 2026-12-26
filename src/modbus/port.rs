//! Sends requests one at a time. The bytes exchanged come out as text, for the traffic panel and the log.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::time::{Duration, Instant};

use super::protocol::{Action, Request, crc};
use super::{Block, Shared};
use crate::connection::{Port, is_idle};

/// More than any answer, so what gets here is noise.
const TOO_LONG: usize = 1024;

/// A request waiting for its answer.
struct Pending {
    request: Request,
    sent: Instant,
    /// When something last arrived. Long answers at a low speed take longer than the timeout.
    heard: Instant,
}

pub struct Client {
    stream: Box<dyn Port>,
    /// RTU separates frames with silence, and TCP with a header.
    rtu: bool,
    silence: Duration,
    timeout: Duration,
    table: Shared,
    pending: Option<Pending>,
    transaction: u16,
    received: Vec<u8>,
    /// The text not read yet.
    traffic: VecDeque<u8>,
    last_block: Option<Block>,
    next_read: Instant,
    quiet_until: Instant,
}

impl Client {
    /// RTU needs the speed of the line, which TCP does not have.
    pub fn new(stream: Box<dyn Port>, baud_rate: Option<u32>, timeout: Duration, table: Shared) -> Self {
        // Writes asked before the connection dropped are out of context now.
        table.lock().unwrap().writes.clear();
        // Three and a half characters of 11 bits.
        let silence = baud_rate.map_or(0.0, |baud| (38.5 / f64::from(baud)).max(0.002));
        let now = Instant::now();
        Self {
            stream,
            rtu: baud_rate.is_some(),
            silence: Duration::from_secs_f64(silence),
            timeout,
            table,
            pending: None,
            transaction: 0,
            received: Vec::new(),
            traffic: VecDeque::new(),
            last_block: None,
            next_read: now,
            quiet_until: now,
        }
    }

    fn step(&mut self) -> io::Result<()> {
        let mut buffer = [0; 512];
        let n = match self.stream.read(&mut buffer) {
            Ok(0) => return Err(io::Error::new(ErrorKind::UnexpectedEof, "Connection closed")),
            Ok(n) => n,
            Err(e) if is_idle(&e) => 0,
            Err(e) => return Err(e),
        };
        self.received.extend(&buffer[..n]);
        let now = Instant::now();
        let Some(pending) = &mut self.pending else {
            // An answer that came too late.
            if self.rtu {
                self.received.clear();
                if n > 0 {
                    self.quiet_until = now + self.silence;
                }
            } else {
                while self.tcp_frame()?.is_some() {}
            }
            if now >= self.quiet_until {
                if let Some(request) = self.next_request(now) {
                    self.send(request)?;
                }
            }
            return Ok(());
        };
        if n > 0 {
            pending.heard = now;
        }
        let expired = pending.heard.elapsed() > self.timeout || self.received.len() > TOO_LONG;
        if let Some((frame, result)) = self.answer()? {
            self.trace('<', &frame);
            self.finish(result);
        } else if expired {
            let unit = self.pending.as_ref().unwrap().request.unit;
            let error = if self.rtu && !self.received.is_empty() {
                let received = std::mem::take(&mut self.received);
                self.trace('<', &received);
                format!("Damaged answer from unit {unit}")
            } else {
                format!("No answer from unit {unit}")
            };
            self.finish(Err(error));
        }
        Ok(())
    }

    /// Writes go first. A new block is read without waiting for the interval.
    fn next_request(&mut self, now: Instant) -> Option<Request> {
        let mut table = self.table.lock().unwrap();
        if let Some(write) = table.writes.pop_front() {
            return Some(write);
        }
        if self.last_block == Some(table.block) && now < self.next_read {
            return None;
        }
        self.last_block = Some(table.block);
        self.next_read = now + table.every;
        Some(Request::read(table.block))
    }

    fn send(&mut self, request: Request) -> io::Result<()> {
        let pdu = request.encode();
        let mut frame = Vec::new();
        if self.rtu {
            frame.push(request.unit);
            frame.extend(pdu);
            frame.extend(crc(&frame));
        } else {
            self.transaction = self.transaction.wrapping_add(1);
            frame.extend(self.transaction.to_be_bytes());
            frame.extend([0, 0]);
            frame.extend((pdu.len() as u16 + 1).to_be_bytes());
            frame.push(request.unit);
            frame.extend(pdu);
        }
        let start = Instant::now();
        let mut rest = &frame[..];
        while !rest.is_empty() {
            match self.stream.write(rest) {
                Ok(n) => rest = &rest[n..],
                Err(e) if is_idle(&e) && start.elapsed() < self.timeout => std::thread::sleep(Duration::from_millis(1)),
                Err(e) => return Err(e),
            }
        }
        self.trace('>', &frame);
        let now = Instant::now();
        self.pending = Some(Pending { request, sent: now, heard: now });
        Ok(())
    }

    /// The answer to the pending request, as received and as decoded, once it is complete.
    #[allow(clippy::type_complexity)]
    fn answer(&mut self) -> io::Result<Option<(Vec<u8>, Result<Vec<u16>, String>)>> {
        if self.rtu {
            let request = &self.pending.as_ref().unwrap().request;
            // Noise can come before the frame, for example when the line changes direction.
            for start in 0..self.received.len() {
                for len in [request.answer_len(), 2] {
                    let Some(frame) = self.received[start..].get(..len + 3) else { continue };
                    let (body, sum) = frame.split_at(len + 1);
                    if body[0] == request.unit && sum == crc(body) {
                        if let Some(result) = request.decode(&body[1..]) {
                            let frame = frame.to_vec();
                            self.received.clear();
                            return Ok(Some((frame, result)));
                        }
                    }
                }
            }
            return Ok(None);
        }
        while let Some(frame) = self.tcp_frame()? {
            // Other numbers belong to requests that were given up.
            if frame[..2] == self.transaction.to_be_bytes() {
                let request = &self.pending.as_ref().unwrap().request;
                let result = request.decode(&frame[7..]).unwrap_or(Err("Unexpected answer from the device".into()));
                return Ok(Some((frame, result)));
            }
        }
        Ok(None)
    }

    /// Takes a complete frame from what was received.
    fn tcp_frame(&mut self) -> io::Result<Option<Vec<u8>>> {
        let [_, _, a, b, c, d, ..] = self.received[..] else { return Ok(None) };
        let len = usize::from(u16::from_be_bytes([c, d]));
        if [a, b] != [0, 0] || !(3..=254).contains(&len) {
            return Err(io::Error::new(ErrorKind::InvalidData, "The server does not speak Modbus TCP"));
        }
        let complete = self.received.len() >= 6 + len;
        Ok(complete.then(|| self.received.drain(..6 + len).collect()))
    }

    fn finish(&mut self, result: Result<Vec<u16>, String>) {
        let Some(Pending { request, sent, .. }) = self.pending.take() else { return };
        self.quiet_until = Instant::now() + self.silence;
        if let Err(error) = &result {
            self.traffic.extend(format!("! {error}\n").into_bytes());
        }
        let mut table = self.table.lock().unwrap();
        match &result {
            Ok(_) => table.latency = sent.elapsed(),
            Err(_) => table.errors = table.errors.saturating_add(1),
        }
        if let Action::Read(block) = request.action {
            table.read_error = result.as_ref().err().cloned();
            if let Ok(values) = result {
                table.values = Some((block, values));
            }
        } else {
            table.write_error = result.err().map(|e| format!("Cannot write {}: {e}", request.address));
            // Shows what the device made of it.
            self.next_read = Instant::now();
        }
    }

    fn trace(&mut self, direction: char, bytes: &[u8]) {
        let bytes: String = bytes.iter().map(|b| format!(" {b:02X}")).collect();
        self.traffic.extend(format!("{direction}{bytes}\n").into_bytes());
    }
}

impl Port for Client {}

impl Read for Client {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.traffic.is_empty() {
            self.step()?;
        }
        if self.traffic.is_empty() { Err(ErrorKind::TimedOut.into()) } else { self.traffic.read(buffer) }
    }
}

/// Values to write go through the table, so there is nothing to type.
impl Write for Client {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ModbusConfig, Registers, Table};
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A line whose other end is the test. Answers arrive a few bytes at a time.
    #[derive(Clone, Default)]
    struct Line(Arc<Mutex<(Vec<u8>, VecDeque<u8>)>>);

    impl Port for Line {}
    impl Read for Line {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let answers = &mut self.0.lock().unwrap().1;
            if answers.is_empty() { Err(ErrorKind::TimedOut.into()) } else { answers.read(&mut buffer[..3]) }
        }
    }
    impl Write for Line {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let n = bytes.len().min(5);
            self.0.lock().unwrap().0.extend(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Line {
        fn answer(&self, frame: &[u8]) {
            self.0.lock().unwrap().1.extend(frame);
        }
        fn sent(&self) -> Vec<u8> {
            std::mem::take(&mut self.0.lock().unwrap().0)
        }
    }

    fn client(rtu: bool, count: u16) -> (Line, Shared, Client) {
        let mut config = ModbusConfig { every_ms: 3_600_000, ..Default::default() };
        config.block.count = count;
        let (line, table) = (Line::default(), Table::shared(&config));
        let baud_rate = rtu.then_some(115200);
        let client = Client::new(Box::new(line.clone()), baud_rate, Duration::from_millis(60), table.clone());
        (line, table, client)
    }

    /// Runs until `done`, and returns the traffic.
    fn run(client: &mut Client, done: impl Fn() -> bool) -> String {
        let (start, mut text) = (Instant::now(), String::new());
        let mut buffer = [0; 100];
        loop {
            match client.read(&mut buffer) {
                Ok(n) => text += std::str::from_utf8(&buffer[..n]).unwrap(),
                Err(e) if is_idle(&e) && done() => return text,
                Err(e) if is_idle(&e) => std::thread::sleep(Duration::from_millis(1)),
                Err(e) => panic!("{e}"),
            }
            assert!(start.elapsed() < Duration::from_secs(5), "timed out: {text}");
        }
    }

    fn with_crc(bytes: &[u8]) -> Vec<u8> {
        [bytes, &crc(bytes)].concat()
    }

    #[test]
    fn rtu_reads_through_noise() {
        let (line, table, mut client) = client(true, 2);
        run(&mut client, || line.0.lock().unwrap().0.len() == 8);
        assert_eq!(line.sent(), with_crc(&[1, 3, 0, 0, 0, 2]));
        line.answer(&[0, 0xFF]);
        line.answer(&with_crc(&[1, 3, 4, 0, 230, 5, 220]));
        let traffic = run(&mut client, || table.lock().unwrap().values.is_some());
        assert_eq!(table.lock().unwrap().values.as_ref().unwrap().1, [230, 1500]);
        assert!(traffic.starts_with("< 01 03 04 00 E6 05 DC"), "{traffic}");
    }

    #[test]
    fn silence_and_damage_are_reported() {
        let (line, table, mut client) = client(true, 1);
        let traffic = run(&mut client, || table.lock().unwrap().errors == 1);
        assert!(traffic.ends_with("! No answer from unit 1\n"), "{traffic}");
        // The next read, asked for by changing the block.
        table.lock().unwrap().block.start = 5;
        line.sent();
        run(&mut client, || !line.0.lock().unwrap().0.is_empty());
        line.answer(&[1, 3, 2, 0, 7, 0, 0]);
        run(&mut client, || table.lock().unwrap().errors == 2);
        assert_eq!(table.lock().unwrap().read_error.as_deref(), Some("Damaged answer from unit 1"));
    }

    #[test]
    fn late_tcp_answers_are_not_mistaken_for_new_ones() {
        let (line, table, mut client) = client(false, 1);
        run(&mut client, || table.lock().unwrap().errors == 1);
        assert_eq!(line.sent(), [0, 1, 0, 0, 0, 6, 1, 3, 0, 0, 0, 1]);
        table.lock().unwrap().block.registers = Registers::Input;
        run(&mut client, || !line.0.lock().unwrap().0.is_empty());
        line.answer(&[0, 1, 0, 0, 0, 5, 1, 3, 2, 0, 9]);
        line.answer(&[0, 2, 0, 0, 0, 5, 1, 4, 2, 0, 42]);
        run(&mut client, || table.lock().unwrap().values.is_some());
        assert_eq!(table.lock().unwrap().values.as_ref().unwrap().1, [42]);
    }

    #[test]
    fn writes_are_sent_once_and_then_read_back() {
        let (line, table, mut client) = client(true, 1);
        run(&mut client, || table.lock().unwrap().errors == 1);
        line.sent();
        let action = Action::WriteRegisters(vec![100]);
        table.lock().unwrap().writes.push_back(Request { unit: 1, address: 0, action });
        run(&mut client, || table.lock().unwrap().write_error.is_some());
        run(&mut client, || line.0.lock().unwrap().0.len() == 16);
        let expected = [with_crc(&[1, 6, 0, 0, 0, 100]), with_crc(&[1, 3, 0, 0, 0, 1])].concat();
        assert_eq!(line.sent(), expected);
    }

    #[test]
    fn other_protocols_are_recognized() {
        let (line, _table, mut client) = client(false, 1);
        line.answer(b"HTTP/1.1 400 Bad Request\r\n");
        let error = std::iter::repeat_with(|| client.read(&mut [0; 10])).find_map(|r| r.err().filter(|e| !is_idle(e)));
        assert!(error.unwrap().to_string().contains("Modbus"));
    }
}
