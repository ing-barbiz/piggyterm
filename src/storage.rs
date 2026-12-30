//! Files on disk: one TOML file per collection, plus drafts and local settings.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serialport::{DataBits, StopBits};

use crate::modbus::{self, Block, Format, ModbusConfig, Registers, WordOrder};
use crate::rtt::{Interface, Link, RttConfig, Search};
use crate::serial::SerialConfig;
use crate::session::{LineEnding, SavedSession, SessionConfig};
use crate::shell::ShellConfig;
use crate::ssh::{Auth, SshConfig};
use crate::usb::{FindBy, UsbId};

/// Settings of this PC. They stay out of the collection files, which may be shared.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collections_dir: Option<PathBuf>,
    pub active: Vec<String>,
    /// Sessions logged to a file, as `collection/session`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<String>,
    /// Sessions that show when each line came.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub times: Vec<String>,
    /// The size of the text in terminals, when changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_size: Option<f32>,
    /// Whether to leave GitHub alone, and not look for new versions.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skip_update_check: bool,
}

#[derive(Serialize, Deserialize)]
struct FileContent {
    #[serde(default, rename = "session")]
    sessions: Vec<FileSession>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum FileSession {
    Ssh(FileSsh),
    Serial(FileSerial),
    Rtt(FileRtt),
    Modbus(FileModbus),
    Shell(FileShell),
}

#[derive(Serialize, Deserialize)]
struct FileShell {
    name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    command: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    folder: String,
}

#[derive(Serialize, Deserialize)]
struct FileSsh {
    name: String,
    host: String,
    #[serde(default = "default_ssh_port")]
    port: u16,
    user: String,
    #[serde(default)]
    login: Auth,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    key_file: String,
}

impl TryFrom<FileSsh> for SavedSession {
    type Error = String;

    fn try_from(s: FileSsh) -> Result<Self, String> {
        let config = SshConfig { host: s.host, port: s.port, user: s.user, auth: s.login, key_file: s.key_file };
        config.check().map_err(|e| format!("{}: {e}", s.name))?;
        Ok(Self { name: s.name, config: SessionConfig::Ssh(config) })
    }
}

#[derive(Serialize, Deserialize)]
struct FileSerial {
    name: String,
    port: String,
    #[serde(flatten)]
    device: FileDevice,
    #[serde(default = "default_baud_rate")]
    baud_rate: u32,
    #[serde(default = "default_data_bits")]
    data_bits: u8,
    #[serde(default)]
    parity: Parity,
    #[serde(default = "default_stop_bits")]
    stop_bits: u8,
    #[serde(default)]
    flow_control: FlowControl,
    #[serde(default = "default_lf")]
    lf_is_newline: bool,
    #[serde(default = "default_serial_ending")]
    line_ending: LineEnding,
}

/// How to find a serial port that is not found by its name.
#[derive(Default, Serialize, Deserialize)]
struct FileDevice {
    #[serde(skip_serializing_if = "Option::is_none")]
    find_by: Option<FindBy>,
    /// Vendor and product.
    #[serde(skip_serializing_if = "Option::is_none")]
    usb: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usb_serial: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usb_interface: Option<u8>,
}

impl FileDevice {
    fn new(c: &SerialConfig) -> Self {
        let Some(usb) = c.usb.as_ref().filter(|_| c.find_by != FindBy::Name) else { return Self::default() };
        Self {
            find_by: Some(c.find_by),
            usb: Some(usb.to_string()),
            // Not needed for a model, and different for everyone who shares the file.
            usb_serial: usb.serial.clone().filter(|_| c.find_by == FindBy::Device),
            usb_interface: usb.interface,
        }
    }

