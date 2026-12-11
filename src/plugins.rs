//! Local plugin `.jar` management for the Content tab.
//!
//! A plugin is a `.jar` (enabled) or `.jar.disabled` (disabled) file inside
//! `<server_dir>/plugins/`. Everything here is plain file work — listing,
//! the enable/disable rename, copying a picked jar in, and deletes — with
//! the same one-component id rule as the backups root so a crafted file
//! name can never reach outside `plugins/`.

use crate::config::Config;
use anyhow::{bail, Context, Result};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// One plugin jar on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    /// Base jar file name, e.g. `essentials.jar` (no `.disabled` suffix).
    pub file_name: String,
    /// `false` while the file on disk is `<file_name>.disabled`.
    pub enabled: bool,
    pub bytes: u64,
    pub modified_unix: u64,
}

/// `<server_dir>/plugins/`.
pub fn plugins_dir(cfg: &Config) -> PathBuf {
    cfg.server_dir.join("plugins")
}

/// Every plugin jar in `plugins/`, enabled and disabled, sorted by name.
pub fn list(cfg: &Config) -> Vec<Plugin> {
    let Ok(read) = std::fs::read_dir(plugins_dir(cfg)) else {
        return Vec::new();
    };
    let mut out: Vec<Plugin> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let enabled = if name.ends_with(".jar") {
                true
            } else if name.ends_with(".jar.disabled") {
                false
            } else {
                return None;
            };
            let meta = entry.metadata().ok()?;
            Some(Plugin {
                file_name: if enabled {
                    name
                } else {
                    name.trim_end_matches(".disabled").to_string()
                },
                enabled,
                bytes: meta.len(),
                modified_unix: meta
                    .modified()
                    .ok()?
                    .duration_since(UNIX_EPOCH)
                    .ok()?
                    .as_secs(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    out
}

/// Rename `<file_name>` ↔ `<file_name>.disabled`. The server must be
/// offline (enforced by the worker): a loaded jar is locked on Windows.
pub fn set_enabled(cfg: &Config, file_name: &str, enabled: bool) -> Result<()> {
    check_id(file_name)?;
    let dir = plugins_dir(cfg);
    let (from, to) = if enabled {
        (disabled_name(file_name), file_name.to_string())
    } else {
        (file_name.to_string(), disabled_name(file_name))
    };
    if !dir.join(&from).is_file() {
        bail!("{file_name} is not in plugins/");
    }
    std::fs::rename(dir.join(&from), dir.join(&to))
        .with_context(|| format!("cannot rename {from} to {to}"))
}

/// Copy a picked `.jar` file into `plugins/` (enabled). Refuses non-jars,
/// folders, and names already present (enabled or disabled).
pub fn add(cfg: &Config, src: &Path) -> Result<Plugin> {
    if !src.is_file() || src.extension().and_then(|e| e.to_str()) != Some("jar") {
        bail!("{} is not a plugin .jar file", src.display());
    }
    let file_name = src
        .file_name()
        .context("jar path without a name")?
        .to_string_lossy()
        .into_owned();
    check_id(&file_name)?;
    let dir = plugins_dir(cfg);
    if dir.join(&file_name).exists() || dir.join(disabled_name(&file_name)).exists() {
        bail!("{file_name} is already in plugins/");
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    std::fs::copy(src, dir.join(&file_name))
        .with_context(|| format!("cannot copy {} into plugins/", src.display()))?;
    Ok(Plugin {
        file_name,
        enabled: true,
        bytes: std::fs::metadata(src).map(|m| m.len()).unwrap_or(0),
        modified_unix: now_unix(),
    })
}

/// Remove a plugin jar from `plugins/` (enabled or disabled variant).
pub fn delete(cfg: &Config, file_name: &str) -> Result<()> {
    check_id(file_name)?;
    let dir = plugins_dir(cfg);
    for name in [file_name.to_string(), disabled_name(file_name)] {
        let path = dir.join(&name);
        if path.is_file() {
            std::fs::remove_file(&path)
                .with_context(|| format!("cannot remove {}", path.display()))?;
            return Ok(());
        }
    }
    bail!("{file_name} is not in plugins/")
}

fn disabled_name(file_name: &str) -> String {
    format!("{file_name}.disabled")
}

/// Plugin ids are exactly one plain path component and a `.jar` name — a
/// crafted id like `../evil.jar` can never escape `plugins/`.
fn check_id(id: &str) -> Result<()> {
    let mut components = Path::new(id).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(name)), None) if name == std::ffi::OsStr::new(id) => {}
        _ => bail!("invalid plugin name {id:?}"),
    }
    if !id.ends_with(".jar") {
        bail!("{id:?} is not a plugin .jar name");
    }
    Ok(())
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
        Config::with_defaults(tmp.join("server"), "server.jar".into())
    }

    #[test]
    fn list_separates_enabled_from_disabled_jars() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let dir = plugins_dir(&cfg);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("essentials.jar"), b"e").unwrap();
        std::fs::write(dir.join("worldedit.jar.disabled"), b"w").unwrap();
        std::fs::write(dir.join("notes.txt"), b"not a plugin").unwrap();

        let rows = list(&cfg);
        assert_eq!(
            rows.iter()
                .map(|p| (p.file_name.as_str(), p.enabled))
                .collect::<Vec<_>>(),
            vec![("essentials.jar", true), ("worldedit.jar", false)],
            "both suffixes parse to one row each, junk is ignored"
        );
    }

    #[test]
    fn toggling_renames_the_file_both_ways() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let dir = plugins_dir(&cfg);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("essentials.jar"), b"e").unwrap();

        set_enabled(&cfg, "essentials.jar", false).unwrap();
        assert!(dir.join("essentials.jar.disabled").is_file());
        assert!(!dir.join("essentials.jar").exists());

        set_enabled(&cfg, "essentials.jar", true).unwrap();
        assert!(dir.join("essentials.jar").is_file());
        assert!(!dir.join("essentials.jar.disabled").exists());

        let err = set_enabled(&cfg, "missing.jar", true).unwrap_err();
        assert!(
            err.to_string().contains("missing.jar"),
            "unknown plugin is named in the error: {err}"
        );
    }

    #[test]
    fn add_copies_a_jar_and_refuses_duplicates_and_non_jars() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let src = tmp.path().join("vault.jar");
        std::fs::write(&src, b"jar bytes").unwrap();

        let row = add(&cfg, &src).unwrap();
        assert_eq!(row.file_name, "vault.jar");
        assert!(row.enabled);
        assert_eq!(
            std::fs::read(plugins_dir(&cfg).join("vault.jar")).unwrap(),
            b"jar bytes"
        );

        let err = add(&cfg, &src).unwrap_err();
        assert!(
            err.to_string().contains("already in plugins/"),
            "same name is refused: {err}"
        );

        let txt = tmp.path().join("readme.txt");
        std::fs::write(&txt, b"not a jar").unwrap();
        assert!(add(&cfg, &txt).is_err(), "non-jars are refused");
    }

    #[test]
    fn delete_removes_jars_and_refuses_escaping_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let dir = plugins_dir(&cfg);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("essentials.jar"), b"e").unwrap();
        std::fs::write(dir.join("worldedit.jar.disabled"), b"w").unwrap();

        delete(&cfg, "essentials.jar").unwrap();
        delete(&cfg, "worldedit.jar").unwrap();
        assert!(!dir.join("essentials.jar").exists());
        assert!(
            !dir.join("worldedit.jar.disabled").exists(),
            "the disabled variant goes too"
        );

        for evil in ["../evil.jar", "sub/evil.jar", "..", "C:\\evil.jar"] {
            assert!(
                delete(&cfg, evil).is_err(),
                "{evil:?} must never resolve outside plugins/"
            );
        }
    }
}
