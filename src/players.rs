//! Player identity, skin cache, and server-file knowledge.
//!
//! The Players tab needs more than the live online list: previously joined
//! players come from `usercache.json`, access lists, and the latest server
//! log, and every head icon is fetched/cached off the UI thread. Everything
//! here is plain filesystem/network work with no egui dependency, so it can
//! run on the worker thread and be unit-tested headlessly.

use crate::config::Config;

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One player remembered by the server: display name plus the UUID we know
/// from `usercache.json` or an access list, when present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerEntry {
    pub name: String,
    pub uuid: Option<String>,
}

/// Minecraft's username rule (3–16 ASCII alphanumerics or underscore).
pub fn is_valid_username(name: &str) -> bool {
    let len = name.chars().count();
    (3..=16).contains(&len) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Normalize a UUID string to lowercase and reject malformed values.
pub fn normalize_uuid(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    let hex: String = lower.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(lower)
}

/// Cache key for a player's head: UUID when known, otherwise lowercase name.
pub fn skin_key(name: &str, uuid: Option<&str>) -> String {
    if let Some(uuid) = uuid.and_then(normalize_uuid) {
        let compact: String = uuid.chars().filter(|c| *c != '-').collect();
        format!("uuid-{compact}")
    } else {
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        format!("name-{safe}")
    }
}

/// The lookup token sent to skin services: UUID (no dashes) or username.
pub fn skin_lookup(name: &str, uuid: Option<&str>) -> String {
    if let Some(uuid) = uuid.and_then(normalize_uuid) {
        uuid.chars().filter(|c| *c != '-').collect()
    } else {
        name.to_string()
    }
}

/// Shared player-head cache: `<workspace-or-config>/cache/skins/`.
pub fn skin_cache_dir(cfg: &Config) -> PathBuf {
    let jars = cfg.cache_root();
    jars.parent()
        .map(|p| p.join("skins"))
        .unwrap_or_else(|| jars.join("skins"))
}

fn skin_cache_path(cache_dir: &Path, key: &str) -> PathBuf {
    cache_dir.join(format!("{key}.png"))
}

/// Decode PNG/JPEG bytes into a 64×64 RGBA raster (64 * 64 * 4 bytes).
pub fn decode_head_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
        return None;
    }
    let decoded = image::load_from_memory(bytes).ok()?;
    let resized = decoded
        .resize_exact(64, 64, image::imageops::FilterType::Nearest)
        .to_rgba8();
    Some(resized.into_raw())
}

/// Read and decode a cached head, if present and valid.
pub fn cached_head_rgba(cache_dir: &Path, key: &str) -> Option<Vec<u8>> {
    let path = skin_cache_path(cache_dir, key);
    let bytes = fs::read(path).ok()?;
    decode_head_bytes(&bytes)
}

/// Fetch a head avatar asynchronously, cache the source PNG, and return the
/// 64×64 RGBA raster. Tries Minotar first (UUID or username) then Crafatar.
pub async fn fetch_head_rgba(lookup: &str, cache_dir: &Path, key: &str) -> Option<Vec<u8>> {
    if lookup.is_empty()
        || !lookup
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("mc-supervisor")
        .build()
        .ok()?;
    let urls = [
        format!("https://minotar.net/helm/{lookup}/64.png"),
        format!("https://crafatar.com/avatars/{lookup}?size=64&overlay"),
    ];
    for url in urls {
        let Ok(resp) = client.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(bytes) = resp.bytes().await else {
            continue;
        };
        let Some(rgba) = decode_head_bytes(&bytes) else {
            continue;
        };
        if fs::create_dir_all(cache_dir).is_ok() {
            let path = skin_cache_path(cache_dir, key);
            let tmp = path.with_extension("png.tmp");
            if fs::write(&tmp, &bytes).is_ok() {
                let _ = fs::rename(&tmp, &path);
            }
        }
        return Some(rgba);
    }
    None
}

