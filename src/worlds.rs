//! Full world backups before a version switch.
//!
//! A "world" is any immediate folder of `server_dir` containing a
//! `level.dat`. Every switch that changes the Minecraft version copies each
//! world folder whole into `updates/backups/worlds-<millis>/` — chunk data
//! and builds included — and a failed backup aborts the switch.

use crate::config::Config;
use anyhow::{bail, Context, Result};
use std::path::{Component, Path, PathBuf};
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

// ---------------------------------------------------------------------------
// Worlds tab
// ---------------------------------------------------------------------------

/// Display metadata for one live world folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldInfo {
    /// Folder name (`world`, `world_nether`, …).
    pub name: String,
    pub bytes: u64,
    pub modified_unix: u64,
}

/// Metadata for every live world folder, sorted by name.
pub fn world_info(server_dir: &Path) -> Vec<WorldInfo> {
    find_worlds(server_dir)
        .into_iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            let modified_unix = std::fs::metadata(&path)
                .ok()?
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_secs();
            Some(WorldInfo {
                name,
                bytes: dir_size(&path),
                modified_unix,
            })
        })
        .collect()
}

/// Zip one live world folder into `dest` as `<name>/…` (deflate).
pub fn export_zip(server_dir: &Path, name: &str, dest: &Path) -> Result<()> {
    let world = live_world(server_dir, name)?;
    let file =
        std::fs::File::create(dest).with_context(|| format!("cannot create {}", dest.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip_dir(&mut zip, &world, Path::new(name), opts)?;
    zip.finish()
        .with_context(|| format!("cannot finish {}", dest.display()))?;
    Ok(())
}

fn zip_dir<W: std::io::Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    src: &Path,
    prefix: &Path,
    opts: zip::write::SimpleFileOptions,
) -> Result<()> {
    for entry in std::fs::read_dir(src).with_context(|| format!("cannot read {}", src.display()))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let rel = prefix.join(entry.file_name());
        if kind.is_dir() {
            zip_dir(zip, &entry.path(), &rel, opts)?;
        } else if kind.is_file() {
            // Zip paths are always forward-slashed, whatever the OS says.
            let rel = rel.to_string_lossy().replace('\\', "/");
            zip.start_file(rel, opts)?;
            let mut file = std::fs::File::open(entry.path())
                .with_context(|| format!("cannot read {}", entry.path().display()))?;
            std::io::copy(&mut file, zip)?;
        }
        // symlinks and special files are skipped on purpose
    }
    Ok(())
}

/// Extract a world `.zip` into a fresh live world folder named after the
/// archive. Entry paths are contained (no absolute paths, no `..`) so a
/// crafted archive can never write outside the server folder; a single
/// shared top-level folder (the usual export layout) is stripped. The
/// result must contain `level.dat`, or it is removed again.
pub fn import_zip(server_dir: &Path, src: &Path) -> Result<String> {
    let name = src
        .file_stem()
        .context("zip path without a name")?
        .to_string_lossy()
        .into_owned();
    check_world_name(&name)?;
    if server_dir.join(&name).exists() {
        bail!("{name} already exists in the server folder");
    }
    let dest = server_dir.join(&name);

    let file =
        std::fs::File::open(src).with_context(|| format!("cannot open {}", src.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("{} is not a zip archive", src.display()))?;

    // All entries under one shared root folder? Then strip it.
    let mut root: Option<std::ffi::OsString> = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .with_context(|| format!("cannot read entry {i} of {}", src.display()))?;
        let Some(rel) = entry.enclosed_name() else {
            bail!("{} contains an unsafe entry path", src.display());
        };
        let mut parts = rel.components();
        let first = parts.next().map(|c| c.as_os_str().to_owned());
        if parts.next().is_some() || entry.is_dir() {
            match (&root, first) {
                (None, Some(f)) => root = Some(f),
                (Some(r), Some(f)) if r == &f => {}
                _ => root = Some(std::ffi::OsString::new()),
            }
        } else {
            // A file at the archive root: no shared root to strip.
            root = Some(std::ffi::OsString::new());
        }
        if root.as_deref() == Some(std::ffi::OsStr::new("")) {
            break;
        }
    }

    let extract = |archive: &mut zip::ZipArchive<std::fs::File>| -> Result<()> {
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .with_context(|| format!("cannot read entry {i} of {}", src.display()))?;
            let Some(rel) = entry.enclosed_name() else {
                bail!("{} contains an unsafe entry path", src.display());
            };
            let rel = match &root {
                Some(root) if !root.is_empty() => {
                    rel.strip_prefix(root).unwrap_or(&rel).to_path_buf()
                }
                _ => rel,
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let out = dest.join(&rel);
            if entry.is_dir() {
                std::fs::create_dir_all(&out)
                    .with_context(|| format!("cannot create {}", out.display()))?;
            } else {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("cannot create {}", parent.display()))?;
                }
                let mut file = std::fs::File::create(&out)
                    .with_context(|| format!("cannot create {}", out.display()))?;
                std::io::copy(&mut entry, &mut file)?;
            }
        }
        Ok(())
    };

    if let Err(e) = extract(&mut archive) {
        let _ = std::fs::remove_dir_all(&dest);
        return Err(e);
    }
    if !dest.join("level.dat").is_file() {
        let _ = std::fs::remove_dir_all(&dest);
        bail!("{} does not contain a world (no level.dat)", src.display());
    }
    Ok(name)
}

