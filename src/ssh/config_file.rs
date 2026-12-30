//! Hosts from the OpenSSH client configuration, `~/.ssh/config`.

use std::path::{Path, PathBuf};

use super::{Auth, SshConfig};

/// A host the user can pick.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub alias: String,
    pub config: SshConfig,
    /// It is only reachable through another host, which is not supported.
    pub needs_jump: bool,
}

/// Reads the hosts, or none when there is no such file.
pub fn hosts(dir: &Path) -> Vec<Host> {
    let mut lines = Vec::new();
    read(dir, &dir.join("config"), 0, &mut lines);
    let mut aliases: Vec<&str> = Vec::new();
    for (_, value) in lines.iter().filter(|(key, _)| key == "host") {
        for alias in words(value).filter(|a| !a.contains(['*', '?', '!'])) {
            if !aliases.contains(&alias) {
                aliases.push(alias);
            }
        }
    }
    aliases.into_iter().map(|alias| resolve(alias, &lines, dir)).collect()
}

/// Splits a file into lower case keywords and their values, following includes.
fn read(dir: &Path, file: &Path, depth: usize, lines: &mut Vec<(String, String)>) {
    let Ok(text) = std::fs::read_to_string(file) else { return };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (key, value) = line.split_once(|c: char| c.is_whitespace() || c == '=').unwrap_or((line, ""));
        let key = key.to_lowercase();
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=').to_owned();
        if key != "include" {
            lines.push((key, value));
        } else if depth < 8 {
            for file in words(&value).flat_map(|pattern| matching_files(&expand(pattern, dir))) {
                read(dir, &file, depth + 1, lines);
            }
        }
    }
}

/// The files a path stands for. Only its last part can have wildcards.
fn matching_files(path: &Path) -> Vec<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if !name.contains(['*', '?']) {
        return vec![path.to_owned()];
    }
    let entries = path.parent().and_then(|dir| std::fs::read_dir(dir).ok());
    let mut files: Vec<_> = entries
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_file() && matches(&name, &p.file_name().unwrap_or_default().to_string_lossy()))
        .collect();
    files.sort();
    files
}

/// Like OpenSSH, uses the first value found for each keyword.
fn resolve(alias: &str, lines: &[(String, String)], dir: &Path) -> Host {
    let mut applies = true;
    let mut found: Vec<(&str, &str)> = Vec::new();
    for (key, value) in lines {
        match key.as_str() {
            "host" => {
                let denied = words(value).any(|p| p.strip_prefix('!').is_some_and(|p| matches(p, alias)));
                applies = !denied && words(value).any(|p| matches(p, alias));
            }
            // Conditions other than "all" are not evaluated, so what follows is skipped.
            "match" => applies = value.trim().eq_ignore_ascii_case("all"),
            _ if applies && !found.iter().any(|(k, _)| k == key) => found.push((key, value)),
            _ => {}
        }
    }
    let get = |key: &str| {
        let value = found.iter().find(|(k, _)| *k == key)?.1.trim();
        Some(value.trim_matches('"')).filter(|v| !v.is_empty())
    };
    let used = |key: &str| get(key).is_some_and(|v| !v.eq_ignore_ascii_case("none"));
    let config = SshConfig {
        host: get("hostname").map_or(alias.to_owned(), |h| h.replace("%h", alias)),
        port: get("port").and_then(|p| p.parse().ok()).unwrap_or(22),
        user: get("user").map(str::to_owned).or_else(|| std::env::var("USERNAME").ok()).unwrap_or_default(),
        auth: Auth::Key,
        key_file: get("identityfile")
            .filter(|_| used("identityfile"))
            .map_or(String::new(), |f| expand(f, dir).to_string_lossy().into_owned()),
    };
    Host { alias: alias.to_owned(), config, needs_jump: used("proxyjump") || used("proxycommand") }
}

/// Replaces the home folder, and takes other relative paths from `dir`.
pub fn expand(path: &str, dir: &Path) -> PathBuf {
    let home = dir.parent().unwrap_or(dir);
    let path = path.replace("%d", &home.to_string_lossy());
    match path.strip_prefix('~') {
        Some(rest) => home.join(rest.trim_start_matches(['/', '\\'])),
        None => dir.join(path),
    }
}

/// Words separated by spaces, with optional quotes.
pub fn words(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        let (word, after) = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        rest = after;
        (!word.is_empty()).then_some(word)
    })
}

/// Matches `*` and `?`, ignoring case.
fn matches(pattern: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match (p.first(), t.first()) {
            (None, None) => true,
            (Some('*'), _) => go(&p[1..], t) || (!t.is_empty() && go(p, &t[1..])),
            (Some('?'), Some(_)) => go(&p[1..], &t[1..]),
            (Some(a), Some(b)) => a == b && go(&p[1..], &t[1..]),
            _ => false,
        }
    }
    let chars = |s: &str| s.to_lowercase().chars().collect::<Vec<_>>();
    go(&chars(pattern), &chars(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::tests::TempDir;

    #[test]
    fn hosts_are_read_like_openssh_does() {
        let home = TempDir::new();
        let dir = home.0.join(".ssh");
        std::fs::create_dir_all(dir.join("conf.d")).unwrap();
        let config = "# mine\nInclude conf.d/*.conf\n\nHost web  \"db\"\n  HostName = %h.example.com\n  Port 2222\n  \
                      IdentityFile \"~/.ssh/my key\"\n\nHost inner\n  ProxyJump web\n\nHost *\n  User admin\n  Port 9\n\
                      Match host web\n  User nobody\n";
        std::fs::write(dir.join("config"), config).unwrap();
        std::fs::write(dir.join("conf.d/a.conf"), "Host lab\n User root\n").unwrap();
        std::fs::write(dir.join("conf.d/b.txt"), "Host ignored\n").unwrap();

        let hosts = hosts(&dir);
        let names: Vec<_> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["lab", "web", "db", "inner"]);
        let show = |h: &Host| format!("{}@{}:{}", h.config.user, h.config.host, h.config.port);
        assert_eq!(show(&hosts[0]), "root@lab:9");
        assert_eq!(show(&hosts[2]), "admin@db.example.com:2222");
        assert_eq!(Path::new(&hosts[1].config.key_file), dir.join("my key"));
        assert!(hosts[3].needs_jump && !hosts[1].needs_jump);
    }

    #[test]
    fn a_missing_file_has_no_hosts() {
        assert!(hosts(&TempDir::new().0).is_empty());
    }
}
