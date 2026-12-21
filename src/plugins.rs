//! Local server content management for the Content tab.
//!
//! Four kinds share one implementation: plugins (`.jar` in `/plugins`), mods
//! (`.jar` in `/mods`), resource packs (`.zip` in `/resourcepacks`) and data
//! packs (`.zip` in the world's `/datapacks`). Everything here is plain file
//! work — listing, the enable/disable rename, copying a picked file in, and
//! deletes — with the same one-component id rule as the backups root so a
//! crafted file name can never reach outside the target folder.

use crate::config::Config;
use anyhow::{bail, Context, Result};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The four server content types managed by the Content tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentKind {
    Plugins,
    Mods,
    ResourcePacks,
    DataPacks,
}

impl ContentKind {
    pub const ALL: [ContentKind; 4] = [
        ContentKind::Plugins,
        ContentKind::Mods,
        ContentKind::ResourcePacks,
        ContentKind::DataPacks,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ContentKind::Plugins => "plugins",
            ContentKind::Mods => "mods",
            ContentKind::ResourcePacks => "resourcepacks",
            ContentKind::DataPacks => "datapacks",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ContentKind::Plugins => "Plugins",
            ContentKind::Mods => "Mods",
            ContentKind::ResourcePacks => "Resource Packs",
            ContentKind::DataPacks => "Data Packs",
        }
    }

    /// Folder label shown to users, e.g. `plugins/` or `world/datapacks/`.
    pub fn folder_label(self) -> &'static str {
        match self {
            ContentKind::Plugins => "plugins/",
            ContentKind::Mods => "mods/",
            ContentKind::ResourcePacks => "resourcepacks/",
            ContentKind::DataPacks => "world/datapacks/",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ContentKind::Plugins => "Server-side Bukkit/Paper plugins (.jar)",
            ContentKind::Mods => "Server and client mods (.jar)",
            ContentKind::ResourcePacks => "Textures, sounds and language packs (.zip)",
            ContentKind::DataPacks => "Recipes, loot tables and advancements (.zip)",
        }
    }

    /// File extension accepted by this kind, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            ContentKind::Plugins | ContentKind::Mods => "jar",
            ContentKind::ResourcePacks | ContentKind::DataPacks => "zip",
        }
    }

    pub fn accepts_name(self, file_name: &str) -> bool {
        let base = file_name.trim_end_matches(".disabled");
        Path::new(base).extension().and_then(|e| e.to_str()) == Some(self.extension())
    }

    /// Destination directory for this kind inside `cfg.server_dir`.
    pub fn dir(self, cfg: &Config) -> PathBuf {
        self.dir_in(&cfg.server_dir)
    }

    /// Destination directory for this kind inside a server folder. Shared by
    /// the add/list worker and the Content tab so both resolve data packs to
    /// the same world.
    pub fn dir_in(self, server_dir: &Path) -> PathBuf {
        match self {
            ContentKind::Plugins => server_dir.join("plugins"),
            ContentKind::Mods => server_dir.join("mods"),
            ContentKind::ResourcePacks => server_dir.join("resourcepacks"),
            ContentKind::DataPacks => default_world_dir(server_dir).join("datapacks"),
        }
    }
}

/// The world that owns `datapacks/`: the `world` folder when present,
/// otherwise the first discovered world, otherwise `<server>/world`.
fn default_world_dir(server_dir: &Path) -> PathBuf {
    let worlds = crate::worlds::find_worlds(server_dir);
    worlds
        .iter()
        .find(|w| w.file_name().and_then(|n| n.to_str()) == Some("world"))
        .cloned()
        .or_else(|| worlds.into_iter().next())
        .unwrap_or_else(|| server_dir.join("world"))
}

/// Pick the content kind a dropped/added file belongs to from its extension,
/// for drag-and-drop routing: `.jar` defaults to plugins (or mods for
/// modded engines) and `.zip` defaults to resource packs. The Content tab
/// tries archive metadata first and uses this only as a fallback.
pub fn kind_for_extension(engine: &str, file_name: &str) -> Option<ContentKind> {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    let engine = crate::engines::normalize(engine);
    match ext.as_str() {
        "jar" => {
            if matches!(engine.as_str(), "fabric" | "quilt" | "neoforge" | "forge") {
                Some(ContentKind::Mods)
            } else if matches!(engine.as_str(), "vanilla" | "snapshot") {
                None
            } else {
                Some(ContentKind::Plugins)
            }
        }
        "zip" => Some(ContentKind::ResourcePacks),
        _ => None,
    }
}

/// One content file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    /// Base file name, e.g. `essentials.jar` (no `.disabled` suffix).
    pub file_name: String,
    /// `false` while the file on disk is `<file_name>.disabled`.
    pub enabled: bool,
    pub bytes: u64,
    pub modified_unix: u64,
}

/// `<server_dir>/plugins/`.
pub fn plugins_dir(cfg: &Config) -> PathBuf {
    ContentKind::Plugins.dir(cfg)
}

