//! Looks for a newer version on GitHub.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Leads to the page of the latest version, whose address ends with its number.
pub const PAGE: &str = "https://github.com/ing-barbiz/piggyterm/releases/latest";

/// Set when there is a newer version, to its number.
pub type Found = Arc<OnceLock<String>>;

/// Looks once, in the background. Without a network, or when GitHub does not answer, nothing happens.
pub fn check(repaint: impl FnOnce() + Send + 'static) -> Found {
    let found = Found::default();
    let result = found.clone();
    std::thread::spawn(move || {
        if let Some(version) = latest().filter(|v| is_newer(v, env!("CARGO_PKG_VERSION"))) {
            let _ = result.set(version);
            repaint();
        }
    });
    found
}

fn latest() -> Option<String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("piggyterm")
        // The address it leads to is all that is needed.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build();
    let answer = ureq::Agent::from(config).head(PAGE).call().ok()?;
    let address = answer.headers().get("location")?.to_str().ok()?;
    address.rsplit_once("/tag/v").map(|(_, version)| version.to_owned())
}

fn is_newer(version: &str, than: &str) -> bool {
    let parse = |text: &str| -> Option<Vec<u32>> { text.split('.').map(|n| n.parse().ok()).collect() };
    parse(version).zip(parse(than)).is_some_and(|(a, b)| a > b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("1.0.0", "0.9.3"));
        assert!(!is_newer("0.5.1", "0.5.1"));
        assert!(!is_newer("0.5.0", "0.5.1"));
        assert!(!is_newer("0.6.0-beta", "0.5.1"));
    }

    /// Needs the network: `cargo test -- --ignored github`.
    #[test]
    #[ignore]
    fn github_tells_the_latest_version() {
        let version = latest().unwrap();
        assert!(is_newer(&version, "0.5.0"), "{version}");
    }
}