/// Remove one live world folder so the server regenerates it on the next
/// start. The caller takes a backup snapshot first (the worker does).
pub fn reset_world(server_dir: &Path, name: &str) -> Result<()> {
    let world = live_world(server_dir, name)?;
    std::fs::remove_dir_all(&world).with_context(|| format!("cannot remove {}", world.display()))
}

/// Resolve one live world by folder name: a single plain component that
/// actually holds a `level.dat`.
fn live_world(server_dir: &Path, name: &str) -> Result<PathBuf> {
    check_world_name(name)?;
    let path = server_dir.join(name);
    if !path.join("level.dat").is_file() {
        bail!("{name} is not a world folder in the server directory");
    }
    Ok(path)
}

fn check_world_name(name: &str) -> Result<()> {
    match (
        Path::new(name).components().next(),
        Path::new(name).components().nth(1),
    ) {
        (Some(Component::Normal(_)), None) if !name.is_empty() => Ok(()),
        _ => bail!("invalid world name {name:?}"),
    }
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(read) = std::fs::read_dir(dir) else {
        return 0;
    };
    read.flatten()
        .map(|e| {
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                dir_size(&e.path())
            } else {
                e.metadata().map(|m| m.len()).unwrap_or(0)
            }
        })
        .sum()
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

    fn world_tree(server: &Path, name: &str) {
        std::fs::create_dir_all(server.join(name).join("region")).unwrap();
        std::fs::write(server.join(name).join("level.dat"), b"level").unwrap();
        std::fs::write(server.join(name).join("region/r.0.0.mca"), b"chunks").unwrap();
    }

    #[test]
    fn world_info_reports_names_and_sizes() {
        let tmp = tempfile::tempdir().unwrap();
        world_tree(tmp.path(), "world");
        world_tree(tmp.path(), "world_nether");
        std::fs::create_dir_all(tmp.path().join("plugins")).unwrap();

        let rows = world_info(tmp.path());
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["world", "world_nether"]);
        assert!(rows[0].bytes >= 11, "level.dat and chunks both count");
        assert!(rows[0].modified_unix > 0);
    }

    #[test]
    fn export_and_import_round_trip_a_world() {
        let src = tempfile::tempdir().unwrap();
        world_tree(src.path(), "world");
        let zip_path = src.path().join("world.zip");
        export_zip(src.path(), "world", &zip_path).unwrap();

        let dst = tempfile::tempdir().unwrap();
        let name = import_zip(dst.path(), &zip_path).unwrap();
        assert_eq!(name, "world");
        assert_eq!(
            std::fs::read(dst.path().join("world/level.dat")).unwrap(),
            b"level"
        );
        assert_eq!(
            std::fs::read(dst.path().join("world/region/r.0.0.mca")).unwrap(),
            b"chunks",
            "nested chunk files come along"
        );
        assert!(
            import_zip(dst.path(), &zip_path).is_err(),
            "an existing world folder is never overwritten"
        );
    }

    #[test]
    fn import_zip_refuses_escaping_paths_and_non_worlds() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();

        let file = std::fs::File::create(tmp.path().join("evil.zip")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("../evil.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"pwn").unwrap();
        zip.finish().unwrap();
        assert!(import_zip(tmp.path(), &tmp.path().join("evil.zip")).is_err());
        assert!(!tmp.path().join("evil").exists());
        assert!(!tmp.path().join("evil.txt").is_file());

        let file = std::fs::File::create(tmp.path().join("hollow.zip")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("readme.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"hi").unwrap();
        zip.finish().unwrap();
        assert!(import_zip(tmp.path(), &tmp.path().join("hollow.zip")).is_err());
        assert!(
            !tmp.path().join("hollow").exists(),
            "a no-level.dat import is removed again"
        );
    }

    #[test]
    fn reset_world_removes_only_that_world() {
        let tmp = tempfile::tempdir().unwrap();
        world_tree(tmp.path(), "world");
        world_tree(tmp.path(), "world_nether");

        assert!(reset_world(tmp.path(), "missing").is_err());
        assert!(
            reset_world(tmp.path(), "../world").is_err(),
            "escaping names are refused"
        );
        reset_world(tmp.path(), "world").unwrap();
        assert!(!tmp.path().join("world").exists());
        assert!(
            tmp.path().join("world_nether/level.dat").is_file(),
            "the other world is untouched"
        );
    }
}
