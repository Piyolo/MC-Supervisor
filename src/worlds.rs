//! Full world backups before a version switch.
//!
//! A "world" is any immediate folder of `server_dir` containing a
//! `level.dat`. Every switch that changes the Minecraft version copies each
//! world folder whole into `updates/backups/worlds-<millis>/` — chunk data
//! and builds included — and a failed backup aborts the switch.

use crate::config::Config;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Immediate subdirectories of `server_dir` that contain a `level.dat`,
/// sorted by name.
pub fn find_worlds(server_dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(server_dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = read
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            (e.file_type().ok()?.is_dir() && path.join("level.dat").is_file()).then_some(path)
        })
        .collect();
    out.sort();
    out
}

/// Whether switching to `target_mc` requires a backup: always, unless the
/// live target is known and already IS `target_mc`.
pub fn backup_needed(cfg: &Config, target_mc: &str) -> bool {
    match crate::versions::read_installed(cfg) {
        Some(installed) => installed.mc != target_mc,
        None => true,
    }
}

/// Copy every world folder into `<backups>/worlds-<millis>/` and
/// return the created per-world directories (empty when there are none).
pub fn backup_all(cfg: &Config) -> Result<Vec<PathBuf>> {
    let worlds = find_worlds(&cfg.server_dir);
    if worlds.is_empty() {
        return Ok(Vec::new());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let root = cfg.backups_dir().join(format!("worlds-{stamp}"));
    std::fs::create_dir_all(&root).with_context(|| format!("cannot create {}", root.display()))?;
    crate::backups::write_sidecar(&root, crate::backups::Reason::PreSwitch)?;
    let mut made = Vec::with_capacity(worlds.len());
    for world in &worlds {
        let name = world.file_name().context("world path without a name")?;
        let dest = root.join(name);
        copy_dir_recursive(world, &dest)
            .with_context(|| format!("failed to back up {}", world.display()))?;
        made.push(dest);
    }
    Ok(made)
}

/// `src` → `dst`, directory structure preserved; anything that is not a
/// plain file or directory (symlinks) is skipped.
pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst).with_context(|| format!("cannot create {}", dst.display()))?;
    for entry in std::fs::read_dir(src).with_context(|| format!("cannot read {}", src.display()))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if kind.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &to)
                .with_context(|| format!("failed to copy {}", entry.path().display()))?;
        }
        // symlinks and special files are skipped on purpose
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::{installed_sidecar_path, write_sidecar, Channel, Sidecar};

    fn cfg_in(tmp: &Path) -> Config {
        let mut cfg = Config::with_defaults(tmp.join("server"), "server.jar".into());
        cfg.updates_dir = tmp.join("updates");
        cfg
    }

    #[test]
    fn find_worlds_only_counts_level_dat_folders() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("world")).unwrap();
        std::fs::write(tmp.path().join("world/level.dat"), b"l").unwrap();
        std::fs::create_dir_all(tmp.path().join("world_nether")).unwrap();
        std::fs::write(tmp.path().join("world_nether/level.dat"), b"l").unwrap();
        std::fs::create_dir_all(tmp.path().join("plugins")).unwrap();
        std::fs::write(tmp.path().join("plugins/a.jar"), b"j").unwrap();
        std::fs::write(tmp.path().join("level.dat"), b"loose file").unwrap();

        let found = find_worlds(tmp.path());
        let names: Vec<&str> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, vec!["world", "world_nether"]);
    }

    #[test]
    fn backup_all_copies_every_world() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        assert!(
            backup_all(&cfg).unwrap().is_empty(),
            "no server dir yet → nothing to do"
        );

        std::fs::create_dir_all(cfg.server_dir.join("world/data")).unwrap();
        std::fs::write(cfg.server_dir.join("world/level.dat"), b"level").unwrap();
        std::fs::write(cfg.server_dir.join("world/data/raids.dat"), b"raid").unwrap();
        std::fs::create_dir_all(cfg.server_dir.join("world_nether")).unwrap();
        std::fs::write(cfg.server_dir.join("world_nether/level.dat"), b"nether").unwrap();
        std::fs::create_dir_all(cfg.server_dir.join("plugins")).unwrap();
        std::fs::write(cfg.server_dir.join("plugins/a.jar"), b"jar").unwrap();

        let made = backup_all(&cfg).unwrap();
        assert_eq!(made.len(), 2, "only world folders are backed up");
        let root = made[0].parent().unwrap().to_path_buf();
        assert!(
            root.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("worlds-"),
            "one stamped folder per switch: {}",
            root.display()
        );
        assert_eq!(
            std::fs::read(root.join("world/level.dat")).unwrap(),
            b"level"
        );
        assert_eq!(
            std::fs::read(root.join("world/data/raids.dat")).unwrap(),
            b"raid",
            "nested files come along"
        );
        assert_eq!(
            std::fs::read(root.join("world_nether/level.dat")).unwrap(),
            b"nether"
        );
        assert!(!root.join("plugins").exists(), "non-worlds stay out");
    }

    #[test]
    fn backup_needed_skips_same_mc_and_covers_unknown() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());

        assert!(
            backup_needed(&cfg, "1.21.11"),
            "no known live target → back up (safe default)"
        );

        write_sidecar(
            &installed_sidecar_path(&cfg),
            &Sidecar {
                project: "paper".into(),
                mc: "1.21.11".into(),
                build: 132,
                channel: Channel::Stable,
                sha256: "aa".into(),
                world_version: Some(4671),
                stamped_at_unix: 0,
            },
        )
        .unwrap();
        assert!(
            !backup_needed(&cfg, "1.21.11"),
            "same MC version → no world switch, no backup"
        );
        assert!(backup_needed(&cfg, "26.4"), "different MC version → backup");
    }
}
