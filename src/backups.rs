//! World snapshot management for the Backups tab.
//!
//! A snapshot is a `worlds-<millis>/` folder inside the server's backups
//! root (`<workspace>/backups/<slug>/`, or `<updates>/backups/` for legacy
//! configs without a workspace) holding a whole copy of each live world
//! folder, plus a `snapshot.json` sidecar recording its reason
//! (`PreSwitch`, `PreRestore`, `Manual`) and creation time. Legacy `.jar`
//! snapshots — the jar copies version switches leave behind — are listed
//! too and can be deleted, never restored.
//!
//! Every restore/delete resolves its target through [`resolve`] so a
//! crafted id can never reach outside the backups root.

use crate::config::Config;
use crate::worlds;
use anyhow::{bail, Context, Result};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Why a snapshot exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Taken automatically before a Minecraft version switch.
    PreSwitch,
    /// Safety copy taken automatically before a restore.
    PreRestore,
    /// "Snapshot now" from the Backups tab.
    Manual,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::PreSwitch => "PreSwitch",
            Reason::PreRestore => "PreRestore",
            Reason::Manual => "Manual",
        }
    }

    pub fn parse(text: &str) -> Option<Reason> {
        match text {
            "PreSwitch" => Some(Reason::PreSwitch),
            "PreRestore" => Some(Reason::PreRestore),
            "Manual" => Some(Reason::Manual),
            _ => None,
        }
    }
}

/// One snapshot inside a server's backups root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Folder (`worlds-<millis>`) or legacy jar file name.
    pub id: String,
    pub reason: Reason,
    pub created_unix: u64,
    /// Total size of everything it holds.
    pub bytes: u64,
    /// World folder names inside a `worlds-*` snapshot (empty for jars).
    pub worlds: Vec<String>,
    /// `false` for legacy `.jar` snapshots (delete-only).
    pub is_worlds: bool,
}

/// Every snapshot in `cfg.backups_dir()`, newest first.
pub fn list(cfg: &Config) -> Vec<Snapshot> {
    let root = cfg.backups_dir();
    let Ok(read) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out: Vec<Snapshot> = read
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let id = entry.file_name().to_string_lossy().into_owned();
            let kind = entry.file_type().ok()?;
            if kind.is_dir() && id.starts_with("worlds-") {
                Some(worlds_row(&path, id))
            } else if kind.is_file() && id.ends_with(".jar") {
                Some(jar_row(&path, id))
            } else {
                None
            }
        })
        .collect();
    out.sort_by(|a, b| b.created_unix.cmp(&a.created_unix).then(b.id.cmp(&a.id)));
    out
}

/// "Snapshot now": copy every live world folder into a fresh `Manual`
/// snapshot. Offline enforcement is the worker's job.
pub fn snapshot_now(cfg: &Config) -> Result<Snapshot> {
    create_snapshot(cfg, Reason::Manual)
}

/// Restore `id`'s worlds over the live ones. A `PreRestore` safety snapshot
/// of the live worlds is taken first, so a bad restore is itself
/// revertible.
pub fn restore(cfg: &Config, id: &str) -> Result<()> {
    let target = resolve(cfg, id)?;
    if !target.is_dir() {
        bail!("{id} is a legacy jar snapshot — only world snapshots restore");
    }
    let snapshot_worlds: Vec<PathBuf> = subdirs(&target);
    if snapshot_worlds.is_empty() {
        bail!("{id} contains no world folders");
    }

    // Anything currently live that the restore would overwrite is worth a
    // safety copy. Nothing live → nothing to protect.
    if !worlds::find_worlds(&cfg.server_dir).is_empty() {
        create_snapshot(cfg, Reason::PreRestore)?;
    }

    for world in &snapshot_worlds {
        let name = world.file_name().context("world path without a name")?;
        let live = cfg.server_dir.join(name);
        if live.exists() {
            std::fs::remove_dir_all(&live)
                .with_context(|| format!("cannot clear {}", live.display()))?;
        }
        worlds::copy_dir_recursive(world, &live)
            .with_context(|| format!("cannot restore {}", world.display()))?;
    }
    Ok(())
}

/// Delete one snapshot (a `worlds-*` folder or a legacy jar).
pub fn delete(cfg: &Config, id: &str) -> Result<()> {
    let target = resolve(cfg, id)?;
    if target.is_dir() {
        std::fs::remove_dir_all(&target)
            .with_context(|| format!("cannot delete {}", target.display()))?;
    } else {
        std::fs::remove_file(&target)
            .with_context(|| format!("cannot delete {}", target.display()))?;
    }
    Ok(())
}

/// Write the `snapshot.json` sidecar next to a snapshot's world folders.
/// Also used by [`worlds::backup_all`] so pre-switch snapshots carry the
/// same metadata.
pub fn write_sidecar(dir: &Path, reason: Reason) -> Result<()> {
    let json = serde_json::json!({
        "reason": reason.as_str(),
        "created_unix": now_unix(),
    });
    std::fs::write(dir.join("snapshot.json"), json.to_string())
        .with_context(|| format!("cannot write {}/snapshot.json", dir.display()))
}

