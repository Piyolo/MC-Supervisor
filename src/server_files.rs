//! Read-only helpers over the server folder's player files.
//!
//! The GUI's whitelist/bans rail calls these on every refresh. Each helper
//! reads the file on every call — no caching — so the rail always shows
//! what is on disk right now.

use std::fs;
use std::path::Path;

/// Is the whitelist switched on in `server.properties` (`white-list=`)?
/// `None` when the file or the key is missing, or the value is not
/// `true`/`false`.
pub fn whitelist_enabled(server_dir: &Path) -> Option<bool> {
    match property(server_dir, "white-list")?.as_str() {
        v if v.eq_ignore_ascii_case("true") => Some(true),
        v if v.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

/// `max-players` from `server.properties` — the denominator of the
/// dashboard's `players n/max` chip. `None` when missing or malformed.
pub fn max_players(server_dir: &Path) -> Option<u32> {
    property(server_dir, "max-players")?.parse().ok()
}

/// `server-port` from `server.properties`. `None` when missing or malformed.
pub fn port(server_dir: &Path) -> Option<u16> {
    property(server_dir, "server-port")?.parse().ok()
}

/// `motd` from `server.properties`, unescaped for display.
pub fn motd(server_dir: &Path) -> Option<String> {
    property(server_dir, "motd")
}

/// Trimmed value of `key` in `server.properties` (comments skipped).
fn property(server_dir: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(server_dir.join("server.properties")).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let Some((k, value)) = line.split_once('=') else {
            continue;
        };
        if k.trim() == key {
            return Some(value.trim().to_string());
        }
    }
    None
}

/// Player names from the server's `whitelist.json`, in file order
/// (missing or malformed file = empty).
pub fn whitelist_entries(server_dir: &Path) -> Vec<String> {
    json_names(&server_dir.join("whitelist.json"))
}

/// Player names from the server's `banned-players.json`, in file order
/// (missing or malformed file = empty).
pub fn banned_players(server_dir: &Path) -> Vec<String> {
    json_names(&server_dir.join("banned-players.json"))
}

/// Names from a JSON array of objects, each carrying a `name` field.
fn json_names(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|e| e.get("name").and_then(|n| n.as_str()).map(String::from))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn whitelist_enabled_reads_the_flag() {
        let tmp = TempDir::new().unwrap();

        fs::write(tmp.path().join("server.properties"), "white-list=true\n").unwrap();
        assert_eq!(whitelist_enabled(tmp.path()), Some(true));

        fs::write(tmp.path().join("server.properties"), "white-list=false\n").unwrap();
        assert_eq!(whitelist_enabled(tmp.path()), Some(false));
    }

    #[test]
    fn whitelist_enabled_missing_file_or_key_is_none() {
        let tmp = TempDir::new().unwrap();
        assert_eq!(whitelist_enabled(tmp.path()), None);

        fs::write(tmp.path().join("server.properties"), "motd=hello\n").unwrap();
        assert_eq!(whitelist_enabled(tmp.path()), None);

        // A commented-out key does not count.
        fs::write(tmp.path().join("server.properties"), "# white-list=true\n").unwrap();
        assert_eq!(whitelist_enabled(tmp.path()), None);
    }

    #[test]
    fn whitelist_enabled_rereads_after_rewrite() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("server.properties"), "white-list=true\n").unwrap();
        assert_eq!(whitelist_enabled(tmp.path()), Some(true));

        // Rewrite between calls: a cached reader would still answer `true`.
        fs::write(tmp.path().join("server.properties"), "white-list=false\n").unwrap();
        assert_eq!(whitelist_enabled(tmp.path()), Some(false));
    }

    #[test]
    fn whitelist_entries_preserves_file_order() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("whitelist.json"),
            r#"[{"name":"Steve","uuid":"aaaaaaaa-0000-0000-0000-000000000000"},{"name":"Alex","uuid":"bbbbbbbb-0000-0000-0000-000000000000"}]"#,
        )
        .unwrap();

        assert_eq!(whitelist_entries(tmp.path()), vec!["Steve", "Alex"]);
    }

    #[test]
    fn whitelist_entries_missing_or_malformed_is_empty() {
        let tmp = TempDir::new().unwrap();
        assert!(whitelist_entries(tmp.path()).is_empty());

        fs::write(tmp.path().join("whitelist.json"), "not json at all").unwrap();
        assert!(whitelist_entries(tmp.path()).is_empty());
    }

    #[test]
    fn banned_players_reads_names() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("banned-players.json"),
            r#"[{"name":"badkid123","reason":"grief"}]"#,
        )
        .unwrap();

        assert_eq!(banned_players(tmp.path()), vec!["badkid123"]);
    }

    #[test]
    fn max_players_reads_the_property() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("server.properties"),
            "motd=hi\nmax-players=20\nwhite-list=false\n",
        )
        .unwrap();
        assert_eq!(max_players(tmp.path()), Some(20));

        fs::write(tmp.path().join("server.properties"), "max-players=oops\n").unwrap();
        assert_eq!(max_players(tmp.path()), None, "malformed value");
        assert_eq!(max_players(&tmp.path().join("missing")), None);
    }

    #[test]
    fn port_and_motd_read_the_properties() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("server.properties"),
            "server-port=25570\nmotd=A friendly server\n",
        )
        .unwrap();
        assert_eq!(port(tmp.path()), Some(25570));
        assert_eq!(motd(tmp.path()).as_deref(), Some("A friendly server"));

        fs::write(tmp.path().join("server.properties"), "server-port=oops\n").unwrap();
        assert_eq!(port(tmp.path()), None, "malformed value");
        assert_eq!(motd(tmp.path()), None, "missing key");
    }
}
