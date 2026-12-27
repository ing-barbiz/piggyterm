//! Finds a serial port by its USB device, as its name can change.

use std::fmt;

use serde::{Deserialize, Serialize};
use serialport::UsbPortInfo;

use crate::serial::PortInfo;

/// How a session finds its serial port.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindBy {
    #[default]
    Name,
    /// The USB device with the same serial number.
    Device,
    /// Any USB device of the same model.
    Model,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UsbId {
    pub vendor: u16,
    pub product: u16,
    /// Not all devices have one.
    pub serial: Option<String>,
    /// Tells apart the ports of a device that has several.
    pub interface: Option<u8>,
}

impl fmt::Display for UsbId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:04x}:{:04x}", self.vendor, self.product)
    }
}

impl UsbId {
    pub fn new(info: &UsbPortInfo) -> Self {
        const FTDI: u16 = 0x0403;
        let mut serial = info.serial_number.as_deref().map(str::trim).unwrap_or_default();
        let mut interface = info.interface;
        if cfg!(windows) {
            // Without a serial number, Windows makes up an address, and its first digits end up here.
            if serial.len() < 3 {
                serial = "";
            }
            // The driver of FTDI adds the port to the serial number, as a letter.
            if info.vid == FTDI && serial.len() == 9 && matches!(serial.as_bytes()[8], b'A'..=b'D') {
                interface = Some(serial.as_bytes()[8] - b'A');
                serial = &serial[..8];
            }
        }
        let serial = (!serial.is_empty()).then(|| serial.to_owned());
        Self { vendor: info.vid, product: info.pid, serial, interface }
    }

    /// Reads the vendor and the product, such as `0483:3754`.
    pub fn parse_model(text: &str) -> Option<(u16, u16)> {
        let (vendor, product) = text.trim().split_once(':')?;
        let number = |text| u16::from_str_radix(text, 16).ok();
        Some((number(vendor)?, number(product)?))
    }

    fn is_model_of(&self, other: &Self) -> bool {
        (self.vendor, self.product) == (other.vendor, other.product)
    }

    /// Whether the two could be the same port, for sessions whose devices are not connected.
    pub fn may_be(&self, by: FindBy, other: &Self, other_by: FindBy) -> bool {
        let both_devices = by == FindBy::Device && other_by == FindBy::Device;
        self.is_model_of(other) && self.interface == other.interface && (!both_devices || self.serial == other.serial)
    }

    /// The name that the port has now.
    pub fn find(&self, by: FindBy, ports: &[PortInfo]) -> Result<String, String> {
        let is_wanted = |id: &Self| self.is_model_of(id) && (by == FindBy::Model || self.serial == id.serial);
        let mut found: Vec<_> =
            ports.iter().filter_map(|p| Some((p, p.usb.as_ref().filter(|id| is_wanted(id))?))).collect();
        if found.len() > 1 {
            // macOS can count from the interface after the one of the other systems.
            let distance = |id: &Self| match (id.interface, self.interface) {
                (Some(a), Some(b)) => a.abs_diff(b),
                (None, None) => 0,
                _ => u8::MAX,
            };
            let nearest = found.iter().map(|(_, id)| distance(id)).min().unwrap_or_default();
            found.retain(|(_, id)| distance(id) == nearest);
        }
        match (found.as_slice(), &self.serial, by) {
            ([(port, _)], ..) => Ok(port.name.clone()),
            ([], Some(serial), FindBy::Device) => Err(format!("USB device {serial} not found")),
            ([], ..) => Err(format!("No USB device {self} found")),
            (several, ..) => {
                let names: Vec<_> = several.iter().map(|(p, _)| p.name.as_str()).collect();
                Err(format!("{} are all USB devices {self}. Leave only one", names.join(", ")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(serial: &str, interface: Option<u8>) -> UsbId {
        let serial = (!serial.is_empty()).then(|| serial.to_owned());
        UsbId { vendor: 0x0483, product: 0x3754, serial, interface }
    }

    fn port(name: &str, usb: Option<UsbId>) -> PortInfo {
        PortInfo { name: name.into(), description: String::new(), usb }
    }

    #[test]
    fn a_device_is_found_under_any_name() {
        let ports = [port("COM1", None), port("COM9", Some(id("B", Some(1)))), port("COM4", Some(id("A", Some(1))))];
        let find = |id: UsbId, by| id.find(by, &ports);
        assert_eq!(find(id("A", Some(1)), FindBy::Device).unwrap(), "COM4");
        // The number can differ between systems, and does not matter when there is one port.
        assert_eq!(find(id("A", Some(2)), FindBy::Device).unwrap(), "COM4");
        assert_eq!(find(id("C", Some(1)), FindBy::Device).unwrap_err(), "USB device C not found");
        let several = find(id("C", Some(1)), FindBy::Model).unwrap_err();
        assert_eq!(several, "COM9, COM4 are all USB devices 0483:3754. Leave only one");
        assert_eq!(id("C", None).find(FindBy::Model, &ports[1..2]).unwrap(), "COM9");
        assert_eq!(id("C", None).find(FindBy::Model, &ports[..1]).unwrap_err(), "No USB device 0483:3754 found");
    }

    #[test]
    fn the_ports_of_one_device_are_told_apart() {
        let ports = [port("COM5", Some(id("A", Some(0)))), port("COM6", Some(id("A", Some(2))))];
        for by in [FindBy::Device, FindBy::Model] {
            assert_eq!(id("A", Some(0)).find(by, &ports).unwrap(), "COM5");
            assert_eq!(id("A", Some(2)).find(by, &ports).unwrap(), "COM6");
            assert_eq!(id("A", Some(3)).find(by, &ports).unwrap(), "COM6");
            assert!(id("A", None).find(by, &ports).is_err());
        }
    }

    #[test]
    fn made_up_serial_numbers_are_ignored() {
        let info = |vid, serial: &str| UsbPortInfo {
            vid,
            pid: 0x6001,
            serial_number: Some(serial.into()),
            manufacturer: None,
            product: None,
            interface: None,
        };
        let read = |vid, serial| {
            let id = UsbId::new(&info(vid, serial));
            (id.serial.unwrap_or_default(), id.interface)
        };
        assert_eq!(read(0x1a86, ""), (String::new(), None));
        assert_eq!(read(0x1a86, "0001"), ("0001".into(), None));
        if cfg!(windows) {
            assert_eq!(read(0x1a86, "5"), (String::new(), None));
            assert_eq!(read(0x0403, "A702TB52B"), ("A702TB52".into(), Some(1)));
        }
        assert_eq!(UsbId::parse_model("0483:3754"), Some((0x0483, 0x3754)));
        assert_eq!(UsbId::parse_model("0483"), None);
    }
}
