//! What a session connects to.

use std::io;

use serde::{Deserialize, Serialize};

use crate::connection::{Port, RETRY_LOCAL, RETRY_REMOTE, Retry};
use crate::modbus::{self, ModbusConfig};
use crate::rtt::{self, RttConfig};
use crate::serial::SerialConfig;
use crate::shell::ShellConfig;
use crate::ssh::{self, Local, SshConfig};

/// What the send field adds after each line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineEnding {
    None,
    #[default]
    Lf,
    Cr,
    CrLf,
}

impl LineEnding {
    pub fn text(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Lf => "\n",
            Self::Cr => "\r",
            Self::CrLf => "\r\n",
        }
    }
}

pub const LINE_ENDINGS: [(LineEnding, &str); 4] =
    [(LineEnding::Lf, "+ LF"), (LineEnding::Cr, "+ CR"), (LineEnding::CrLf, "+ CRLF"), (LineEnding::None, "As typed")];

#[derive(Clone, Debug, PartialEq)]
pub enum SessionConfig {
    Ssh(SshConfig),
    Serial(SerialConfig),
    Rtt(RttConfig),
    Modbus(ModbusConfig),
    Shell(ShellConfig),
}

/// A session as the user saved it.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSession {
    pub name: String,
    pub config: SessionConfig,
}

enum Hardware<'a> {
    Port(&'a SerialConfig),
    JLink,
    Probe(&'a str),
}

impl SessionConfig {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Ssh(_) => "SSH",
            Self::Serial(_) => "Serial",
            Self::Rtt(_) => "RTT",
            Self::Modbus(_) => "Modbus",
            Self::Shell(_) => "Shell",
        }
    }

    /// The name of a session that the user did not name.
    pub fn default_name(&self) -> String {
        match self {
            Self::Ssh(c) => c.host.clone(),
            Self::Serial(c) => c.port.clone(),
            Self::Rtt(c) => c.default_name(),
            Self::Modbus(c) => c.default_name(),
            Self::Shell(c) => c.default_name(),
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Ssh(c) => c.summary(),
            Self::Serial(c) => c.summary(),
            Self::Rtt(c) => c.summary(),
            Self::Modbus(c) => c.summary(),
            Self::Shell(c) => c.summary(),
        }
    }

    /// Whether programs draw on the whole screen, and expect every key.
    pub fn is_shell(&self) -> bool {
        matches!(self, Self::Ssh(_) | Self::Shell(_))
    }

    /// Whether Auto connects it. Shells of this PC wait for the user, because a collection that
    /// others can change must not run programs here.
    pub fn follows_auto(&self) -> bool {
        !matches!(self, Self::Shell(_))
    }

    pub fn lf_is_newline(&self) -> bool {
        match self {
            Self::Ssh(_) | Self::Shell(_) => false,
            Self::Serial(c) => c.lf_is_newline,
            Self::Rtt(c) => c.lf_is_newline,
            Self::Modbus(_) => true,
        }
    }

    /// The ending of the send field. Shells have none, because they edit lines themselves, and Modbus has no lines.
    pub fn line_ending(&self) -> Option<LineEnding> {
        match self {
            Self::Ssh(_) | Self::Shell(_) | Self::Modbus(_) => None,
            Self::Serial(c) => Some(c.line_ending),
            Self::Rtt(c) => Some(c.line_ending),
        }
    }

    pub fn set_line_ending(&mut self, ending: LineEnding) {
        match self {
            Self::Ssh(_) | Self::Shell(_) | Self::Modbus(_) => {}
            Self::Serial(c) => c.line_ending = ending,
            Self::Rtt(c) => c.line_ending = ending,
        }
    }

    /// What only one session at a time can use. Sessions over the network have none.
    fn hardware(&self) -> Option<Hardware<'_>> {
        match self {
            Self::Serial(c) => Some(Hardware::Port(c)),
            Self::Modbus(c) if c.link == modbus::Link::Rtu => Some(Hardware::Port(&c.serial)),
            Self::Rtt(c) if c.link == rtt::Link::JLink => Some(Hardware::JLink),
            Self::Rtt(c) if c.link == rtt::Link::Probe => Some(Hardware::Probe(&c.probe)),
            Self::Ssh(_) | Self::Shell(_) | Self::Modbus(_) | Self::Rtt(_) => None,
        }
    }

    /// Whether the two cannot be connected together.
    pub fn conflicts(&self, other: &Self) -> bool {
        match (self.hardware(), other.hardware()) {
            (Some(Hardware::Port(a)), Some(Hardware::Port(b))) => a.conflicts(b),
            // Its library handles one connection, whatever the probe.
            (Some(Hardware::JLink), Some(Hardware::JLink)) => true,
            // Without a serial number, it can be any probe.
            (Some(Hardware::Probe(a)), Some(Hardware::Probe(b))) => {
                let (a, b) = (a.trim(), b.trim());
                a.is_empty() || b.is_empty() || a.eq_ignore_ascii_case(b)
            }
            _ => false,
        }
    }

    pub fn retry(&self) -> Retry {
        match self {
            Self::Ssh(_) => RETRY_REMOTE,
            Self::Modbus(c) if c.link == modbus::Link::Tcp => RETRY_REMOTE,
            _ => RETRY_LOCAL,
        }
    }

    /// `table` is where Modbus sessions put what they read.
    pub fn open(&self, local: &Local, secret: Option<&str>, table: &modbus::Shared) -> io::Result<Box<dyn Port>> {
        match self {
            Self::Ssh(c) => ssh::open(c, local, secret),
            Self::Serial(c) => c.open(),
            Self::Rtt(c) => c.open(),
            Self::Modbus(c) => c.open(table),
            Self::Shell(c) => c.open(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_hardware_conflicts() {
        let serial = |port: &str| SessionConfig::Serial(SerialConfig { port: port.into(), ..Default::default() });
        let modbus = |link, port: &str| {
            let serial = SerialConfig { port: port.into(), ..Default::default() };
            SessionConfig::Modbus(ModbusConfig { link, serial, ..Default::default() })
        };
        let rtt = |link, probe: &str| SessionConfig::Rtt(RttConfig { link, probe: probe.into(), ..Default::default() });
        let ssh = || SessionConfig::Ssh(Default::default());
        let conflicts = |a: SessionConfig, b: SessionConfig| {
            assert_eq!(a.conflicts(&b), b.conflicts(&a));
            a.conflicts(&b)
        };
        assert!(conflicts(serial("COM3"), serial("com3 ")));
        assert!(!conflicts(serial("COM3"), serial("COM4")));
        assert!(conflicts(serial("/dev/cu.usb1"), serial("/dev/tty.usb1")));
        assert!(conflicts(serial("COM3"), modbus(modbus::Link::Rtu, "COM3")));
        assert!(!conflicts(serial("COM3"), modbus(modbus::Link::Tcp, "COM3")));
        assert!(conflicts(rtt(rtt::Link::JLink, "1"), rtt(rtt::Link::JLink, "2")));
        assert!(!conflicts(rtt(rtt::Link::Probe, "1"), rtt(rtt::Link::Probe, "2")));
        assert!(conflicts(rtt(rtt::Link::Probe, "1"), rtt(rtt::Link::Probe, "")));
        assert!(!conflicts(rtt(rtt::Link::JLink, ""), rtt(rtt::Link::Probe, "")));
        assert!(!conflicts(rtt(rtt::Link::Tcp, ""), rtt(rtt::Link::Tcp, "")));
        assert!(!conflicts(ssh(), ssh()));
    }
}
