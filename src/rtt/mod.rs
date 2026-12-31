//! RTT settings, and the ways to reach a target.

pub mod help;
mod jlink;
mod probe;
mod terminals;

use std::io;
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::connection::Port;
use crate::session::LineEnding;

/// How long to look for the control block before reporting that it is missing.
const SEARCH_TIME: Duration = Duration::from_secs(4);
/// Pause between polls of an idle target.
const IDLE: Duration = Duration::from_millis(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    /// Through the SEGGER software installed on this PC.
    #[default]
    JLink,
    /// ST-Link, CMSIS-DAP and the other probes that probe-rs supports.
    Probe,
    /// An RTT server that is already running.
    Tcp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Search {
    #[default]
    Automatic,
    Ranges,
    Exact,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interface {
    #[default]
    Swd,
    Jtag,
}

pub const LINKS: [(Link, &str); 3] =
    [(Link::JLink, "J-Link"), (Link::Probe, "ST-Link / CMSIS-DAP"), (Link::Tcp, "TCP server")];
pub const SEARCHES: [(Search, &str); 3] =
    [(Search::Automatic, "Automatic"), (Search::Ranges, "Address ranges"), (Search::Exact, "Exact address")];
pub const INTERFACES: [(Interface, &str); 2] = [(Interface::Swd, "SWD"), (Interface::Jtag, "JTAG")];
pub const SPEEDS: [u32; 6] = [500, 1000, 2000, 4000, 8000, 12000];

#[derive(Clone, Debug, PartialEq)]
pub struct RttConfig {
    pub link: Link,
    /// Serial number of the probe, or empty for the only one connected.
    pub probe: String,
    pub target: String,
    pub interface: Interface,
    pub speed_khz: u32,
    pub search: Search,
    /// Start and size of each range, such as `0x20000000 0x10000, 0x10000000 0x8000`.
    pub ranges: String,
    /// Address of the control block, `_SEGGER_RTT` in the map file.
    pub address: String,
    pub channel: u32,
    pub server: String,
    pub lf_is_newline: bool,
    pub line_ending: LineEnding,
}

impl Default for RttConfig {
    fn default() -> Self {
        Self {
            link: Link::JLink,
            probe: String::new(),
            target: String::new(),
            interface: Interface::Swd,
            speed_khz: 4000,
            search: Search::Automatic,
            ranges: String::new(),
            address: String::new(),
            channel: 0,
            server: "localhost:19021".into(),
            lf_is_newline: true,
            line_ending: LineEnding::Lf,
        }
    }
}

impl RttConfig {
    pub fn default_name(&self) -> String {
        if self.link == Link::Tcp { self.server.clone() } else { self.target.clone() }
    }

    pub fn summary(&self) -> String {
        let link = LINKS.iter().find(|(l, _)| *l == self.link).unwrap().1;
        match self.link {
            Link::Tcp => format!("RTT · {}", self.server),
            _ => format!("{} · {link} · channel {}", self.target, self.channel),
        }
    }

    /// Finds mistakes that would never connect.
    pub fn check(&self) -> Result<(), String> {
        if self.link == Link::Tcp {
            let port = self.server.rsplit_once(':').filter(|(host, _)| !host.is_empty()).map(|(_, port)| port);
            return match port.map(str::parse::<u16>) {
                Some(Ok(1..)) => Ok(()),
                _ => Err("Write the server as host:port".into()),
            };
        }
        if self.target.trim().is_empty() {
            return Err("Enter the target".into());
        }
        match self.search {
            Search::Automatic => Ok(()),
            Search::Ranges => parse_ranges(&self.ranges).map(drop),
            Search::Exact => parse_number(&self.address).map(drop),
        }
    }

    pub fn open(&self) -> io::Result<Box<dyn Port>> {
        self.check().map_err(io::Error::other)?;
        match self.link {
            Link::JLink => jlink::open(self),
            Link::Probe => probe::open(self),
            Link::Tcp => crate::tcp::open(&self.server, "RTT server"),
        }
        .map(|port| Box::new(terminals::Labeled::new(port)) as Box<dyn Port>)
        .map_err(io::Error::other)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub start: u32,
    pub size: u32,
}

pub fn parse_number(text: &str) -> Result<u32, String> {
    let clean = text.trim().replace('_', "");
    let parsed = match clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => clean.parse(),
    };
    match text.trim() {
        "" => Err("Enter an address, such as 0x20000000".into()),
        shown => parsed.map_err(|_| format!("{shown} is not a 32-bit number, such as 0x20000000")),
    }
}

pub fn parse_ranges(text: &str) -> Result<Vec<Range>, String> {
    let parse = |part: &str| {
        let words: Vec<_> = part.split_whitespace().collect();
        let [start, size] = words[..] else {
            return Err("Write each range as start and size, such as 0x20000000 0x10000".to_owned());
        };
        let range = Range { start: parse_number(start)?, size: parse_number(size)? };
        if range.size == 0 || u64::from(range.start) + u64::from(range.size) > 1 << 32 {
            return Err(format!("{size} is not a valid size for {start}"));
        }
        Ok(range)
    };
    text.trim().trim_end_matches(',').split(',').map(parse).collect()
}

/// A connected probe.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeInfo {
    pub serial: String,
    pub name: String,
}

pub fn probes(link: Link) -> Vec<ProbeInfo> {
    match link {
        Link::JLink => jlink::probes(),
        Link::Probe => probe::probes(),
        Link::Tcp => Vec::new(),
    }
}

/// Pretends that the SEGGER software is missing, for `--demo no-jlink`.
pub fn hide_jlink_software() {
    jlink::HIDDEN.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// What has to be installed or allowed before a link can work, as far as is known without connecting.
pub fn missing(link: Link) -> Option<&'static str> {
    match link {
        Link::JLink => (!jlink::is_installed()).then_some(help::NO_JLINK_SOFTWARE),
        Link::Probe => probe::all_denied("").then_some(help::NO_USB_ACCESS),
        Link::Tcp => None,
    }
}

/// The targets a link knows. Loads them in the background, and returns `None` meanwhile.
pub fn targets(link: Link, loaded: impl FnOnce() + Send + 'static) -> Option<&'static [String]> {
    static LISTS: [OnceLock<Vec<String>>; 2] = [const { OnceLock::new() }; 2];
    static STARTED: [std::sync::Once; 2] = [const { std::sync::Once::new() }; 2];
    let (index, load): (_, fn() -> Vec<String>) = match link {
        // Not loaded, so that they are once it gets installed.
        Link::JLink if !jlink::is_installed() => return Some(&[]),
        Link::JLink => (0, jlink::targets),
        Link::Probe => (1, probe::targets),
        Link::Tcp => return Some(&[]),
    };
    STARTED[index].call_once(|| {
        std::thread::spawn(move || {
            let _ = LISTS[index].set(load());
            loaded();
        });
    });
    LISTS[index].get().map(Vec::as_slice)
}

/// Targets containing every word the user typed, best first. Only letters and digits count.
/// When there are none, the text may be a full part number, longer than the names in the list.
pub fn matching<'a>(targets: &'a [String], text: &str) -> Vec<&'a str> {
    let words: Vec<_> = text.split_whitespace().map(plain).collect();
    let place = |target: &str| {
        let target = plain(target);
        words.iter().try_fold(0, |sum, word| Some(sum + target.find(word)?))
    };
    let mut found: Vec<_> = targets.iter().filter_map(|t| Some((place(t)?, t.len(), t.as_str()))).collect();
    found.sort();
    if found.is_empty() { shortened(targets, &words.concat()) } else { found.into_iter().map(|(.., t)| t).collect() }
}

