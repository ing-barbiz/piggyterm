//! Serial port settings.

use std::io::{self, Read, Write};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serialport::{DataBits, FlowControl, Parity, StopBits};

use crate::connection::{Lines, Port, is_idle};
use crate::platform;
use crate::session::LineEnding;
use crate::usb::{FindBy, UsbId};

/// Suggestions. Which speeds work depends on the adapter, and no system can list them all.
pub const BAUD_RATES: [u32; 21] = [
    300, 600, 1200, 2400, 4800, 9600, 14400, 19200, 28800, 38400, 57600, 74880, 115200, 230400, 250000, 460800, 500000,
    921600, 1000000, 2000000, 3000000,
];
pub const PARITIES: [(Parity, &str); 3] = [(Parity::None, "None"), (Parity::Even, "Even"), (Parity::Odd, "Odd")];
pub const FLOW_CONTROLS: [(FlowControl, &str); 3] =
    [(FlowControl::None, "None"), (FlowControl::Hardware, "RTS/CTS"), (FlowControl::Software, "XON/XOFF")];

#[derive(Clone, Debug, PartialEq)]
pub struct SerialConfig {
    /// The name when it was chosen, which can change if it is found by its USB device.
    pub port: String,
    pub find_by: FindBy,
    /// Set unless it is found by its name.
    pub usb: Option<UsbId>,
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
            find_by: FindBy::Name,
            usb: None,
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
        let port = match &self.usb {
            Some(UsbId { serial: Some(serial), .. }) if self.find_by == FindBy::Device => format!("USB {serial}"),
            Some(usb) => format!("USB {usb}"),
            None => self.port.clone(),
        };
        format!("{port} · {} {data}{parity}{stop}", self.baud_rate)
    }

    /// Without what the way to find the port does not use.
    pub fn to_save(&self) -> Self {
        let mut usb = self.usb.clone().filter(|_| self.find_by != FindBy::Name);
        if let Some(usb) = usb.as_mut().filter(|_| self.find_by == FindBy::Model) {
            usb.serial = None;
        }
        Self { port: self.port.trim().to_owned(), usb, ..self.clone() }
    }

    /// The name that the port has now, among some ports.
    pub fn find(&self, ports: &[PortInfo]) -> Result<String, String> {
        self.usb.as_ref().map_or(Ok(self.port.clone()), |usb| usb.find(self.find_by, ports))
    }

    /// Whether the two use the same port.
    pub fn conflicts(&self, other: &Self) -> bool {
        let same = |a: &str, b: &str| short_name(a).eq_ignore_ascii_case(short_name(b));
        if self.usb.is_none() && other.usb.is_none() {
            return same(&self.port, &other.port);
        }
        let ports = recent_ports();
        match (self.find(&ports), other.find(&ports), &self.usb, &other.usb) {
            (Ok(a), Ok(b), ..) => same(&a, &b),
            (_, _, Some(a), Some(b)) => a.may_be(self.find_by, b, other.find_by),
            _ => false,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        match (self.find_by, &self.usb) {
            _ if self.port.trim().is_empty() => Err("Enter the port".into()),
            _ if self.baud_rate == 0 => Err("Enter the baud rate".into()),
            (FindBy::Name, _) => Ok(()),
            (_, None) => Err("The USB device is missing".into()),
            (FindBy::Device, Some(usb)) if usb.serial.is_none() => Err("The USB serial number is missing".into()),
            _ => Ok(()),
        }
    }

    pub fn open(&self) -> io::Result<Box<dyn Port>> {
        let name = if self.usb.is_some() { self.find(&available_ports()) } else { Ok(self.port.clone()) };
        let name = name.map_err(io::Error::other)?;
        let port = serialport::new(&name, self.baud_rate)
            .data_bits(self.data_bits)
            .parity(self.parity)
            .stop_bits(self.stop_bits)
            .flow_control(self.flow_control)
            .timeout(Duration::from_millis(10))
            .open()
            .map_err(|e| io::Error::other(explain(&name, self.baud_rate, &e)))?;
        Ok(Box::new(OpenPort { port, device: platform::port_device(&name), name, checked: Instant::now() }))
    }
}