/// Every content file of `kind`, enabled and disabled, sorted by name.
pub fn list_kind(cfg: &Config, kind: ContentKind) -> Vec<Plugin> {
    let Ok(read) = std::fs::read_dir(kind.dir(cfg)) else {
        return Vec::new();
    };
    let mut out: Vec<Plugin> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ext = kind.extension();
            let suffix = format!(".{ext}");
            let disabled = format!(".{ext}.disabled");
            let enabled = if name.ends_with(&suffix) {
                true
            } else if name.ends_with(&disabled) {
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
/// offline (enforced by the worker): a loaded file is locked on Windows.
pub fn set_enabled_kind(cfg: &Config, kind: ContentKind, file_name: &str, enabled: bool) -> Result<()> {
    check_id(kind, file_name)?;
    let dir = kind.dir(cfg);
    let (from, to) = if enabled {
        (disabled_name(file_name), file_name.to_string())
    } else {
        (file_name.to_string(), disabled_name(file_name))
    };
    if !dir.join(&from).is_file() {
        bail!("{file_name} is not in {}/", kind.key());
    }
    std::fs::rename(dir.join(&from), dir.join(&to))
        .with_context(|| format!("cannot rename {from} to {to}"))
}

/// Copy a picked file of the right extension into the kind's folder
/// (enabled). Refuses wrong extensions, folders, and duplicate names.
pub fn add_kind(cfg: &Config, kind: ContentKind, src: &Path) -> Result<Plugin> {
    let ext = kind.extension();
    if !src.is_file() || src.extension().and_then(|e| e.to_str()) != Some(ext) {
        bail!("{} is not a {ext} file for {}/", src.display(), kind.key());
    }
    let file_name = src
        .file_name()
        .context("content path without a name")?
        .to_string_lossy()
        .into_owned();
    check_id(kind, &file_name)?;
    let dir = kind.dir(cfg);
    if dir.join(&file_name).exists() || dir.join(disabled_name(&file_name)).exists() {
        bail!("{file_name} is already in {}/", kind.key());
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    std::fs::copy(src, dir.join(&file_name))
        .with_context(|| format!("cannot copy {} into {}/", src.display(), kind.key()))?;
    Ok(Plugin {
        file_name,
        enabled: true,
        bytes: std::fs::metadata(src).map(|m| m.len()).unwrap_or(0),
        modified_unix: now_unix(),
    })
}

/// Remove a content file (enabled or disabled variant).
pub fn delete_kind(cfg: &Config, kind: ContentKind, file_name: &str) -> Result<()> {
    check_id(kind, file_name)?;
    let dir = kind.dir(cfg);
    for name in [file_name.to_string(), disabled_name(file_name)] {
        let path = dir.join(&name);
        if path.is_file() {
            std::fs::remove_file(&path)
                .with_context(|| format!("cannot remove {}", path.display()))?;
            return Ok(());
        }
    }
    bail!("{file_name} is not in {}/", kind.key())
}

// -- Plugin-only wrappers (kept for existing callers) -----------------------

/// Every plugin jar in `plugins/`, enabled and disabled, sorted by name.
pub fn list(cfg: &Config) -> Vec<Plugin> {
    list_kind(cfg, ContentKind::Plugins)
}

pub fn set_enabled(cfg: &Config, file_name: &str, enabled: bool) -> Result<()> {
    set_enabled_kind(cfg, ContentKind::Plugins, file_name, enabled)
}

pub fn add(cfg: &Config, src: &Path) -> Result<Plugin> {
    add_kind(cfg, ContentKind::Plugins, src)
}

pub fn delete(cfg: &Config, file_name: &str) -> Result<()> {
    delete_kind(cfg, ContentKind::Plugins, file_name)
}

fn disabled_name(file_name: &str) -> String {
    format!("{file_name}.disabled")
}

/// Content ids are exactly one plain path component and a matching file
/// extension — a crafted id like `../evil.jar` can never escape the folder.
fn check_id(kind: ContentKind, id: &str) -> Result<()> {
    let mut components = Path::new(id).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(name)), None) if name == std::ffi::OsStr::new(id) => {}
        _ => bail!("invalid {} name {id:?}", kind.key()),
    }
    let ext = kind.extension();
    if !id.ends_with(&format!(".{ext}")) {
        bail!("{id:?} is not a .{ext} name for {}/", kind.key());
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

    #[test]
    fn each_kind_routes_to_its_own_folder_and_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let world = cfg.server_dir.join("world");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), b"level").unwrap();

        let mod_src = tmp.path().join("sodium.jar");
        std::fs::write(&mod_src, b"m").unwrap();
        add_kind(&cfg, ContentKind::Mods, &mod_src).unwrap();
        assert!(cfg.server_dir.join("mods").join("sodium.jar").is_file());
        assert!(list_kind(&cfg, ContentKind::Plugins).is_empty());

        let pack_src = tmp.path().join("faithful.zip");
        std::fs::write(&pack_src, b"p").unwrap();
        add_kind(&cfg, ContentKind::ResourcePacks, &pack_src).unwrap();
        assert!(cfg.server_dir.join("resourcepacks").join("faithful.zip").is_file());

        let dp_src = tmp.path().join("recipes.zip");
        std::fs::write(&dp_src, b"d").unwrap();
        add_kind(&cfg, ContentKind::DataPacks, &dp_src).unwrap();
        assert!(world.join("datapacks").join("recipes.zip").is_file());

        assert!(
            add_kind(&cfg, ContentKind::Mods, &pack_src).is_err(),
            "a .zip is not accepted by mods"
        );
        assert!(
            add_kind(&cfg, ContentKind::DataPacks, &mod_src).is_err(),
            "a .jar is not accepted by data packs"
        );
    }

    #[test]
    fn extension_routing_prefers_the_engine_defaults() {
        assert_eq!(kind_for_extension("paper", "a.jar"), Some(ContentKind::Plugins));
        assert_eq!(kind_for_extension("fabric", "a.jar"), Some(ContentKind::Mods));
        assert_eq!(kind_for_extension("vanilla", "a.jar"), None);
        assert_eq!(
            kind_for_extension("paper", "a.zip"),
            Some(ContentKind::ResourcePacks)
        );
        assert_eq!(kind_for_extension("paper", "a.txt"), None);
    }
}