/// False when the target comes from the list of another link, which can have another name for it.
pub fn is_listed(targets: &[String], target: &str) -> bool {
    targets.is_empty() || target.is_empty() || targets.iter().any(|t| t.eq_ignore_ascii_case(target))
}

/// The names to use in place of one that is not in the list, for the end of an error.
fn suggestion(targets: &[String], target: &str) -> String {
    match &matching(targets, target)[..] {
        [] => String::new(),
        [name] => format!(". Edit the session and choose {name}"),
        [first, second] => format!(". Edit the session and choose {first} or {second}"),
        [first, second, ..] => format!(". Edit the session and choose one such as {first} or {second}"),
    }
}

fn plain(text: &str) -> String {
    text.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// The longest names that `part` starts with, such as STM32F407VG for STM32F407VGT6.
/// An x in a name stands for any character.
fn shortened<'a>(targets: &'a [String], part: &str) -> Vec<&'a str> {
    let begins =
        |name: &str| name.len() <= part.len() && name.chars().zip(part.chars()).all(|(n, p)| n == p || n == 'x');
    let found: Vec<_> =
        targets.iter().map(|t| (plain(t).len(), t)).filter(|(len, t)| *len > 5 && begins(&plain(t))).collect();
    let longest = found.iter().map(|(len, _)| *len).max();
    found.iter().filter(|(len, _)| Some(*len) == longest).map(|(_, t)| t.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_start_and_size() {
        let ranges = parse_ranges("0x20000000 0x10000, 0x1000_0000  32768,").unwrap();
        let expected = [(0x2000_0000, 0x10000), (0x1000_0000, 0x8000)].map(|(start, size)| Range { start, size });
        assert_eq!(ranges, expected);
        assert!(parse_ranges("0xffff0000 0x10000").is_ok());
        for bad in ["", "0x20000000", "0x20000000-0x20010000", "0x20000000 0", "0xffff0000 0x10001", "x y"] {
            assert!(parse_ranges(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn mistakes_are_found_before_connecting() {
        let probe = RttConfig { target: "nRF52840_xxAA".into(), ..Default::default() };
        assert!(probe.check().is_ok());
        assert!(RttConfig { search: Search::Exact, ..probe.clone() }.check().is_err());
        assert!(RttConfig { target: " ".into(), ..probe }.check().is_err());
        for (server, valid) in [("localhost:19021", true), ("localhost", false), (":1", false), ("a:0", false)] {
            let config = RttConfig { link: Link::Tcp, server: server.into(), ..Default::default() };
            assert_eq!(config.check().is_ok(), valid, "{server}");
        }
    }

    #[test]
    fn target_matches_start_with_the_closest() {
        let targets = ["STM32F407VG", "XSTM32F4", "STM32F4", "nRF52840_xxAA"].map(String::from);
        assert_eq!(matching(&targets, "stm32f4"), ["STM32F4", "STM32F407VG", "XSTM32F4"]);
        assert_eq!(matching(&targets, "52840"), ["nRF52840_xxAA"]);
        assert_eq!(matching(&targets, " xxaa NRF "), ["nRF52840_xxAA"]);
        assert_eq!(matching(&targets, "").len(), 4);
        assert!(matching(&targets, "stm32 nrf").is_empty());
        for text in ["nrf52840xxaa", "nRF52840-xxAA", "nrf-52840"] {
            assert_eq!(matching(&targets, text), ["nRF52840_xxAA"], "{text}");
        }
    }

    #[test]
    fn names_of_another_link_are_noticed() {
        let targets = ["nRF54L15_M33", "nRF54L15_RV32", "nRF52840_xxAA", "STM32F407VG"].map(String::from);
        assert!(is_listed(&targets, "NRF54L15_m33") && is_listed(&targets, "") && is_listed(&[], "nRF54L15"));
        assert!(!is_listed(&targets, "nRF54L15"));
        let choose = ". Edit the session and choose ";
        assert_eq!(suggestion(&targets, "nRF54L15"), format!("{choose}nRF54L15_M33 or nRF54L15_RV32"));
        assert_eq!(suggestion(&targets, "STM32F407VGTx"), format!("{choose}STM32F407VG"));
        assert_eq!(suggestion(&targets, "nRF"), format!("{choose}one such as nRF54L15_M33 or nRF52840_xxAA"));
        assert_eq!(suggestion(&targets, "RP2040"), "");
    }

    #[test]
    fn full_part_numbers_find_their_target() {
        let targets = ["STM32F4", "STM32F407VE", "STM32F407VG", "EFR32BG1BxxxF256", "Cortex-M3"].map(String::from);
        assert_eq!(matching(&targets, "STM32F407VGT6"), ["STM32F407VG"]);
        assert_eq!(matching(&targets, "EFR32BG1B232F256GM48"), ["EFR32BG1BxxxF256"]);
        assert!(matching(&targets, "STM32H7").is_empty());
        assert!(matching(&targets, "nrf52840").is_empty());
    }
}