fn explain(name: &str, baud_rate: u32, error: &serialport::Error) -> String {
    let listed = available_ports().iter().any(|p| p.name.eq_ignore_ascii_case(name));
    match error.kind {
        _ if !listed => format!("{name} not found"),
        // Ports in use are reported this way.
        serialport::ErrorKind::NoDevice => format!("Cannot open {name}: {error}"),
        // The driver may refuse the speed.
        _ => format!("Cannot open {name} at {baud_rate} baud: {error}"),
    }
}

/// macOS has two names for each port.
fn short_name(port: &str) -> &str {
    let port = port.trim();
    ["/dev/cu.", "/dev/tty."].iter().find_map(|prefix| port.strip_prefix(prefix)).unwrap_or(port)
}

/// A port that notices when its device is gone. Windows can turn off USB devices while the PC sleeps. They come back
/// with the same port name, but what was open stays on the old device, and some drivers never report an error.
struct OpenPort {
    port: Box<dyn serialport::SerialPort>,
    name: String,
    /// `None` when the system does not tell.
    device: Option<String>,
    checked: Instant,
}

impl OpenPort {
    fn check_device(&mut self) -> io::Result<()> {
        if self.device.is_some() && self.checked.elapsed() > Duration::from_secs(1) {
            self.checked = Instant::now();
            if platform::port_device(&self.name) != self.device {
                return Err(io::Error::other(format!("{} was removed", self.name)));
            }
        }
        Ok(())
    }
}

/// On Windows, some errors of a port whose device is gone look like having nothing to read. The ones of a port that is
/// just idle do not come from the system.
fn reveal(error: io::Error, writing: bool) -> io::Error {
    const SEMAPHORE_TIMEOUT: i32 = 121;
    match error.raw_os_error() {
        // The device may only be slow to take what is sent.
        Some(SEMAPHORE_TIMEOUT) if writing => error,
        Some(_) if cfg!(windows) => io::Error::other(error.to_string()),
        _ => error,
    }
}

impl Read for OpenPort {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let result = self.port.read(buffer).map_err(|e| reveal(e, false));
        if result.as_ref().is_err_and(is_idle) {
            self.check_device()?;
        }
        result
    }
}

impl Write for OpenPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.port.write(bytes).map_err(|e| reveal(e, true))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.port.flush()
    }
}

