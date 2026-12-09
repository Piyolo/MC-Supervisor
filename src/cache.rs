//! Local Paper jar cache: previously installed builds survive so switching
//! back to them never re-downloads.
//!
//! Entries are keyed by version + build + SHA-256 and live next to
//! `supervisor.toml` in `<config_dir>/cache/jars/`, named
//! `{mc}-build{build}-{sha16}.jar` — the name carries the key, so a directory
//! scan is the index. Full hash verification stays in
//! `versions::install_from_file` / `stage_from_file`, which verify every
//! source regardless of where it came from.

use crate::config::Config;
use crate::versions::Target;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// One cached jar. `sha256` is the 16-hex prefix embedded in the file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    pub mc: String,
    pub build: u64,
    pub sha256: String,
    pub path: PathBuf,
    pub bytes: u64,
}

/// A full scan of the cache directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CacheIndex {
    pub entries: Vec<CacheEntry>,
    pub bytes: u64,
}

/// `<config_dir>/cache/jars/`.
pub fn cache_dir(cfg: &Config) -> PathBuf {
    cfg.config_dir.join("cache").join("jars")
}

/// Copy `src` into the cache under `target`'s key. Idempotent: an entry that
/// is already there is returned untouched.
pub fn store(cfg: &Config, target: &Target, src: &Path) -> Result<PathBuf> {
    let dir = cache_dir(cfg);
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let sha16: String = target.sha256.chars().take(16).collect();
    let dest = dir.join(format!("{}-build{}-{}.jar", target.mc, target.build, sha16));
    if dest.is_file() {
        return Ok(dest);
    }
    std::fs::copy(src, &dest).with_context(|| format!("failed to cache {}", dest.display()))?;
    Ok(dest)
}

/// The cached jar for one version + build, if present.
pub fn lookup(cfg: &Config, mc: &str, build: u64) -> Option<CacheEntry> {
    index(cfg)
        .entries
        .into_iter()
        .find(|e| e.mc == mc && e.build == build)
}

/// Scan the whole cache; unparseable files are ignored.
pub fn index(cfg: &Config) -> CacheIndex {
    let dir = cache_dir(cfg);
    let mut out = CacheIndex::default();
    let Ok(read) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jar") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((mc, build, sha)) = parse_name(stem) else {
            continue;
        };
        let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        out.bytes += bytes;
        out.entries.push(CacheEntry {
            mc,
            build,
            sha256: sha,
            path,
            bytes,
        });
    }
    out
}

/// Remove one entry. `false` when nothing matched.
pub fn delete(cfg: &Config, mc: &str, build: u64) -> Result<bool> {
    let Some(entry) = lookup(cfg, mc, build) else {
        return Ok(false);
    };
    std::fs::remove_file(&entry.path)
        .with_context(|| format!("failed to remove {}", entry.path.display()))?;
    Ok(true)
}

/// `{mc}-build{build}-{sha16}` → parts. `rsplit_once` keeps this correct
/// even if a version string ever contained "-build" itself.
fn parse_name(stem: &str) -> Option<(String, u64, String)> {
    let (mc, rest) = stem.rsplit_once("-build")?;
    let (build, sha) = rest.split_once('-')?;
    let build: u64 = build.parse().ok()?;
    Some((mc.to_string(), build, sha.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::Channel;

    fn fixture() -> (tempfile::TempDir, Config) {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = Config::with_defaults(tmp.path().join("server"), "server.jar".into());
        (tmp, cfg)
    }

    fn target(mc: &str, build: u64) -> Target {
        Target {
            project: "paper".into(),
            mc: mc.into(),
            build,
            channel: Channel::Stable,
            sha256: "abcdef0123456789fedcba".into(),
        }
    }

    #[test]
    fn store_lookup_index_delete_roundtrip() {
        let (tmp, cfg) = fixture();
        let src = tmp.path().join("dl.jar");
        std::fs::write(&src, b"jar-bytes").unwrap();

        let t = target("1.21.11", 132);
        let stored = store(&cfg, &t, &src).unwrap();
        assert!(stored.is_file(), "entry lands in the cache dir");

        let entry = lookup(&cfg, "1.21.11", 132).expect("cached");
        assert_eq!(entry.bytes, 9);
        assert_eq!(entry.path, stored);
        assert_eq!(entry.sha256, "abcdef0123456789", "sha16 in the name");

        let idx = index(&cfg);
        assert_eq!(idx.entries.len(), 1);
        assert_eq!(idx.bytes, 9);

        store(&cfg, &t, &src).unwrap();
        assert_eq!(index(&cfg).entries.len(), 1, "store is idempotent");

        assert!(delete(&cfg, "1.21.11", 132).unwrap());
        assert!(lookup(&cfg, "1.21.11", 132).is_none());
        assert!(
            !delete(&cfg, "1.21.11", 132).unwrap(),
            "second delete is a no-op"
        );
        assert_eq!(index(&cfg).bytes, 0);
    }

    #[test]
    fn lookup_ignores_other_versions() {
        let (tmp, cfg) = fixture();
        let src = tmp.path().join("a.jar");
        std::fs::write(&src, b"x").unwrap();

        store(&cfg, &target("1.21.11", 132), &src).unwrap();
        store(&cfg, &target("1.21.11", 133), &src).unwrap();
        store(&cfg, &target("26.4", 7), &src).unwrap();

        assert!(lookup(&cfg, "1.21.11", 132).is_some());
        assert!(lookup(&cfg, "1.21.11", 999).is_none(), "other build");
        assert!(lookup(&cfg, "26.4", 7).is_some());
        assert!(lookup(&cfg, "1.20.4", 132).is_none(), "other version");
        assert_eq!(index(&cfg).entries.len(), 3);
    }
}
