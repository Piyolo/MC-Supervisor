//! Local server jar cache: previously installed builds survive so switching
//! back to them never re-downloads.
//!
//! Entries are keyed by engine + version + build + SHA-256 and live next to
//! `supervisor.toml` in `<config_dir>/cache/jars/`, named
//! `{engine}_{mc}-build{build}-{sha16}.jar` — the name carries the key, so a
//! directory scan is the index. Legacy unprefixed names belong to Paper. Full
//! hash verification stays in `versions::install_from_file` /
//! `stage_from_file`, which verify every source regardless of where it came
//! from.

use crate::config::Config;
use crate::versions::Target;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// One cached jar. `sha256` is the 16-hex prefix embedded in the file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    pub project: String,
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

/// `<workspace>/cache/jars/`, or the legacy `<config_dir>/cache/jars/`.
pub fn cache_dir(cfg: &Config) -> PathBuf {
    cfg.cache_root()
}

/// Copy `src` into the cache under `target`'s key. Idempotent: an entry that
/// is already there is returned untouched.
pub fn store(cfg: &Config, target: &Target, src: &Path) -> Result<PathBuf> {
    let dir = cache_dir(cfg);
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let sha = if target.sha256.trim().is_empty() {
        crate::versions::sha256_file(src)?
    } else {
        target.sha256.clone()
    };
    let sha16: String = sha.chars().take(16).collect();
    let project = crate::engines::normalize(&target.project);
    let dest = dir.join(format!(
        "{project}_{}-build{}-{sha16}.jar",
        target.mc, target.build
    ));
    if dest.is_file() {
        return Ok(dest);
    }
    std::fs::copy(src, &dest).with_context(|| format!("failed to cache {}", dest.display()))?;
    Ok(dest)
}

/// The cached jar for one engine + version + build, if present.
pub fn lookup(cfg: &Config, project: &str, mc: &str, build: u64) -> Option<CacheEntry> {
    let project = crate::engines::normalize(project);
    index(cfg)
        .entries
        .into_iter()
        .find(|e| e.project == project && e.mc == mc && e.build == build)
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
        let Some((project, mc, build, sha)) = parse_name(stem) else {
            continue;
        };
        let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        out.bytes += bytes;
        out.entries.push(CacheEntry {
            project,
            mc,
            build,
            sha256: sha,
            path,
            bytes,
        });
    }
    out
}

/// Seed the cache from the jar the server actually runs.
///
/// A fresh config dir, a hand-dropped jar, or a first run before any
/// install leaves the CURRENT TARGET missing from the cache, which would
/// show an empty cache cell for the build the server is literally running.
/// Copy it in once so every refresh reports it as cached.
///
/// Idempotent: an existing `(project, mc, build)` entry short-circuits before
/// any hashing, so routine startup is a directory probe. Returns the entry
/// only when a copy actually happened — callers use that to decide whether a
/// seeding toast is warranted.
pub fn ensure_seeded(cfg: &Config) -> Result<Option<CacheEntry>> {
    let Some(target) = crate::versions::read_installed(cfg) else {
        return Ok(None);
    };
    // Build 0 means "version known, build unknown": no table row can
    // address it, so it never enters the cache.
    if target.build == 0 {
        return Ok(None);
    }
    // Installer engines live in their server folder (libraries, launchers,
    // mods), not as a single cached jar.
    if crate::installer::is_installer_engine(&target.project) {
        return Ok(None);
    }
    if lookup(cfg, &target.project, &target.mc, target.build).is_some() {
        return Ok(None);
    }
    let jar = cfg.server_dir.join(&cfg.jar_name);
    if !jar.is_file() {
        return Ok(None);
    }
    // The sidecar's declared hash can be stale (hand-dropped jar, partial
    // write): name the cache entry after the bytes actually on disk.
    let mut target = target;
    target.sha256 = crate::versions::sha256_file(&jar)?;
    store(cfg, &target, &jar)?;
    Ok(lookup(cfg, &target.project, &target.mc, target.build))
}

/// Remove one entry. `false` when nothing matched.
pub fn delete(cfg: &Config, project: &str, mc: &str, build: u64) -> Result<bool> {
    let Some(entry) = lookup(cfg, project, mc, build) else {
        return Ok(false);
    };
    std::fs::remove_file(&entry.path)
        .with_context(|| format!("failed to remove {}", entry.path.display()))?;
    Ok(true)
}

