//! What a session connects to.

use std::io;

use serde::{Deserialize, Serialize};

use crate::connection::{Port, RETRY_LOCAL, RETRY_REMOTE, Retry};
use crate::modbus::{self, ModbusConfig};
use crate::rtt::RttConfig;
use crate::serial::SerialConfig;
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
}

/// A session as the user saved it.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSession {
    pub name: String,
    pub config: SessionConfig,
}

impl SessionConfig {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Ssh(_) => "SSH",
            Self::Serial(_) => "Serial",
            Self::Rtt(_) => "RTT",
            Self::Modbus(_) => "Modbus",
        }
    }

    /// The name of a session that the user did not name.
    pub fn default_name(&self) -> String {
        match self {
            Self::Ssh(c) => c.host.clone(),
            Self::Serial(c) => c.port.clone(),
            Self::Rtt(c) => c.default_name(),
            Self::Modbus(c) => c.default_name(),
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Ssh(c) => c.summary(),
            Self::Serial(c) => c.summary(),
            Self::Rtt(c) => c.summary(),
            Self::Modbus(c) => c.summary(),
        }
    }

    pub fn lf_is_newline(&self) -> bool {
        match self {
            Self::Ssh(_) => false,
            Self::Serial(c) => c.lf_is_newline,
            Self::Rtt(c) => c.lf_is_newline,
            Self::Modbus(_) => true,
        }
    }

    /// The ending of the send field. SSH has none, because its shell edits lines itself, and Modbus has no lines.
    pub fn line_ending(&self) -> Option<LineEnding> {
        match self {
            Self::Ssh(_) | Self::Modbus(_) => None,
            Self::Serial(c) => Some(c.line_ending),
            Self::Rtt(c) => Some(c.line_ending),
        }
    }

    pub fn set_line_ending(&mut self, ending: LineEnding) {
        match self {
            Self::Ssh(_) | Self::Modbus(_) => {}
            Self::Serial(c) => c.line_ending = ending,
            Self::Rtt(c) => c.line_ending = ending,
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
        }
    }
}