    fn read(self) -> Result<(FindBy, Option<UsbId>), String> {
        let find_by = self.find_by.unwrap_or_default();
        let Some(text) = self.usb.filter(|_| find_by != FindBy::Name) else { return Ok((find_by, None)) };
        let (vendor, product) =
            UsbId::parse_model(&text).ok_or_else(|| format!("{text} is not a USB device, such as 0483:3754"))?;
        Ok((find_by, Some(UsbId { vendor, product, serial: self.usb_serial, interface: self.usb_interface })))
    }
}

/// Only the fields that the kind of connection uses are written.
#[derive(Serialize, Deserialize)]
struct FileRtt {
    name: String,
    connection: Link,
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    probe: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    interface: Option<Interface>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed_khz: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    search: Option<Search>,
    #[serde(skip_serializing_if = "Option::is_none")]
    search_ranges: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    control_block: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel: Option<u32>,
    #[serde(default = "default_lf")]
    lf_is_newline: bool,
    #[serde(default)]
    line_ending: LineEnding,
}

impl FileRtt {
    fn new(name: String, c: &RttConfig) -> Self {
        let tcp = c.link == Link::Tcp;
        let text = |used: bool, text: &str| (used && !text.trim().is_empty()).then(|| text.trim().to_owned());
        Self {
            name,
            connection: c.link,
            server: text(tcp, &c.server),
            target: text(!tcp, &c.target),
            probe: text(!tcp, &c.probe),
            interface: (!tcp).then_some(c.interface),
            speed_khz: (!tcp).then_some(c.speed_khz),
            search: (!tcp).then_some(c.search),
            search_ranges: text(!tcp && c.search == Search::Ranges, &c.ranges),
            control_block: text(!tcp && c.search == Search::Exact, &c.address),
            channel: (!tcp).then_some(c.channel),
            lf_is_newline: c.lf_is_newline,
            line_ending: c.line_ending,
        }
    }
}

impl TryFrom<FileRtt> for SavedSession {
    type Error = String;

    fn try_from(s: FileRtt) -> Result<Self, String> {
        let default = RttConfig::default();
        let config = RttConfig {
            link: s.connection,
            probe: s.probe.unwrap_or_default(),
            target: s.target.unwrap_or_default(),
            interface: s.interface.unwrap_or_default(),
            speed_khz: s.speed_khz.unwrap_or(default.speed_khz),
            search: s.search.unwrap_or_default(),
            ranges: s.search_ranges.unwrap_or_default(),
            address: s.control_block.unwrap_or_default(),
            channel: s.channel.unwrap_or_default(),
            server: s.server.unwrap_or(default.server),
            lf_is_newline: s.lf_is_newline,
            line_ending: s.line_ending,
        };
        config.check().map_err(|e| format!("{}: {e}", s.name))?;
        Ok(Self { name: s.name, config: SessionConfig::Rtt(config) })
    }
}

/// Only the fields that the kind of connection uses are written.
#[derive(Serialize, Deserialize)]
struct FileModbus {
    name: String,
    connection: modbus::Link,
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<String>,
    #[serde(flatten)]
    device: FileDevice,
    #[serde(skip_serializing_if = "Option::is_none")]
    baud_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parity: Option<Parity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_bits: Option<u8>,
    timeout_ms: Option<u32>,
    unit: Option<u8>,
    registers: Option<Registers>,
    start: Option<u16>,
    count: Option<u16>,
    every_ms: Option<u32>,
    format: Option<Format>,
    word_order: Option<WordOrder>,
}

impl FileModbus {
    fn new(name: String, c: &ModbusConfig) -> Self {
        let rtu = c.link == modbus::Link::Rtu;
        Self {
            name,
            connection: c.link,
            server: (!rtu).then(|| c.server.clone()),
            port: rtu.then(|| c.serial.port.clone()),
            device: if rtu { FileDevice::new(&c.serial) } else { FileDevice::default() },
            baud_rate: rtu.then_some(c.serial.baud_rate),
            parity: rtu.then(|| c.serial.parity.into()),
            stop_bits: rtu.then(|| c.serial.stop_bits.into()),
            timeout_ms: Some(c.timeout_ms),
            unit: Some(c.block.unit),
            registers: Some(c.block.registers),
            start: Some(c.block.start),
            count: Some(c.block.count),
            every_ms: Some(c.every_ms),
            format: Some(c.format),
            word_order: Some(c.word_order),
        }
    }
}

impl TryFrom<FileModbus> for SavedSession {
    type Error = String;

