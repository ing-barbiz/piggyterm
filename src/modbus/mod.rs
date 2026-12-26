//! Modbus client: settings of a session, and the values it reads.

pub mod demo;
mod port;
mod protocol;
mod value;
pub mod view;

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::connection::Port;
use crate::serial::SerialConfig;
use crate::tcp;
use protocol::Request;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    #[default]
    Tcp,
    Rtu,
}

pub const LINKS: [(Link, &str); 2] = [(Link::Tcp, "TCP"), (Link::Rtu, "RTU (serial)")];
pub const BAUD_RATES: [u32; 8] = [1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200];
pub const TIMEOUTS: [u32; 5] = [200, 500, 1000, 2000, 5000];
const INTERVALS: [u32; 7] = [100, 200, 500, 1000, 2000, 5000, 10000];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Registers {
    Coils,
    DiscreteInputs,
    #[default]
    Holding,
    Input,
}

const REGISTERS: [(Registers, &str); 4] = [
    (Registers::Holding, "Holding registers"),
    (Registers::Input, "Input registers"),
    (Registers::Coils, "Coils"),
    (Registers::DiscreteInputs, "Discrete inputs"),
];

impl Registers {
    fn is_bits(self) -> bool {
        matches!(self, Self::Coils | Self::DiscreteInputs)
    }

    fn writable(self) -> bool {
        matches!(self, Self::Coils | Self::Holding)
    }

    /// The most that one request can read.
    fn limit(self) -> u32 {
        if self.is_bits() { 2000 } else { 125 }
    }
}

/// How registers are shown and written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    #[default]
    Uint16,
    Int16,
    Binary,
    Uint32,
    Int32,
    Float32,
}

const FORMATS: [(Format, &str); 6] = [
    (Format::Uint16, "Unsigned 16"),
    (Format::Int16, "Signed 16"),
    (Format::Binary, "Binary 16"),
    (Format::Uint32, "Unsigned 32"),
    (Format::Int32, "Signed 32"),
    (Format::Float32, "Float 32"),
];

/// Which half of a 32-bit value comes first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WordOrder {
    #[default]
    HighFirst,
    LowFirst,
}

const WORD_ORDERS: [(WordOrder, &str); 2] =
    [(WordOrder::HighFirst, "High word first"), (WordOrder::LowFirst, "Low word first")];

/// The block of registers to read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub unit: u8,
    pub registers: Registers,
    pub start: u16,
    pub count: u16,
}

impl Block {
    /// The most registers that can be read from the start of the block.
    fn longest(&self) -> u32 {
        self.registers.limit().min(0x10000 - u32::from(self.start))
    }

    fn shortened(self) -> Self {
        Self { count: self.count.min(self.longest() as u16), ..self }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModbusConfig {
    pub link: Link,
    /// For TCP. The port can be left out.
    pub server: String,
    /// For RTU.
    pub serial: SerialConfig,
    pub timeout_ms: u32,
    pub block: Block,
    pub every_ms: u32,
    pub format: Format,
    pub word_order: WordOrder,
}

impl Default for ModbusConfig {
    fn default() -> Self {
        Self {
            link: Link::Tcp,
            server: String::new(),
            serial: SerialConfig { baud_rate: 9600, ..Default::default() },
            timeout_ms: 1000,
            block: Block { unit: 1, registers: Registers::Holding, start: 0, count: 10 },
            every_ms: 1000,
            format: Format::Uint16,
            word_order: WordOrder::HighFirst,
        }
    }
}

impl ModbusConfig {
    pub fn default_name(&self) -> String {
        if self.link == Link::Tcp { self.server.clone() } else { self.serial.port.clone() }
    }

    pub fn summary(&self) -> String {
        match self.link {
            Link::Tcp => format!("Modbus TCP · {}", self.server),
            Link::Rtu => format!("Modbus RTU · {}", self.serial.summary()),
        }
    }

    /// The server with its port, which is 502 when left out.
    fn address(&self) -> Result<String, String> {
        let server = self.server.trim();
        match server.rsplit_once(':') {
            _ if server.is_empty() => Err("Enter the server".into()),
            None => Ok(format!("{server}:502")),
            Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0) => Ok(server.into()),
            Some(_) => Err("Write the server as 192.168.1.10 or 192.168.1.10:502".into()),
        }
    }

    pub fn check(&self) -> Result<(), String> {
        match self.link {
            Link::Tcp => drop(self.address()?),
            Link::Rtu if self.serial.port.trim().is_empty() => return Err("Enter the port".into()),
            Link::Rtu => {}
        }
        if self.block.count == 0 || self.block != self.block.shortened() {
            return Err(format!("The count must be between 1 and {}", self.block.longest()));
        }
        if !(10..=60_000).contains(&self.timeout_ms) {
            return Err("The timeout must be between 10 and 60000 ms".into());
        }
        if !(10..=3_600_000).contains(&self.every_ms) {
            return Err("The interval must be between 10 and 3600000 ms".into());
        }
        Ok(())
    }

    pub fn open(&self, table: &Shared) -> io::Result<Box<dyn Port>> {
        let stream = match self.link {
            Link::Tcp => {
                let address = self.address().map_err(io::Error::other)?;
                tcp::open(&address, "Modbus device").map_err(io::Error::other)?
            }
            Link::Rtu => self.serial.open()?,
        };
        let baud_rate = (self.link == Link::Rtu).then_some(self.serial.baud_rate);
        let timeout = Duration::from_millis(self.timeout_ms.into());
        Ok(Box::new(port::Client::new(stream, baud_rate, timeout, table.clone())))
    }
}

/// What the worker and the interface share.
pub struct Table {
    /// What to read, and how often. Changing it takes effect at once.
    block: Block,
    every: Duration,
    /// Values to write, sent once each.
    writes: VecDeque<Request>,
    /// The last values read, one per register or bit, and the block they come from.
    values: Option<(Block, Vec<u16>)>,
    latency: Duration,
    errors: u32,
    /// Why the last read failed.
    read_error: Option<String>,
    /// Why the last write failed. Stays until the next write.
    write_error: Option<String>,
}

pub type Shared = Arc<Mutex<Table>>;

impl Table {
    pub fn shared(config: &ModbusConfig) -> Shared {
        Arc::new(Mutex::new(Self {
            block: config.block,
            every: Duration::from_millis(config.every_ms.into()),
            writes: VecDeque::new(),
            values: None,
            latency: Duration::ZERO,
            errors: 0,
            read_error: None,
            write_error: None,
        }))
    }

    pub fn apply(&mut self, config: &ModbusConfig) {
        self.block = config.block;
        self.every = Duration::from_millis(config.every_ms.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tcp_port_is_optional() {
        let address = |server: &str| ModbusConfig { server: server.into(), ..Default::default() }.address();
        assert_eq!(address("plc").unwrap(), "plc:502");
        assert_eq!(address("10.0.0.5:1502").unwrap(), "10.0.0.5:1502");
        for bad in ["", ":502", "plc:", "plc:99999"] {
            assert!(address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn blocks_stay_within_one_request() {
        let check = |registers, start, count| {
            let block = Block { unit: 1, registers, start, count };
            ModbusConfig { server: "plc".into(), block, ..Default::default() }.check().is_ok()
        };
        assert!(check(Registers::Holding, 0, 125) && !check(Registers::Holding, 0, 126));
        assert!(check(Registers::Coils, 0, 2000) && !check(Registers::Coils, 0, 2001));
        assert!(check(Registers::Input, 65535, 1) && !check(Registers::Input, 65535, 2));
        assert!(!check(Registers::Input, 0, 0));
    }
}