impl Port for OpenPort {
    fn set_lines(&mut self, lines: Lines) -> io::Result<()> {
        if let Some(on) = lines.dtr {
            self.port.write_data_terminal_ready(on)?;
        }
        if let Some(on) = lines.rts {
            self.port.write_request_to_send(on)?;
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct PortInfo {
    pub name: String,
    pub description: String,
    pub usb: Option<UsbId>,
}

/// The ports, listed again only after a while, for what is drawn all the time.
fn recent_ports() -> Vec<PortInfo> {
    static RECENT: Mutex<Option<(Instant, Vec<PortInfo>)>> = Mutex::new(None);
    let mut recent = RECENT.lock().unwrap();
    match &*recent {
        Some((time, ports)) if time.elapsed() < Duration::from_secs(2) => ports.clone(),
        _ => recent.insert((Instant::now(), available_ports())).1.clone(),
    }
}

pub fn available_ports() -> Vec<PortInfo> {
    let mut ports: Vec<_> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        // macOS lists every port twice, and these wait for a carrier signal.
        .filter(|p| !p.port_name.starts_with("/dev/tty."))
        .map(|p| PortInfo {
            usb: match &p.port_type {
                serialport::SerialPortType::UsbPort(usb) => Some(UsbId::new(usb)),
                _ => None,
            },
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
        assert!(config.check().is_ok());
        assert!(SerialConfig { baud_rate: 0, ..config }.check().is_err());
    }

    #[test]
    fn usb_devices_conflict_when_they_may_be_the_same() {
        let usb = |find_by, serial: &str| SerialConfig {
            port: "COM250".into(),
            find_by,
            // Not a real vendor, so it is never connected.
            usb: Some(UsbId { vendor: 0, product: 1, serial: Some(serial.into()), interface: None }),
            ..Default::default()
        };
        let device = |serial| usb(FindBy::Device, serial);
        assert!(device("A").conflicts(&device("A")));
        assert!(!device("A").conflicts(&device("B")));
        assert!(device("A").conflicts(&usb(FindBy::Model, "B")));
        assert_eq!(device("A").summary(), "USB A · 115200 8N1");
        assert_eq!(usb(FindBy::Model, "A").summary(), "USB 0000:0001 · 115200 8N1");
        assert_eq!(device("A").open().err().unwrap().to_string(), "USB device A not found");
    }

    /// Finds what is plugged in, without opening it.
    #[test]
    fn connected_devices_are_found_after_their_name_changed() {
        let ports = available_ports();
        for port in &ports {
            let Some(usb) = port.usb.clone().filter(|usb| usb.serial.is_some()) else { continue };
            println!("{} {usb} {:?}", port.name, usb.interface);
            let port_before = "COM250".to_owned();
            let config =
                SerialConfig { port: port_before, find_by: FindBy::Device, usb: Some(usb), ..Default::default() };
            assert_eq!(config.find(&ports).as_ref(), Ok(&port.name));
            let by_name = SerialConfig { port: port.name.clone(), ..Default::default() };
            assert!(config.conflicts(&by_name) && by_name.conflicts(&config));
        }
    }

    #[test]
    fn only_what_is_used_is_saved() {
        let usb = UsbId { vendor: 1, product: 2, serial: Some("A".into()), interface: None };
        let saved = |find_by| {
            let config = SerialConfig { port: " COM7 ".into(), find_by, usb: Some(usb.clone()), ..Default::default() };
            config.to_save()
        };
        assert_eq!(saved(FindBy::Name), SerialConfig { port: "COM7".into(), ..Default::default() });
        assert_eq!(saved(FindBy::Device).usb, Some(usb.clone()));
        assert_eq!(saved(FindBy::Model).usb, Some(UsbId { serial: None, ..usb.clone() }));
    }

    #[test]
    fn a_dead_port_is_not_an_idle_one() {
        use std::io::ErrorKind;
        // The pause between two bytes.
        assert!(is_idle(&reveal(io::Error::new(ErrorKind::TimedOut, "Operation timed out"), false)));
        if cfg!(windows) {
            // Aborted, and no answer: what Windows says about a device that is gone.
            for code in [995, 121, 22, 433] {
                let error = reveal(io::Error::from_raw_os_error(code), false);
                assert!(!is_idle(&error), "{error}");
            }
            assert!(is_idle(&reveal(io::Error::from_raw_os_error(121), true)));
            assert!(!is_idle(&reveal(io::Error::from_raw_os_error(995), true)));
        }
    }

    /// Opens every port of this PC, which can restart a board: `cargo test -- --ignored every_port`.
    #[test]
    #[ignore]
    fn every_port_stays_open_until_its_device_changes() {
        for port in available_ports() {
            let config = SerialConfig { port: port.name.to_lowercase(), ..Default::default() };
            let mut open = match serialport::new(&port.name, config.baud_rate).timeout(Duration::from_millis(10)).open()
            {
                Ok(open) => OpenPort {
                    port: open,
                    device: platform::port_device(&config.port),
                    name: config.port,
                    checked: Instant::now(),
                },
                Err(e) => {
                    println!("{}: {e}", port.name);
                    continue;
                }
            };
            println!("{}: {:?}", port.name, open.device);
            assert_eq!(open.device.is_some(), cfg!(windows));
            // Whether it fails within 3 seconds.
            let fails = |open: &mut OpenPort| {
                let start = Instant::now();
                std::iter::repeat_with(|| open.read(&mut [0; 256]))
                    .take_while(|_| start.elapsed() < Duration::from_secs(3))
                    .any(|result| result.is_err_and(|e| !is_idle(&e)))
            };
            assert!(!fails(&mut open));
            if cfg!(windows) {
                // As if the device had come back.
                open.device = Some("another".into());
                assert!(fails(&mut open));
            }
        }
    }

    #[test]
    fn missing_port_is_reported_by_name() {
        let config = SerialConfig { port: "COM250".into(), ..Default::default() };
        assert_eq!(config.open().err().unwrap().to_string(), "COM250 not found");
    }
}