    fn try_from(s: FileModbus) -> Result<Self, String> {
        let default = ModbusConfig::default();
        let stop_bits = s.stop_bits.unwrap_or(default_stop_bits());
        let (find_by, usb) = s.device.read().map_err(|e| format!("{}: {e}", s.name))?;
        let config = ModbusConfig {
            link: s.connection,
            server: s.server.unwrap_or_default(),
            serial: SerialConfig {
                port: s.port.unwrap_or_default(),
                find_by,
                usb,
                baud_rate: s.baud_rate.unwrap_or(default.serial.baud_rate),
                parity: s.parity.unwrap_or_default().into(),
                stop_bits: StopBits::try_from(stop_bits)
                    .map_err(|_| format!("{}: {stop_bits} is not a valid number of stop bits", s.name))?,
                ..default.serial
            },
            timeout_ms: s.timeout_ms.unwrap_or(default.timeout_ms),
            block: Block {
                unit: s.unit.unwrap_or(default.block.unit),
                registers: s.registers.unwrap_or_default(),
                start: s.start.unwrap_or(default.block.start),
                count: s.count.unwrap_or(default.block.count),
            },
            every_ms: s.every_ms.unwrap_or(default.every_ms),
            format: s.format.unwrap_or_default(),
            word_order: s.word_order.unwrap_or_default(),
        };
        config.check().map_err(|e| format!("{}: {e}", s.name))?;
        Ok(Self { name: s.name, config: SessionConfig::Modbus(config) })
    }
}

fn default_ssh_port() -> u16 {
    22
}
fn default_baud_rate() -> u32 {
    115200
}
fn default_data_bits() -> u8 {
    8
}
fn default_stop_bits() -> u8 {
    1
}
fn default_serial_ending() -> LineEnding {
    LineEnding::Cr
}
fn default_lf() -> bool {
    true
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Parity {
    #[default]
    None,
    Even,
    Odd,
}

impl From<serialport::Parity> for Parity {
    fn from(parity: serialport::Parity) -> Self {
        match parity {
            serialport::Parity::None => Self::None,
            serialport::Parity::Even => Self::Even,
            serialport::Parity::Odd => Self::Odd,
        }
    }
}

impl From<Parity> for serialport::Parity {
    fn from(parity: Parity) -> Self {
        match parity {
            Parity::None => Self::None,
            Parity::Even => Self::Even,
            Parity::Odd => Self::Odd,
        }
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FlowControl {
    #[default]
    None,
    RtsCts,
    XonXoff,
}

impl From<&SavedSession> for FileSession {
    fn from(session: &SavedSession) -> Self {
        let c = match &session.config {
            SessionConfig::Serial(c) => c,
            SessionConfig::Ssh(c) => {
                return Self::Ssh(FileSsh {
                    name: session.name.clone(),
                    host: c.host.clone(),
                    port: c.port,
                    user: c.user.clone(),
                    login: c.auth,
                    key_file: if c.auth == Auth::Key { c.key_file.clone() } else { String::new() },
                });
            }
            SessionConfig::Rtt(c) => return Self::Rtt(FileRtt::new(session.name.clone(), c)),
            SessionConfig::Modbus(c) => return Self::Modbus(FileModbus::new(session.name.clone(), c)),
            SessionConfig::Shell(c) => {
                let (command, folder) = (c.command.clone(), c.folder.clone());
                return Self::Shell(FileShell { name: session.name.clone(), command, folder });
            }
        };
        Self::Serial(FileSerial {
            name: session.name.clone(),
            port: c.port.clone(),
            device: FileDevice::new(c),
            baud_rate: c.baud_rate,
            data_bits: c.data_bits.into(),
            parity: c.parity.into(),
            stop_bits: c.stop_bits.into(),
            flow_control: match c.flow_control {
                serialport::FlowControl::None => FlowControl::None,
                serialport::FlowControl::Hardware => FlowControl::RtsCts,
                serialport::FlowControl::Software => FlowControl::XonXoff,
            },
            lf_is_newline: c.lf_is_newline,
            line_ending: c.line_ending,
        })
    }
}

impl TryFrom<FileSession> for SavedSession {
    type Error = String;

    fn try_from(session: FileSession) -> Result<Self, String> {
        let s = match session {
            FileSession::Serial(s) => s,
            FileSession::Ssh(s) => return s.try_into(),
            FileSession::Rtt(s) => return s.try_into(),
            FileSession::Modbus(s) => return s.try_into(),
            FileSession::Shell(s) => {
                let config = ShellConfig { command: s.command, folder: s.folder };
                return Ok(Self { name: s.name, config: SessionConfig::Shell(config) });
            }
        };
        let bits = |what: &str, value: u8| format!("{}: {value} is not a valid number of {what}", s.name);
        let (find_by, usb) = s.device.read().map_err(|e| format!("{}: {e}", s.name))?;
        let config = SerialConfig {
            find_by,
            usb,
            baud_rate: s.baud_rate,
            data_bits: DataBits::try_from(s.data_bits).map_err(|_| bits("data bits", s.data_bits))?,
            parity: s.parity.into(),
            stop_bits: StopBits::try_from(s.stop_bits).map_err(|_| bits("stop bits", s.stop_bits))?,
            flow_control: match s.flow_control {
                FlowControl::None => serialport::FlowControl::None,
                FlowControl::RtsCts => serialport::FlowControl::Hardware,
                FlowControl::XonXoff => serialport::FlowControl::Software,
            },
            lf_is_newline: s.lf_is_newline,
            line_ending: s.line_ending,
            port: s.port,
        };
        if config.find_by != FindBy::Name {
            config.check().map_err(|e| format!("{}: {e}", s.name))?;
        }
        Ok(Self { name: s.name, config: SessionConfig::Serial(config) })
    }
}

pub fn parse(text: &str) -> Result<Vec<SavedSession>, String> {
    let content: FileContent = toml::from_str(text).map_err(|e| e.to_string())?;
    content.sessions.into_iter().map(SavedSession::try_from).collect()
}

pub fn serialize<'a>(sessions: impl Iterator<Item = &'a SavedSession>) -> String {
    let content = FileContent { sessions: sessions.map(FileSession::from).collect() };
    toml::to_string(&content).expect("sessions are always valid TOML")
}

/// Reads a file, treating a missing one as empty.
pub fn read(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        other => other,
    }
}

/// Replaces a file in one step, so that a crash cannot leave half of it.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("toml.tmp");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)
}

/// The collection files in a folder, sorted by name.
pub fn collection_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")))
        .collect();
    files.sort_by_key(|p| collection_name(p).to_lowercase());
    Ok(files)
}