/// Clean procedural Steve/Alex fallback head as a 64×64 RGBA raster.
pub fn default_head_rgba(name: &str) -> Vec<u8> {
    type Rgb = (u8, u8, u8);
    let alex = name
        .bytes()
        .fold(0u8, |acc, b| acc.wrapping_add(b.wrapping_mul(31)))
        % 2
        == 1;
    let palette: [Rgb; 6] = if alex {
        [
            (0xc9, 0x7a, 0x35), // hair
            (0xa9, 0x63, 0x29), // hair shade / sideburn
            (0xf0, 0xc1, 0xa2), // skin
            (0xf7, 0xf7, 0xf7), // eye white
            (0x3f, 0x7d, 0x45), // iris (green)
            (0xb0, 0x7a, 0x62), // nose / mouth shadow
        ]
    } else {
        [
            (0x3b, 0x2a, 0x1b),
            (0x2f, 0x21, 0x15),
            (0xb9, 0x88, 0x67),
            (0xf2, 0xf2, 0xf2),
            (0x3a, 0x4f, 0x8a),
            (0x6b, 0x45, 0x34),
        ]
    };
    // 8×8 face grid scaled 8× to 64×64; indexes into `palette`.
    const FACE: [[u8; 8]; 8] = [
        [0, 0, 0, 0, 0, 0, 0, 0],
        [0, 0, 0, 0, 0, 0, 0, 0],
        [0, 1, 2, 2, 2, 2, 1, 0],
        [1, 2, 2, 2, 2, 2, 2, 1],
        [1, 3, 4, 2, 2, 4, 3, 1],
        [1, 2, 2, 5, 5, 2, 2, 1],
        [1, 2, 5, 5, 5, 5, 2, 1],
        [1, 2, 2, 2, 2, 2, 2, 1],
    ];
    let mut out = Vec::with_capacity(64 * 64 * 4);
    for py in 0..64usize {
        for px in 0..64usize {
            let (r, g, b) = palette[FACE[py / 8][px / 8] as usize];
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Known players
// ---------------------------------------------------------------------------

/// Everyone the server knows about: `usercache.json`, whitelist/bans/ops,
/// the latest log's join history, and the live online list. Sorted
/// case-insensitively by name.
pub fn known_players(server_dir: &Path, live: &[String]) -> Vec<PlayerEntry> {
    let mut map: BTreeMap<String, PlayerEntry> = BTreeMap::new();
    let mut add = |name: &str, uuid: Option<String>| {
        let name = name.trim();
        if !is_valid_username(name) {
            return;
        }
        let key = name.to_ascii_lowercase();
        match map.get_mut(&key) {
            Some(entry) => {
                if entry.uuid.is_none() {
                    entry.uuid = uuid;
                }
            }
            None => {
                map.insert(
                    key,
                    PlayerEntry {
                        name: name.to_string(),
                        uuid,
                    },
                );
            }
        }
    };

    // 1. usercache.json — canonical names + online-mode UUIDs.
    for (name, uuid) in json_entries(&server_dir.join("usercache.json")) {
        add(&name, uuid);
    }
    // 2. Access lists also mention players before they ever join.
    for file in ["whitelist.json", "banned-players.json", "ops.json"] {
        for (name, uuid) in json_entries(&server_dir.join(file)) {
            add(&name, uuid);
        }
    }
    // 3. First-time joiners may exist only in the current log yet.
    let log = read_tail(&server_dir.join("logs").join("latest.log"), 4 * 1024 * 1024);
    for line in log.lines() {
        if let Some(name) = join_name_from_log(line) {
            add(name, None);
        }
    }
    // 4. Online players are always present, even before any file is flushed.
    for name in live {
        add(name, None);
    }
    map.into_values().collect()
}

fn json_entries(path: &Path) -> Vec<(String, Option<String>)> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|entry| {
            let name = entry.get("name")?.as_str()?.trim().to_string();
            let uuid = entry
                .get("uuid")
                .and_then(|u| u.as_str())
                .and_then(normalize_uuid);
            Some((name, uuid))
        })
        .collect()
}

fn read_tail(path: &Path, max_bytes: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len > max_bytes {
        let _ = file.seek(SeekFrom::Start(len - max_bytes));
    }
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn join_name_from_log(line: &str) -> Option<&str> {
    let payload = match line.find("]:") {
        Some(i) => line[i + 2..].trim(),
        None => line.trim(),
    };
    let name = if let Some(rest) = payload.strip_suffix(" joined the game") {
        rest.trim()
    } else if let Some(idx) = payload.find(" logged in with entity id") {
        payload[..idx].split('[').next()?.trim()
    } else {
        return None;
    };
    is_valid_username(name).then_some(name)
}

// ---------------------------------------------------------------------------
// Offline UUID + timestamps (small self-contained helpers, no new crates)
// ---------------------------------------------------------------------------

/// Java's `UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(UTF_8))`.
pub fn offline_uuid(name: &str) -> String {
    let digest = md5(format!("OfflinePlayer:{name}").as_bytes());
    let mut b = digest;
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// `yyyy-MM-dd HH:mm:ss +0000`, the format Minecraft's ban list stores.
pub fn utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} +0000",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6,
        10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| (((i as f64) + 1.0).sin().abs() * 4_294_967_296.0).floor() as u32)
        .collect();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0 = 0x6745_2301u32;
    let mut b0 = 0xefcd_ab89u32;
    let mut c0 = 0x98ba_dcfeu32;
    let mut d0 = 0x1032_5476u32;
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(k[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = tmp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

/// Build a fresh whitelist entry object for `name`.
pub fn whitelist_entry_value(name: &str, uuid: Option<&str>) -> Value {
    let uuid = uuid
        .and_then(normalize_uuid)
        .unwrap_or_else(|| offline_uuid(name));
    json!({ "uuid": uuid, "name": name })
}

/// Build a fresh ban entry object for `name`.
pub fn ban_entry_value(name: &str, uuid: Option<&str>) -> Value {
    let uuid = uuid
        .and_then(normalize_uuid)
        .unwrap_or_else(|| offline_uuid(name));
    json!({
        "uuid": uuid,
        "name": name,
        "created": utc_timestamp(),
        "source": "Server",
        "expires": "forever",
        "reason": "Banned by an operator.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn offline_uuid_matches_java_name_uuid_from_bytes() {
        assert_eq!(
            offline_uuid("Notch"),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
        assert_eq!(
            offline_uuid("Steve"),
            "5627dd98-e6be-3c21-b8a8-e92344183641"
        );
    }

    #[test]
    fn known_players_unions_files_logs_and_live_online_players() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("usercache.json"),
            r#"[{"name":"Steve","uuid":"AAAAAAAA-0000-0000-0000-000000000000","expiresOn":"2027-01-01 00:00:00 +0000"}]"#,
        )
        .unwrap();
        fs::write(
            tmp.path().join("whitelist.json"),
            r#"[{"name":"Alex","uuid":"bbbbbbbb-0000-0000-0000-000000000000"}]"#,
        )
        .unwrap();
        fs::write(
            tmp.path().join("banned-players.json"),
            r#"[{"name":"badkid123","reason":"grief"}]"#,
        )
        .unwrap();
        fs::create_dir_all(tmp.path().join("logs")).unwrap();
        fs::write(
            tmp.path().join("logs").join("latest.log"),
            "[12:00:00] [Server thread/INFO]: John joined the game\n[12:01:00] [Server thread/INFO]: Steve left the game\n",
        )
        .unwrap();

        let known = known_players(tmp.path(), &["LiveOne".to_string()]);
        let names: Vec<_> = known.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["Alex", "badkid123", "John", "LiveOne", "Steve"]);
        let steve = known.iter().find(|p| p.name == "Steve").unwrap();
        assert_eq!(
            steve.uuid.as_deref(),
            Some("aaaaaaaa-0000-0000-0000-000000000000")
        );
        let john = known.iter().find(|p| p.name == "John").unwrap();
        assert_eq!(john.uuid, None, "log-only players are still remembered");
    }

    #[test]
    fn known_players_tolerates_missing_and_malformed_files() {
        let tmp = TempDir::new().unwrap();
        assert!(known_players(tmp.path(), &[]).is_empty());
        fs::write(tmp.path().join("usercache.json"), "not json").unwrap();
        fs::write(tmp.path().join("whitelist.json"), "{}").unwrap();
        assert!(known_players(tmp.path(), &[]).is_empty());
    }

    #[test]
    fn head_cache_round_trips_png_bytes() {
        let tmp = TempDir::new().unwrap();
        let rgba = default_head_rgba("Steve");
        assert_eq!(rgba.len(), 64 * 64 * 4);
        let png = crate::png::encode_rgba_8(64, 64, &rgba);
        let path = skin_cache_path(tmp.path(), "name-steve");
        fs::create_dir_all(tmp.path()).unwrap();
        fs::write(path, png).unwrap();
        let cached = cached_head_rgba(tmp.path(), "name-steve").expect("cached head");
        assert_eq!(cached.len(), 64 * 64 * 4);
        assert_eq!(&cached[0..4], &rgba[0..4]);
        assert!(cached_head_rgba(tmp.path(), "missing").is_none());
    }

    #[test]
    fn skin_keys_prefer_uuid_and_stay_filename_safe() {
        assert_eq!(
            skin_key("Steve", Some("AAAAAAAA-0000-0000-0000-000000000000")),
            "uuid-aaaaaaaa000000000000000000000000"
        );
        assert_eq!(skin_key("Steve", None), "name-steve");
        assert_eq!(skin_key("Not Valid!", None), "name-not_valid_");
    }

    #[test]
    fn default_heads_are_steve_or_alex_and_fully_opaque() {
        let steve = default_head_rgba("AAAA");
        let alex = default_head_rgba("AAAB");
        assert_eq!(steve.len(), 64 * 64 * 4);
        assert_eq!(alex.len(), 64 * 64 * 4);
        assert!(steve.chunks_exact(4).all(|px| px[3] == 255));
        assert_ne!(steve, alex, "the hash picks one of two defaults");
    }

    #[test]
    fn timestamp_has_minecraft_shape() {
        let ts = utc_timestamp();
        assert_eq!(ts.len(), 25, "{ts}");
        assert!(ts.ends_with(" +0000"), "{ts}");
    }

    #[test]
    fn whitelist_and_ban_entries_use_known_uuid_or_offline_uuid() {
        let wl = whitelist_entry_value("Steve", None);
        assert_eq!(wl["name"], "Steve");
        assert_eq!(wl["uuid"], "5627dd98-e6be-3c21-b8a8-e92344183641");
        let banned = ban_entry_value(
            "Steve",
            Some("AAAAAAAA-0000-0000-0000-000000000000"),
        );
        assert_eq!(banned["uuid"], "aaaaaaaa-0000-0000-0000-000000000000");
        assert_eq!(banned["expires"], "forever");
        assert_eq!(banned["source"], "Server");
    }
}