/// `{engine}_{mc}-build{build}-{sha16}` → parts (legacy names default to
/// `paper`). `rsplit_once` keeps this correct even if a version string ever
/// contained "-build" itself.
fn parse_name(stem: &str) -> Option<(String, String, u64, String)> {
    let (project, rest) = match stem.split_once('_') {
        Some((prefix, rest)) if crate::engines::is_known(prefix) => (prefix.to_string(), rest),
        _ => ("paper".to_string(), stem),
    };
    let (mc, rest) = rest.rsplit_once("-build")?;
    let (build, sha) = rest.split_once('-')?;
    let build: u64 = build.parse().ok()?;
    Some((project, mc.to_string(), build, sha.to_string()))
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

        let entry = lookup(&cfg, "paper", "1.21.11", 132).expect("cached");
        assert_eq!(entry.bytes, 9);
        assert_eq!(entry.path, stored);
        assert_eq!(entry.sha256, "abcdef0123456789", "sha16 in the name");

        let idx = index(&cfg);
        assert_eq!(idx.entries.len(), 1);
        assert_eq!(idx.bytes, 9);

        store(&cfg, &t, &src).unwrap();
        assert_eq!(index(&cfg).entries.len(), 1, "store is idempotent");

        assert!(delete(&cfg, "paper", "1.21.11", 132).unwrap());
        assert!(lookup(&cfg, "paper", "1.21.11", 132).is_none());
        assert!(
            !delete(&cfg, "paper", "1.21.11", 132).unwrap(),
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

        assert!(lookup(&cfg, "paper", "1.21.11", 132).is_some());
        assert!(lookup(&cfg, "paper", "1.21.11", 999).is_none(), "other build");
        assert!(lookup(&cfg, "paper", "26.4", 7).is_some());
        assert!(lookup(&cfg, "paper", "1.20.4", 132).is_none(), "other version");
        assert_eq!(index(&cfg).entries.len(), 3);
    }

    #[test]
    fn engines_keep_separate_cache_entries() {
        let (tmp, cfg) = fixture();
        let src = tmp.path().join("a.jar");
        std::fs::write(&src, b"x").unwrap();

        let mut fabric = target("1.21.11", 132);
        fabric.project = "fabric".into();
        store(&cfg, &fabric, &src).unwrap();
        assert!(lookup(&cfg, "fabric", "1.21.11", 132).is_some());
        assert!(
            lookup(&cfg, "paper", "1.21.11", 132).is_none(),
            "same mc/build under another engine is a different artifact"
        );
    }

    #[test]
    fn legacy_unprefixed_names_are_paper_entries() {
        let parsed = parse_name("1.21.11-build132-abcdef0123456789").unwrap();
        assert_eq!(parsed, ("paper".into(), "1.21.11".into(), 132, "abcdef0123456789".into()));
    }

    // -- Startup seeding ----------------------------------------------------

    use crate::versions::{installed_sidecar_path, sha256_file, write_sidecar, Sidecar};

    /// `with_defaults` leaves `updates_dir` CWD-relative; point it inside
    /// the fixture so sidecar reads never touch the repo.
    fn absolute_updates(cfg: &mut Config) {
        cfg.updates_dir = cfg.server_dir.join("updates");
    }

    fn sidecar(mc: &str, build: u64) -> Sidecar {
        Sidecar {
            project: "paper".into(),
            mc: mc.into(),
            build,
            channel: Channel::Stable,
            // Deliberately wrong: seeding must hash the actual file.
            sha256: "deadbeef".into(),
            world_version: Some(4180),
            stamped_at_unix: 0,
        }
    }

    #[test]
    fn ensure_seeded_copies_the_live_jar_once() {
        let (_tmp, mut cfg) = fixture();
        absolute_updates(&mut cfg);
        std::fs::create_dir_all(&cfg.server_dir).unwrap();
        let jar = b"live-jar-bytes";
        std::fs::write(cfg.server_dir.join("server.jar"), jar).unwrap();
        write_sidecar(&installed_sidecar_path(&cfg), &sidecar("1.21.11", 132)).unwrap();

        let seeded = ensure_seeded(&cfg).unwrap().expect("first call copies");
        assert_eq!((seeded.mc.as_str(), seeded.build), ("1.21.11", 132));

        let entry = lookup(&cfg, "paper", "1.21.11", 132).expect("registered in the index");
        assert_eq!(entry.bytes, jar.len() as u64, "copied byte-for-byte");
        let real = sha256_file(&cfg.server_dir.join("server.jar")).unwrap();
        assert_eq!(
            entry.sha256,
            real[..16],
            "the name carries the real file hash, not the sidecar's"
        );

        assert!(
            ensure_seeded(&cfg).unwrap().is_none(),
            "second call is a no-op"
        );

        delete(&cfg, "paper", "1.21.11", 132).unwrap();
        assert!(
            ensure_seeded(&cfg).unwrap().is_some(),
            "re-seeds after the entry disappeared"
        );
    }

    #[test]
    fn ensure_seeded_skips_when_there_is_nothing_to_seed() {
        let (_tmp, mut cfg) = fixture();
        absolute_updates(&mut cfg);
        std::fs::create_dir_all(&cfg.server_dir).unwrap();

        // No sidecar, no jar → target unknown.
        assert!(ensure_seeded(&cfg).unwrap().is_none());

        // Jar present but the sidecar reports an unknown build (0): not
        // addressable by any table row, so it never enters the cache.
        std::fs::write(cfg.server_dir.join("server.jar"), b"j").unwrap();
        let mut unknown = sidecar("1.21.11", 0);
        unknown.channel = Channel::Unknown;
        write_sidecar(&installed_sidecar_path(&cfg), &unknown).unwrap();
        assert!(ensure_seeded(&cfg).unwrap().is_none());
        assert!(
            index(&cfg).entries.is_empty(),
            "build 0 never enters the cache"
        );

        // Sidecar claims a build but the live jar is gone → nothing to copy.
        std::fs::remove_file(cfg.server_dir.join("server.jar")).unwrap();
        write_sidecar(&installed_sidecar_path(&cfg), &sidecar("1.21.11", 132)).unwrap();
        assert!(ensure_seeded(&cfg).unwrap().is_none());
        assert!(index(&cfg).entries.is_empty());
    }
}
