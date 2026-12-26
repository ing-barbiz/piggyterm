//! Serial port settings.

use std::io;
use std::time::Duration;

use serialport::{DataBits, FlowControl, Parity, StopBits};

use crate::connection::Port;
use crate::session::LineEnding;

pub const BAUD_RATES: [u32; 10] = [9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1000000, 2000000];
pub const PARITIES: [(Parity, &str); 3] = [(Parity::None, "None"), (Parity::Even, "Even"), (Parity::Odd, "Odd")];
pub const FLOW_CONTROLS: [(FlowControl, &str); 3] =
    [(FlowControl::None, "None"), (FlowControl::Hardware, "RTS/CTS"), (FlowControl::Software, "XON/XOFF")];

#[derive(Clone, Debug, PartialEq)]
pub struct SerialConfig {
    pub port: String,
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
    /// Many firmwares end lines with a bare LF.
    pub lf_is_newline: bool,
    pub line_ending: LineEnding,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            port: String::new(),
            baud_rate: 115200,
            data_bits: DataBits::Eight,
            parity: Parity::None,
            stop_bits: StopBits::One,
            flow_control: FlowControl::None,
            lf_is_newline: true,
            // What the Enter key sends in the terminal.
            line_ending: LineEnding::Cr,
        }
    }
}

impl SerialConfig {
    pub fn summary(&self) -> String {
        let parity = match self.parity {
            Parity::None => 'N',
            Parity::Even => 'E',
            Parity::Odd => 'O',
        };
        let (data, stop) = (u8::from(self.data_bits), u8::from(self.stop_bits));
        format!("{} · {} {data}{parity}{stop}", self.port, self.baud_rate)
    }

    pub fn open(&self) -> io::Result<Box<dyn Port>> {
        let port = serialport::new(&self.port, self.baud_rate)
            .data_bits(self.data_bits)
            .parity(self.parity)
            .stop_bits(self.stop_bits)
            .flow_control(self.flow_control)
            .timeout(Duration::from_millis(10))
            .open()
            .map_err(|e| io::Error::other(self.explain(&e)))?;
        Ok(Box::new(port))
    }

    fn explain(&self, error: &serialport::Error) -> String {
        let listed = available_ports().iter().any(|p| p.name.eq_ignore_ascii_case(&self.port));
        if listed { format!("Cannot open {}: {error}", self.port) } else { format!("{} not found", self.port) }
    }
}

impl Port for Box<dyn serialport::SerialPort> {}

pub struct PortInfo {
    pub name: String,
    pub description: String,
}

pub fn available_ports() -> Vec<PortInfo> {
    let mut ports: Vec<_> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        // macOS lists every port twice, and these wait for a carrier signal.
        .filter(|p| !p.port_name.starts_with("/dev/tty."))
        .map(|p| PortInfo {
            description: match p.port_type {
                serialport::SerialPortType::UsbPort(usb) => usb.product.unwrap_or_default(),
                serialport::SerialPortType::BluetoothPort => "Bluetooth".into(),
                _ => String::new(),
            },
            name: p.port_name,
        })
        .collect();
    // COM10 comes after COM9.
    ports.sort_by_key(|p| (p.name.len(), p.name.clone()));
    ports
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_is_compact() {
        let config = SerialConfig { port: "COM7".into(), ..Default::default() };
        assert_eq!(config.summary(), "COM7 · 115200 8N1");
    }

    #[test]
    fn missing_port_is_reported_by_name() {
        let config = SerialConfig { port: "COM250".into(), ..Default::default() };
        assert_eq!(config.open().err().unwrap().to_string(), "COM250 not found");
    }
}
