//! Read-only helpers over the server folder's player files, plus the
//! Files tab's `server.properties` form model and raw config text access.
//!
//! The GUI's whitelist/bans rail calls these on every refresh. Each helper
//! reads the file on every call — no caching — so the rail always shows
//! what is on disk right now.

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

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

// ---------------------------------------------------------------------------
// Files tab
// ---------------------------------------------------------------------------

/// The managed slice of `server.properties` — everything the Files tab's
/// form edits. Other keys and comments are preserved verbatim on save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerProperties {
    pub motd: String,
    pub server_port: u16,
    pub gamemode: String,
    pub difficulty: String,
    /// Clamped to `1..=20` on save (the free-edition player cap).
    pub max_players: u32,
    pub online_mode: bool,
    pub pvp: bool,
    pub view_distance: u32,
}

impl Default for ServerProperties {
    fn default() -> Self {
        ServerProperties {
            motd: "A Minecraft Server".to_string(),
            server_port: 25565,
            gamemode: "survival".to_string(),
            difficulty: "easy".to_string(),
            max_players: 20,
            online_mode: true,
            pvp: true,
            view_distance: 10,
        }
    }
}

/// The raw-editable config files the Files tab offers.
pub const TEXT_FILES: [&str; 3] = ["bukkit.yml", "spigot.yml", "config/paper-global.yml"];

/// Resolve one of [`TEXT_FILES`] inside `server_dir`; anything else is
/// refused so a crafted name can never escape the server folder.
pub fn text_file(server_dir: &Path, name: &str) -> Result<PathBuf> {
    if !TEXT_FILES.contains(&name) {
        bail!("{name:?} is not an editable config");
    }
    Ok(server_dir.join(name))
}

/// Read the managed slice of `server.properties`; missing file or keys
/// fall back to [`ServerProperties::default`].
pub fn load_properties(server_dir: &Path) -> ServerProperties {
    let text = fs::read_to_string(server_dir.join("server.properties")).unwrap_or_default();
    let mut props = ServerProperties::default();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let Some((k, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match k.trim() {
            "motd" => props.motd = value.to_string(),
            "server-port" => props.server_port = value.parse().unwrap_or(props.server_port),
            "gamemode" => props.gamemode = value.to_string(),
            "difficulty" => props.difficulty = value.to_string(),
            "max-players" => props.max_players = value.parse().unwrap_or(props.max_players),
            "online-mode" => props.online_mode = parse_bool(value).unwrap_or(props.online_mode),
            "pvp" => props.pvp = parse_bool(value).unwrap_or(props.pvp),
            "view-distance" => props.view_distance = value.parse().unwrap_or(props.view_distance),
            _ => {}
        }
    }
    props
}

/// Write the managed slice back: managed keys are replaced in place,
/// everything else (comments, other keys) survives untouched. The
/// free-edition cap clamps `max-players` to `1..=20` here, at the boundary.
pub fn save_properties(server_dir: &Path, props: &ServerProperties) -> Result<()> {
    let path = server_dir.join("server.properties");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let managed = [
        ("motd", props.motd.clone()),
        ("server-port", props.server_port.to_string()),
        ("gamemode", props.gamemode.clone()),
        ("difficulty", props.difficulty.clone()),
        ("max-players", props.max_players.clamp(1, 20).to_string()),
        ("online-mode", props.online_mode.to_string()),
        ("pvp", props.pvp.to_string()),
        ("view-distance", props.view_distance.to_string()),
    ];
    let mut seen = [false; 8];
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let key = (!trimmed.starts_with('#') && !trimmed.starts_with('!'))
            .then(|| line.split_once('='))
            .flatten()
            .map(|(k, _)| k.trim().to_string());
        match key.and_then(|k| managed.iter().position(|(mk, _)| *mk == k)) {
            Some(i) => {
                seen[i] = true;
                out.push(format!("{}={}", managed[i].0, managed[i].1));
            }
            None => out.push(line.to_string()),
        }
    }
    for (i, (key, value)) in managed.iter().enumerate() {
        if !seen[i] {
            out.push(format!("{key}={value}"));
        }
    }
    fs::write(&path, out.join("\n") + "\n")
        .with_context(|| format!("cannot write {}", path.display()))
}

/// UTF-8 text of one [`TEXT_FILES`] entry; a missing file reads as empty so
/// the editor can create it on save.
pub fn load_text(server_dir: &Path, name: &str) -> Result<String> {
    let path = text_file(server_dir, name)?;
    match fs::read_to_string(&path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Overwrite one [`TEXT_FILES`] entry with `text` (created when missing).
pub fn save_text(server_dir: &Path, name: &str, text: &str) -> Result<()> {
    let path = text_file(server_dir, name)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))
}

