//! What differs between operating systems. Each one provides the same items.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
compile_error!("piggyterm runs on Windows, macOS and Linux");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_stored_and_removed() {
        use credentials::{delete, read, write};
        let name = format!("piggyterm-test-{}", std::process::id());
        assert_eq!(read(&name), None);
        write(&name, "pässword").unwrap();
        let stored = read(&name);
        delete(&name).unwrap();
        assert_eq!(stored.as_deref(), Some("pässword"));
        assert_eq!(read(&name), None);
        delete(&name).unwrap();
    }

    #[test]
    fn local_time_has_a_fixed_shape() {
        let (date, time) = local_time();
        let shape = |text: &str| text.replace(|c: char| c.is_ascii_digit(), "0");
        assert_eq!((shape(&date).as_str(), shape(&time).as_str()), ("0000-00-00", "00:00:00.000"));
        assert!(date.as_str() > "2025");
    }

    #[test]
    fn the_fonts_of_the_system_are_found() {
        for font in fonts() {
            assert!(font.is_file(), "{}", font.display());
        }
    }
}