/// Resolve `id` to a snapshot inside the backups root — a plain name
/// (one path component) that canonicalizes back under the canonical root.
/// Every restore/delete goes through here so crafted ids stay contained.
pub fn resolve(cfg: &Config, id: &str) -> Result<PathBuf> {
    let name = Path::new(id);
    let one_plain_component = matches!(
        name.components().collect::<Vec<_>>().as_slice(),
        [Component::Normal(_)]
    );
    if !one_plain_component {
        bail!("invalid snapshot id {id:?}");
    }
    let root = std::fs::canonicalize(cfg.backups_dir())
        .with_context(|| format!("no backups folder at {}", cfg.backups_dir().display()))?;
    let target = std::fs::canonicalize(root.join(id))
        .with_context(|| format!("snapshot {id} does not exist"))?;
    if target == root || !target.starts_with(&root) {
        bail!("snapshot {id} is outside the backups root");
    }
    Ok(target)
}

/// Copy every live world folder into a stamped snapshot of `reason`.
fn create_snapshot(cfg: &Config, reason: Reason) -> Result<Snapshot> {
    let live = worlds::find_worlds(&cfg.server_dir);
    if live.is_empty() {
        bail!(
            "no world folders to snapshot in {}",
            cfg.server_dir.display()
        );
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let root = cfg.backups_dir().join(format!("worlds-{stamp}"));
    std::fs::create_dir_all(&root).with_context(|| format!("cannot create {}", root.display()))?;
    write_sidecar(&root, reason)?;
    for world in &live {
        let name = world.file_name().context("world path without a name")?;
        worlds::copy_dir_recursive(world, &root.join(name))
            .with_context(|| format!("failed to snapshot {}", world.display()))?;
    }
    Ok(worlds_row(&root, {
        let id = root.file_name().context("snapshot without a name")?;
        id.to_string_lossy().into_owned()
    }))
}

fn worlds_row(dir: &Path, id: String) -> Snapshot {
    let worlds = subdirs(dir)
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    Snapshot {
        reason: read_reason(dir),
        created_unix: read_created_unix(dir).unwrap_or_else(|| stamp_from_id(&id)),
        bytes: dir_size(dir),
        id,
        worlds,
        is_worlds: true,
    }
}

fn jar_row(file: &Path, id: String) -> Snapshot {
    Snapshot {
        id,
        // Jar snapshots are the leftovers of version switches.
        reason: Reason::PreSwitch,
        created_unix: file_unix(file),
        bytes: std::fs::metadata(file).map(|m| m.len()).unwrap_or(0),
        worlds: Vec::new(),
        is_worlds: false,
    }
}

fn read_reason(dir: &Path) -> Reason {
    read_sidecar(dir)
        .and_then(|json| json.get("reason")?.as_str().map(Reason::parse))
        .flatten()
        // Snapshots predate the sidecar; those all came from switches.
        .unwrap_or(Reason::PreSwitch)
}

fn read_created_unix(dir: &Path) -> Option<u64> {
    read_sidecar(dir)?.get("created_unix")?.as_u64()
}

fn read_sidecar(dir: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join("snapshot.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// Immediate subdirectories of a snapshot — its copied world folders.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = read
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(read) = std::fs::read_dir(dir) else {
        return 0;
    };
    read.flatten()
        .map(|e| {
            let path = e.path();
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                dir_size(&path)
            } else {
                std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
            }
        })
        .sum()
}

/// `worlds-<millis>` carries its creation time in the name.
fn stamp_from_id(id: &str) -> u64 {
    id.trim_start_matches("worlds-")
        .parse::<u64>()
        .map(|ms| ms / 1000)
        .unwrap_or(0)
}

fn file_unix(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_in(tmp: &Path) -> Config {
        let mut cfg = Config::with_defaults(tmp.join("server"), "server.jar".into());
        cfg.updates_dir = tmp.join("updates");
        cfg.workspace_root = Some(tmp.join("ws"));
        cfg.workspace_slug = Some("slug".into());
        cfg
    }

    fn with_world(cfg: &Config, name: &str, payload: &[u8]) {
        let world = cfg.server_dir.join(name);
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), payload).unwrap();
    }

    #[test]
    fn list_finds_world_snapshots_and_legacy_jars_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        assert!(list(&cfg).is_empty(), "no backups folder → no rows");

        let root = cfg.backups_dir();
        // A legacy pre-sidecar snapshot: the id and the defaults speak.
        let old = root.join("worlds-1000");
        std::fs::create_dir_all(old.join("world")).unwrap();
        std::fs::write(old.join("world/level.dat"), b"old").unwrap();

        let new = root.join("worlds-2000");
        std::fs::create_dir_all(new.join("world_nether")).unwrap();
        std::fs::write(new.join("world_nether/level.dat"), b"n").unwrap();
        std::fs::write(
            new.join("snapshot.json"),
            r#"{"reason":"PreRestore","created_unix":4000}"#,
        )
        .unwrap();

        std::fs::write(root.join("paper-1.20.4.jar"), b"jarbytes").unwrap();

        let rows = list(&cfg);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["paper-1.20.4.jar", "worlds-2000", "worlds-1000"]);
        assert!(!rows[0].is_worlds);
        assert_eq!(rows[0].bytes, 8);
        assert_eq!(rows[0].reason, Reason::PreSwitch);
        assert_eq!(rows[1].reason, Reason::PreRestore);
        assert_eq!(rows[1].created_unix, 4000, "the sidecar wins");
        assert_eq!(rows[1].worlds, vec!["world_nether".to_string()]);
        assert!(rows[1].is_worlds);
        assert_eq!(rows[2].reason, Reason::PreSwitch, "pre-sidecar default");
        assert_eq!(rows[2].created_unix, 1, "millis in the id → seconds");
    }

    #[test]
    fn snapshot_now_copies_worlds_and_writes_the_sidecar() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        assert!(
            snapshot_now(&cfg).is_err(),
            "nothing live → an honest refusal"
        );

        with_world(&cfg, "world", b"live");
        with_world(&cfg, "world_nether", b"nether");
        std::fs::create_dir_all(cfg.server_dir.join("plugins")).unwrap();

        let made = snapshot_now(&cfg).unwrap();
        assert!(made.is_worlds);
        assert_eq!(made.reason, Reason::Manual);
        assert_eq!(made.worlds, vec!["world", "world_nether"]);
        let dir = cfg.backups_dir().join(&made.id);
        assert_eq!(std::fs::read(dir.join("world/level.dat")).unwrap(), b"live");
        assert!(!dir.join("plugins").exists(), "only worlds are snapshotted");
        assert_eq!(read_reason(&dir), Reason::Manual);
    }

    #[test]
    fn restore_replaces_live_worlds_after_a_safety_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        with_world(&cfg, "world", b"current");
        with_world(&cfg, "world_extra", b"extra");

        // A snapshot from the past holding older worlds.
        let snap = cfg.backups_dir().join("worlds-1000");
        std::fs::create_dir_all(snap.join("world")).unwrap();
        std::fs::write(snap.join("world/level.dat"), b"historic").unwrap();
        write_sidecar(&snap, Reason::PreSwitch).unwrap();

        restore(&cfg, "worlds-1000").unwrap();

        assert_eq!(
            std::fs::read(cfg.server_dir.join("world/level.dat")).unwrap(),
            b"historic",
            "the snapshot's world is live now"
        );
        assert_eq!(
            std::fs::read(cfg.server_dir.join("world_extra/level.dat")).unwrap(),
            b"extra",
            "worlds outside the snapshot stay put"
        );

        // The safety snapshot preserves what the restore overwrote.
        let safety: Vec<Snapshot> = list(&cfg)
            .into_iter()
            .filter(|s| s.reason == Reason::PreRestore)
            .collect();
        assert_eq!(safety.len(), 1);
        let saved = cfg
            .backups_dir()
            .join(&safety[0].id)
            .join("world/level.dat");
        assert_eq!(std::fs::read(saved).unwrap(), b"current");
    }

    #[test]
    fn delete_removes_a_snapshot_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let keep = cfg.backups_dir().join("worlds-1000");
        std::fs::create_dir_all(keep.join("world")).unwrap();
        std::fs::write(keep.join("world/level.dat"), b"keep").unwrap();
        let gone = cfg.backups_dir().join("worlds-2000");
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::write(cfg.backups_dir().join("old.jar"), b"jar").unwrap();

        delete(&cfg, "worlds-2000").unwrap();
        delete(&cfg, "old.jar").unwrap();
        assert!(!gone.exists());
        assert!(!cfg.backups_dir().join("old.jar").exists());
        assert!(keep.join("world/level.dat").exists(), "the other row lives");
    }

    #[test]
    fn snapshots_never_escape_the_backups_root() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        std::fs::create_dir_all(cfg.backups_dir()).unwrap();
        std::fs::write(tmp.path().join("evil.txt"), b"outside").unwrap();

        for id in ["../evil.txt", "..", "", "sub/dir", "sub\\dir", "C:\\evil"] {
            assert!(
                delete(&cfg, id).is_err(),
                "{id:?} must not resolve outside the root"
            );
            assert!(
                restore(&cfg, id).is_err(),
                "{id:?} restore is contained too"
            );
        }
        assert!(
            tmp.path().join("evil.txt").exists(),
            "nothing outside was touched"
        );
    }

    #[test]
    fn legacy_configs_snapshot_into_the_updates_backups() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::with_defaults(tmp.path().join("server"), "server.jar".into());
        cfg.updates_dir = tmp.path().join("updates");
        // workspace_root stays None → the CLI-era fallback.
        with_world(&cfg, "world", b"live");

        let made = snapshot_now(&cfg).unwrap();
        assert_eq!(cfg.backups_dir(), cfg.updates_dir.join("backups"));
        assert!(
            cfg.backups_dir()
                .join(&made.id)
                .join("world/level.dat")
                .exists(),
            "the fallback root holds the snapshot"
        );
    }
}