fn parse_bool(value: &str) -> Option<bool> {
    match value {
        v if v.eq_ignore_ascii_case("true") => Some(true),
        v if v.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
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

    #[test]
    fn properties_round_trip_and_clamp_max_players() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("server.properties"),
            "# keep this comment\nmotd=Old motd\nview-distance=8\nunknown-key=stay\n",
        )
        .unwrap();

        let mut props = load_properties(tmp.path());
        assert_eq!(props.motd, "Old motd");
        assert_eq!(props.view_distance, 8);
        assert_eq!(props.max_players, 20, "missing keys fall back to defaults");

        props.motd = "New motd".into();
        props.max_players = 999;
        props.online_mode = false;
        save_properties(tmp.path(), &props).unwrap();

        let text = fs::read_to_string(tmp.path().join("server.properties")).unwrap();
        assert!(text.contains("# keep this comment"), "comments survive");
        assert!(text.contains("unknown-key=stay"), "other keys survive");
        assert!(text.contains("motd=New motd"));
        assert!(
            text.contains("max-players=20"),
            "the free cap clamps 999 → 20"
        );

        let reread = load_properties(tmp.path());
        assert_eq!(reread.max_players, 20);
        assert!(!reread.online_mode);
        assert_eq!(reread.motd, "New motd");
    }

    #[test]
    fn save_appends_missing_managed_keys() {
        let tmp = TempDir::new().unwrap();
        save_properties(
            tmp.path(),
            &ServerProperties {
                server_port: 25570,
                ..Default::default()
            },
        )
        .unwrap();
        let text = fs::read_to_string(tmp.path().join("server.properties")).unwrap();
        assert!(text.contains("server-port=25570"));
        assert!(text.contains("motd=A Minecraft Server"));
    }

    #[test]
    fn toggling_online_mode_leaves_every_other_property_alone() {
        // The Settings tab's authentication checkbox does a load → modify →
        // save round trip; only the one managed line may change.
        let tmp = TempDir::new().unwrap();
        let original = "#Minecraft server properties\n\
            #Mon Dec 08 12:00:00 UTC 2026\n\
            motd=A curated motd\n\
            server-port=25577\n\
            gamemode=creative\n\
            difficulty=hard\n\
            max-players=12\n\
            online-mode=true\n\
            pvp=false\n\
            view-distance=16\n\
            spawn-protection=0\n\
            level-type=flat\n\
            unknown-key=stay\n";
        fs::write(tmp.path().join("server.properties"), original).unwrap();

        let mut props = load_properties(tmp.path());
        assert!(props.online_mode, "the default reads as authenticated");
        props.online_mode = false;
        save_properties(tmp.path(), &props).unwrap();

        let text = fs::read_to_string(tmp.path().join("server.properties")).unwrap();
        for kept in [
            "#Minecraft server properties",
            "#Mon Dec 08 12:00:00 UTC 2026",
            "motd=A curated motd",
            "server-port=25577",
            "gamemode=creative",
            "difficulty=hard",
            "max-players=12",
            "pvp=false",
            "view-distance=16",
            "spawn-protection=0",
            "level-type=flat",
            "unknown-key=stay",
        ] {
            assert!(text.contains(kept), "{kept:?} must survive the toggle");
        }
        assert!(text.contains("online-mode=false"));
        assert!(!text.contains("online-mode=true"), "only the flag flipped");

        // …and flipping it back restores the original file byte for byte.
        props.online_mode = true;
        save_properties(tmp.path(), &props).unwrap();
        assert_eq!(
            fs::read_to_string(tmp.path().join("server.properties")).unwrap(),
            original,
            "a no-op toggle must be byte-identical"
        );
    }

    #[test]
    fn text_files_are_whitelisted() {
        let tmp = TempDir::new().unwrap();
        assert_eq!(
            text_file(tmp.path(), "bukkit.yml").unwrap(),
            tmp.path().join("bukkit.yml")
        );
        for evil in ["../../evil.yml", "secrets.yml", "config\\evil.yml"] {
            assert!(text_file(tmp.path(), evil).is_err(), "{evil:?} refused");
        }
    }

    #[test]
    fn text_round_trip_creates_missing_files() {
        let tmp = TempDir::new().unwrap();
        assert_eq!(
            load_text(tmp.path(), "config/paper-global.yml").unwrap(),
            ""
        );
        save_text(tmp.path(), "config/paper-global.yml", "proxies: {}").unwrap();
        assert_eq!(
            load_text(tmp.path(), "config/paper-global.yml").unwrap(),
            "proxies: {}"
        );
        assert!(load_text(tmp.path(), "evil.yml").is_err());
    }
}