pub fn collection_name(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// Checks a collection name, which is also a file name.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("Enter a name");
    }
    if name.contains(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c)) {
        return Err(r#"These characters are not allowed: < > : " / \ | ? *"#);
    }
    if name.starts_with('.') || name.ends_with('.') || name.chars().count() > 100 {
        return Err("Choose a shorter name that does not start or end with a dot");
    }
    let stem = name.split('.').next().unwrap_or(name).trim().to_uppercase();
    let numbered =
        |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()));
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        return Err("Windows reserves this name. Add another word to it");
    }
    if name.eq_ignore_ascii_case("drafts") {
        return Err("Drafts already exists");
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A new empty folder, removed at the end of the test.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("piggyterm-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let dir = std::env::temp_dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sessions_survive_a_round_trip() {
        let session = SavedSession {
            name: "modem \"A\" è".into(),
            config: SessionConfig::Serial(SerialConfig {
                port: "COM12".into(),
                find_by: FindBy::Name,
                usb: None,
                baud_rate: 9600,
                data_bits: DataBits::Seven,
                parity: serialport::Parity::Even,
                stop_bits: StopBits::Two,
                flow_control: serialport::FlowControl::Hardware,
                lf_is_newline: false,
                line_ending: LineEnding::None,
            }),
        };
        let text = serialize([&session, &session].into_iter());
        assert_eq!(parse(&text).unwrap(), [session.clone(), session]);
    }

    #[test]
    fn ssh_sessions_survive_a_round_trip() {
        let config = SshConfig {
            host: "example.com".into(),
            port: 2222,
            user: "root".into(),
            auth: Auth::Key,
            key_file: "~/keys/lab".into(),
        };
        let session = SavedSession { name: "gateway".into(), config: SessionConfig::Ssh(config) };
        assert_eq!(parse(&serialize([&session].into_iter())).unwrap(), [session]);
        let short = "[[session]]\ntype = \"ssh\"\nname = \"a\"\nhost = \"b\"\nuser = \"c\"\n";
        let expected = SshConfig { host: "b".into(), user: "c".into(), ..Default::default() };
        assert_eq!(parse(short).unwrap()[0].config, SessionConfig::Ssh(expected));
    }

    #[test]
    fn short_files_use_defaults() {
        let sessions = parse("[[session]]\ntype = \"serial\"\nname = \"uart\"\nport = \"COM7\"\n").unwrap();
        let expected = SerialConfig { port: "COM7".into(), ..Default::default() };
        assert_eq!(sessions[0].config, SessionConfig::Serial(expected));
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn rtt_sessions_survive_a_round_trip() {
        let probe = RttConfig {
            link: Link::Probe,
            probe: "0671FF".into(),
            target: "STM32F407VGTx".into(),
            interface: Interface::Jtag,
            speed_khz: 1000,
            search: Search::Ranges,
            ranges: "0x20000000 0x10000, 0x10000000 0x8000".into(),
            channel: 1,
            line_ending: LineEnding::CrLf,
            lf_is_newline: false,
            ..Default::default()
        };
        let exact = RttConfig {
            target: "nRF52840_xxAA".into(),
            search: Search::Exact,
            address: "0x20000400".into(),
            ..Default::default()
        };
        let tcp = RttConfig { link: Link::Tcp, server: "lab:9090".into(), ..Default::default() };
        let sessions = [probe, exact, tcp].map(|c| SavedSession { name: "rtt".into(), config: SessionConfig::Rtt(c) });
        let text = serialize(sessions.iter());
        assert_eq!(parse(&text).unwrap(), sessions, "{text}");
    }

    #[test]
    fn usb_devices_survive_a_round_trip() {
        let usb = |serial: Option<&str>| {
            Some(UsbId { vendor: 0x0483, product: 0x3754, serial: serial.map(Into::into), interface: Some(1) })
        };
        let by_device = SerialConfig {
            port: "COM17".into(),
            find_by: FindBy::Device,
            usb: usb(Some("0012AB")),
            ..Default::default()
        };
        let by_model = SerialConfig { find_by: FindBy::Model, usb: usb(None), ..by_device.clone() };
        let rtu = |serial: &SerialConfig| ModbusConfig {
            link: modbus::Link::Rtu,
            serial: SerialConfig { line_ending: ModbusConfig::default().serial.line_ending, ..serial.clone() },
            ..Default::default()
        };
        let configs = [
            SessionConfig::Modbus(rtu(&by_device)),
            SessionConfig::Modbus(rtu(&by_model)),
            SessionConfig::Serial(by_device),
            SessionConfig::Serial(by_model),
        ];
        let sessions = configs.map(|config| SavedSession { name: "uart".into(), config });
        let text = serialize(sessions.iter());
        assert!(text.contains("usb = \"0483:3754\""), "{text}");
        assert_eq!(parse(&text).unwrap(), sessions);
    }

    #[test]
    fn modbus_sessions_survive_a_round_trip() {
        let serial = SerialConfig {
            port: "COM4".into(),
            baud_rate: 19200,
            parity: serialport::Parity::Even,
            stop_bits: StopBits::Two,
            ..ModbusConfig::default().serial
        };
        let rtu = ModbusConfig { link: modbus::Link::Rtu, serial, timeout_ms: 200, ..Default::default() };
        let tcp = ModbusConfig {
            server: "10.0.0.5".into(),
            block: Block { unit: 3, registers: Registers::DiscreteInputs, start: 100, count: 20 },
            every_ms: 500,
            format: Format::Float32,
            word_order: WordOrder::LowFirst,
            ..Default::default()
        };
        let sessions = [rtu, tcp].map(|c| SavedSession { name: "plc".into(), config: SessionConfig::Modbus(c) });
        let text = serialize(sessions.iter());
        assert_eq!(parse(&text).unwrap(), sessions, "{text}");

        let short = "[[session]]\ntype = \"modbus\"\nname = \"a\"\nconnection = \"tcp\"\nserver = \"plc\"\n";
        let expected = ModbusConfig { server: "plc".into(), ..Default::default() };
        assert_eq!(parse(short).unwrap()[0].config, SessionConfig::Modbus(expected));
        assert!(parse(&format!("{short}count = 126")).is_err());
    }

    #[test]
    fn shells_round_trip() {
        let command = r#""C:\Program Files\Git\bin\bash.exe" -li"#.to_owned();
        let custom = ShellConfig { command, folder: "~/repos".into() };
        let sessions = [ShellConfig::default(), custom]
            .map(|c| SavedSession { name: "local".into(), config: SessionConfig::Shell(c) });
        let text = serialize(sessions.iter());
        assert_eq!(parse(&text).unwrap(), sessions, "{text}");
        assert_eq!(parse("[[session]]\ntype = \"shell\"\nname = \"local\"").unwrap(), sessions[..1]);
    }

    #[test]
    fn invalid_values_are_reported() {
        assert!(parse("[[session]]\ntype = \"serial\"\nname = \"u\"\nport = \"COM7\"\ndata_bits = 12").is_err());
        let by_usb = |fields: &str| {
            let text = format!("[[session]]\ntype = \"serial\"\nname = \"u\"\nport = \"COM7\"\n{fields}");
            parse(&text).map(drop)
        };
        assert!(by_usb("find_by = \"model\"\nusb = \"0483:3754\"").is_ok());
        assert_eq!(by_usb("find_by = \"model\"").unwrap_err(), "u: The USB device is missing");
        assert_eq!(
            by_usb("find_by = \"device\"\nusb = \"0483:3754\"").unwrap_err(),
            "u: The USB serial number is missing"
        );
        assert!(by_usb("find_by = \"model\"\nusb = \"ST\"").is_err());
        assert!(parse("<<<<<<< HEAD").is_err());
    }

    #[test]
    fn names_must_be_valid_files() {
        for bad in ["", "a/b", "COM7", "nul", "com1.lab", "x.", "Drafts"] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        for good in ["Test bench", "COM7 lab", "Società 2.0", "COM12"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
    }
}
