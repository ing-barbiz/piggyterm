//! ST-Link, CMSIS-DAP and other probes, through probe-rs.

use std::io::{self, ErrorKind, Read, Write};
use std::time::Instant;

use probe_rs::config::Registry;
use probe_rs::probe::list::{Accessibility, Lister, ProbeListItem};
use probe_rs::probe::{DebugProbeInfo, WireProtocol};
use probe_rs::rtt::{self, Rtt, ScanRegion};
use probe_rs::{Permissions, Session};

use super::{IDLE, Interface, ProbeInfo, RttConfig, SEARCH_TIME, Search, help, parse_number, parse_ranges};
use crate::connection::Port;

/// probe-rs needs another USB driver for J-Link, so those go through the SEGGER software.
const SEGGER: u16 = 0x1366;

fn list_with_access() -> Vec<ProbeListItem> {
    Lister::new().list_all_with_access().into_iter().filter(|p| p.info.vendor_id != SEGGER).collect()
}

fn list() -> Vec<DebugProbeInfo> {
    list_with_access().into_iter().map(|p| p.info).collect()
}

/// Whether the system refuses the probe, or all of them without a serial number. Only Linux does.
pub fn all_denied(wanted: &str) -> bool {
    cfg!(target_os = "linux") && are_denied(&list_with_access(), wanted)
}

fn are_denied(probes: &[ProbeListItem], wanted: &str) -> bool {
    let mut wanted =
        probes.iter().filter(|p| wanted.is_empty() || p.info.serial_number.as_deref() == Some(wanted)).peekable();
    wanted.peek().is_some() && wanted.all(|p| p.accessibility == Accessibility::PermissionDenied)
}

pub fn probes() -> Vec<ProbeInfo> {
    let info = |p: DebugProbeInfo| ProbeInfo { serial: p.serial_number.unwrap_or_default(), name: p.identifier };
    let mut probes: Vec<_> = list().into_iter().map(info).collect();
    // One probe can offer several USB interfaces.
    probes.dedup_by(|a, b| a.serial == b.serial);
    probes
}

pub fn targets() -> Vec<String> {
    let registry = Registry::from_builtin_families();
    let mut names: Vec<_> =
        registry.families().iter().flat_map(|f| f.variants.iter().map(|chip| chip.name.clone())).collect();
    names.sort();
    names.dedup();
    names
}

pub fn open(config: &RttConfig) -> Result<Box<dyn Port>, String> {
    let wanted = config.probe.trim();
    let probes = list();
    let info = probes
        .iter()
        .find(|p| wanted.is_empty() || p.serial_number.as_deref() == Some(wanted))
        .ok_or_else(|| if wanted.is_empty() { "No probe found".into() } else { format!("Probe {wanted} not found") })?;
    if all_denied(wanted) {
        return Err(help::NO_USB_ACCESS.into());
    }
    let region = match config.search {
        Search::Automatic => ScanRegion::Ram,
        Search::Ranges => ScanRegion::Ranges(
            parse_ranges(&config.ranges)?
                .iter()
                .map(|r| u64::from(r.start)..u64::from(r.start) + u64::from(r.size))
                .collect(),
        ),
        Search::Exact => ScanRegion::Exact(parse_number(&config.address)?.into()),
    };

    let mut probe = info.open().map_err(|e| match explain(&e) {
        e if help::is_driver_missing(info.vendor_id, &e) => help::NO_ST_DRIVER.to_owned(),
        e => format!("Cannot open {}: {e}", info.identifier),
    })?;
    let protocol = match config.interface {
        Interface::Swd => WireProtocol::Swd,
        Interface::Jtag => WireProtocol::Jtag,
    };
    probe.select_protocol(protocol).map_err(|e| explain(&e))?;
    probe.set_speed(config.speed_khz).map_err(|e| explain(&e))?;
    let mut session = probe
        .attach(config.target.trim(), Permissions::default())
        .map_err(|e| format!("Cannot connect to {}: {}", config.target.trim(), explain(&e)))?;

    let start = Instant::now();
    let mut rtt = loop {
        let mut core = session.core(0).map_err(|e| explain(&e))?;
        match Rtt::attach_region(&mut core, &region) {
            Ok(rtt) => break rtt,
            // The firmware may still be starting.
            Err(rtt::Error::ControlBlockNotFound | rtt::Error::ControlBlockCorrupted(_))
                if start.elapsed() < SEARCH_TIME => {}
            Err(rtt::Error::ControlBlockNotFound) => return Err("RTT control block not found".into()),
            Err(e) => return Err(explain(&e)),
        }
        drop(core);
        std::thread::sleep(IDLE * 20);
    };
    let channel = config.channel as usize;
    if rtt.up_channel(channel).is_none() {
        return Err(format!("The firmware has no RTT channel {channel}"));
    }
    let has_input = rtt.down_channel(channel).is_some();
    Ok(Box::new(ProbePort { session, rtt, channel, has_input }))
}

struct ProbePort {
    session: Session,
    rtt: Rtt,
    channel: usize,
    has_input: bool,
}

impl Port for ProbePort {
    fn accepts_input(&self) -> bool {
        self.has_input
    }
}

impl Read for ProbePort {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut core = self.session.core(0).map_err(|e| io::Error::other(explain(&e)))?;
        let channel = self.rtt.up_channel(self.channel).expect("checked when opened");
        match channel.read(&mut core, buffer).map_err(|e| io::Error::other(explain(&e)))? {
            0 => {
                drop(core);
                std::thread::sleep(IDLE);
                Err(ErrorKind::TimedOut.into())
            }
            n => Ok(n),
        }
    }
}

impl Write for ProbePort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut core = self.session.core(0).map_err(|e| io::Error::other(explain(&e)))?;
        match self.rtt.down_channel(self.channel) {
            Some(channel) => channel.write(&mut core, bytes).map_err(|e| io::Error::other(explain(&e))),
            // The firmware does not read input, so there is nowhere to send it.
            None => Ok(bytes.len()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The innermost cause says the most, and fits the status bar.
fn explain(error: &dyn std::error::Error) -> String {
    let mut cause = error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    cause.to_string().lines().next().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_probes_are_told_from_missing_ones() {
        let probe = |serial: &str, accessibility| {
            let factory = &probe_rs::probe::stlink::StLinkFactory;
            let info = DebugProbeInfo::new("STLink V3", 0x0483, 0x3754, Some(serial.into()), factory, None, false);
            ProbeListItem { info, accessibility }
        };
        let probes = [probe("A", Accessibility::PermissionDenied), probe("B", Accessibility::Accessible)];
        assert!(are_denied(&probes, "A"));
        assert!(!are_denied(&probes, "B") && !are_denied(&probes, "C"));
        // Any probe will do, and one works.
        assert!(!are_denied(&probes, ""));
        assert!(are_denied(&probes[..1], ""));
        assert!(!are_denied(&[], ""));
    }

    #[test]
    fn common_targets_are_known() {
        let targets = targets();
        assert!(targets.iter().any(|t| t == "nRF52840_xxAA"));
        assert!(targets.iter().any(|t| t.starts_with("STM32F407VG")));
    }
}
