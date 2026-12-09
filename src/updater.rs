//! Safe update staging: `stage-plugin`, `update-paper` (Fill v3 API with
//! SHA-256 verification) and `apply_updates` (swap staged files on restart).

use crate::config::Config;
use crate::versions::{self, BuildSource};

use anyhow::{bail, Context, Result};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn stamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// stage-plugin
// ---------------------------------------------------------------------------

/// Copy a plugin `.jar` into `<updates>/plugins/` so `restart` /
/// `drain-restart` installs it into `<server_dir>/plugins/`.
pub fn stage_plugin(cfg: &Config, src: &str) -> Result<String> {
    // Tolerate a path wrapped in quotes, e.g. `stage-plugin "C:\mods\x.jar"`
    // (users on Windows routinely quote paths that contain spaces).
    let src = src.trim();
    let src = if (src.starts_with('"') && src.ends_with('"') && src.len() >= 2)
        || (src.starts_with('\'') && src.ends_with('\'') && src.len() >= 2)
    {
        &src[1..src.len() - 1]
    } else {
        src
    };

    let src_path = Path::new(src);
    if !src_path.exists() {
        bail!("file not found: {src}");
    }
    if !src_path.is_file() {
        bail!("not a file: {src}");
    }
    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if !ext.eq_ignore_ascii_case("jar") {
        bail!("stage-plugin only accepts .jar files (got: {src})");
    }

    let file_name = src_path.file_name().context("cannot determine file name")?;
    let dest_dir = cfg.updates_plugins_dir();
    std::fs::create_dir_all(&dest_dir)
        .with_context(|| format!("cannot create {}", dest_dir.display()))?;
    let dest = dest_dir.join(file_name);

    std::fs::copy(src_path, &dest)
        .with_context(|| format!("failed to copy {} → {}", src_path.display(), dest.display()))?;

    Ok(format!(
        "staged {} — will be installed into plugins/ on next restart",
        dest.display()
    ))
}

// ---------------------------------------------------------------------------
// update-paper
// ---------------------------------------------------------------------------

/// Resolve the newest stable build of the configured project/version through
/// the Fill source, download it, verify its SHA-256 and stage it.
///
/// The CLI command is itself the acknowledgement: the user named the version.
pub async fn update_paper(cfg: &Config) -> Result<String> {
    let src = versions::PaperSource::new(&cfg.paper_project)?;
    let builds = src.builds(&cfg.minecraft_version).await?;
    let build = versions::latest_stable(&builds).with_context(|| {
        format!(
            "no stable build for {} {}",
            cfg.paper_project, cfg.minecraft_version
        )
    })?;
    let target = versions::Target {
        project: cfg.paper_project.clone(),
        mc: cfg.minecraft_version.clone(),
        build: build.id,
        channel: build.channel,
        sha256: build.sha256.clone(),
    };

    println!(
        "> downloading {} build {}…",
        cfg.minecraft_version, target.build
    );
    let mut last = 0u64;
    let mut progress = |downloaded: u64, total: Option<u64>| {
        if let Some(total) = total.filter(|t| *t > 0) {
            let pct = downloaded * 100 / total;
            if pct >= last + 10 {
                last = pct;
                print!("\r> {pct}%");
            }
        }
    };
    let staged = versions::stage(cfg, &src, &target, true, &mut progress).await?;
    println!();
    Ok(format!(
        "Paper {} build {} verified and staged as {} — applied on next restart",
        target.mc,
        target.build,
        staged.path.display()
    ))
}

// ---------------------------------------------------------------------------
// apply_updates (runs while the server is stopped)
// ---------------------------------------------------------------------------

