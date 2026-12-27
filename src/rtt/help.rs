//! What to tell the user when something that piggyterm needs is missing.

/// Messages that come with a page to open. Short, to fit in the status bar.
pub const NO_JLINK_SOFTWARE: &str = "Install the J-Link software from";
pub const NO_ST_DRIVER: &str = "Install the ST-Link driver from";
pub const NO_USB_ACCESS: &str = "Linux blocks this probe.";

/// The vendor of ST-Link probes.
const ST: u16 = 0x0483;

/// What to write on the link for a message, and the page it opens.
pub fn link(message: &str) -> Option<(&'static str, &'static str)> {
    match message {
        NO_JLINK_SOFTWARE => Some(("segger.com", "https://www.segger.com")),
        NO_ST_DRIVER => Some(("st.com", "https://www.st.com")),
        NO_USB_ACCESS => {
            Some(("How to fix", "https://github.com/ing-barbiz/piggyterm#access-to-the-hardware-on-linux"))
        }
        _ => None,
    }
}

/// Windows finds a probe without its driver, and then cannot open it. These errors all name the driver.
pub fn is_driver_missing(vendor: u16, error: &str) -> bool {
    cfg!(windows) && vendor == ST && error.to_lowercase().contains("driver")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_things_have_a_page() {
        for message in [NO_JLINK_SOFTWARE, NO_ST_DRIVER, NO_USB_ACCESS] {
            let (label, page) = link(message).unwrap();
            assert!(!label.is_empty() && page.starts_with("https://"));
        }
        assert_eq!(link("No J-Link found"), None);
    }

    #[test]
    fn a_missing_driver_is_recognized() {
        // As written by the USB library.
        for error in [
            "incompatible driver is installed for this device",
            "incompatible driver is installed for this interface",
            "could not determine driver for interface",
            "Could not find DeviceInterfaceGUIDs in registry. WinUSB driver may not be correctly installed for this interface.",
        ] {
            assert_eq!(is_driver_missing(ST, error), cfg!(windows), "{error}");
            // Other vendors have other drivers.
            assert!(!is_driver_missing(0x0d28, error));
        }
        assert!(!is_driver_missing(ST, "device is in use"));
    }
}