/// Move everything from `<updates>/` into the live server directory.
/// Returns a list of human-readable actions performed (empty = nothing staged).
pub fn apply_updates(cfg: &Config) -> Result<Vec<String>> {
    let mut applied = Vec::new();

    // 1) Server jar swap.
    let staged_jar = cfg.updates_dir.join(&cfg.jar_name);
    let mut applied_msg: Option<String> = None;
    if staged_jar.is_file() {
        // Full world backup when this swap changes the Minecraft version
        // (unknown metadata → back up; same version → skip).
        let staged_mc = crate::versions::read_sidecar(&crate::versions::staged_sidecar_path(cfg))
            .map(|s| s.mc)
            .unwrap_or_default();
        if crate::worlds::backup_needed(cfg, &staged_mc) {
            crate::worlds::backup_all(cfg)
                .context("world backup failed before applying the staged jar")?;
        }
        let live_jar = cfg.server_dir.join(&cfg.jar_name);
        if live_jar.is_file() {
            let backup_dir = cfg.updates_backup_dir();
            std::fs::create_dir_all(&backup_dir)
                .with_context(|| format!("cannot create {}", backup_dir.display()))?;
            let backup = backup_dir.join(format!("{}.{}", cfg.jar_name, stamp()));
            std::fs::rename(&live_jar, &backup).or_else(|_| {
                std::fs::copy(&live_jar, &backup)?;
                std::fs::remove_file(&live_jar)
            })?;
            applied.push(format!("{} backed up → {}", cfg.jar_name, backup.display()));
        }
        std::fs::copy(&staged_jar, &live_jar)
            .with_context(|| format!("failed to install {}", live_jar.display()))?;
        std::fs::remove_file(&staged_jar).ok();

        // Promote the staged sidecar so the Versions tab reports the right
        // target as soon as the jar has been swapped in.
        let staged_meta = crate::versions::staged_sidecar_path(cfg);
        if let Some(meta) = crate::versions::read_sidecar(&staged_meta) {
            let applied = crate::versions::Sidecar {
                stamped_at_unix: stamp(),
                ..meta
            };
            crate::versions::write_sidecar(&crate::versions::installed_sidecar_path(cfg), &applied)
                .context("failed to record the applied version")?;
            let _ = std::fs::remove_file(&staged_meta);
            applied_msg = Some(format!(
                "applied {} {} build {}",
                applied.project, applied.mc, applied.build
            ));
        }

        applied.push(format!("server jar updated → {}", live_jar.display()));
        if let Some(msg) = applied_msg {
            applied.push(msg);
        }
    }

    // 2) Plugin jars.
    let staged_plugins = cfg.updates_plugins_dir();
    if staged_plugins.is_dir() {
        let plugins_dir = cfg.server_dir.join("plugins");
        std::fs::create_dir_all(&plugins_dir)
            .with_context(|| format!("cannot create {}", plugins_dir.display()))?;

        let entries: Vec<_> = std::fs::read_dir(&staged_plugins)
            .with_context(|| format!("cannot read {}", staged_plugins.display()))?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();

        for path in entries {
            let is_jar = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jar"));
            if !is_jar {
                continue;
            }
            let Some(name) = path.file_name() else {
                continue;
            };
            let dest = plugins_dir.join(name);
            std::fs::copy(&path, &dest).with_context(|| {
                format!("failed to install {} → {}", path.display(), dest.display())
            })?;
            std::fs::remove_file(&path).ok();
            applied.push(format!("plugin installed → {}", dest.display()));
        }
    }

    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::tests::{cfg_in, test_jar};

    #[test]
    fn apply_updates_promotes_staged_sidecar_to_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        std::fs::create_dir_all(&cfg.server_dir).unwrap();
        let old = test_jar(&tmp.path().join("old"), "1.21.11", 4671);
        std::fs::copy(&old, cfg.server_dir.join("server.jar")).unwrap();
        let new = test_jar(&tmp.path().join("new"), "1.21.11", 4671);
        let target = crate::versions::Target {
            project: "paper".into(),
            mc: "1.21.11".into(),
            build: 133,
            channel: crate::versions::Channel::Stable,
            sha256: crate::versions::sha256_file(&new).unwrap(),
        };
        crate::versions::stage_from_file(&cfg, &target, &new, false).unwrap();

        let applied = apply_updates(&cfg).unwrap();
        assert!(cfg.updates_dir.join("installed.json").exists());
        assert!(!cfg.updates_dir.join("staged.json").exists());
        assert_eq!(
            std::fs::read(cfg.server_dir.join("server.jar")).unwrap(),
            std::fs::read(&new).unwrap()
        );
        assert!(
            applied.iter().any(|a| a.contains("build 133")),
            "{applied:?}"
        );
    }
}
