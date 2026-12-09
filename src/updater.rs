//! Safe update staging: `stage-plugin`, `update-paper` (Fill v3 API with
//! SHA-256 verification) and `apply_updates` (swap staged files on restart).

use crate::config::Config;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let out = hasher.finalize();
    let mut s = String::with_capacity(out.len() * 2);
    for b in out.iter() {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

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

/// Query the PaperMC Fill API (v3) for the configured project/version,
/// download the latest server jar, verify its SHA-256 and stage it.
pub async fn update_paper(cfg: &Config) -> Result<String> {
    let api_url = format!(
        "https://fill.papermc.io/v3/projects/{}/versions/{}/builds/latest",
        cfg.paper_project, cfg.minecraft_version
    );

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent("mc-supervisor (+local)")
        .build()
        .context("failed to build HTTP client")?;

    println!("> querying {api_url}");
    let resp = client
        .get(&api_url)
        .send()
        .await
        .with_context(|| format!("request failed: {api_url}"))?;
    if !resp.status().is_success() {
        bail!(
            "Fill API returned {} for {} (check paper_project / minecraft_version in supervisor.toml)",
            resp.status(),
            api_url
        );
    }

    let json: serde_json::Value = resp.json().await.context("invalid Fill API response")?;

    // downloads."server:default" { name, url, checksums.sha256, size }
    let downloads = json
        .get("downloads")
        .context("Fill response has no 'downloads'")?;
    let entry = downloads
        .get("server:default")
        .or_else(|| downloads.as_object().and_then(|o| o.values().next()))
        .context("Fill response has no server download entry")?;

    let jar_name = entry
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("server.jar");
    let dl_url = entry
        .get("url")
        .and_then(|v| v.as_str())
        .context("Fill response is missing the download URL")?;
    let expected_sha = entry
        .get("checksums")
        .and_then(|c| c.get("sha256"))
        .and_then(|v| v.as_str())
        .context("Fill response is missing sha256 checksum")?;
    let build_id = json
        .get("id")
        .and_then(|v| v.as_u64())
        .map(|b| b.to_string())
        .unwrap_or_else(|| "latest".into());

    println!("> downloading {jar_name} (build {build_id})…");
    let dl = client
        .get(dl_url)
        .send()
        .await
        .with_context(|| format!("download failed: {dl_url}"))?;
    if !dl.status().is_success() {
        bail!("download failed with status {}", dl.status());
    }
    let bytes = dl.bytes().await.context("failed to read download body")?;

    print!("> verifying SHA-256… ");
    let actual_sha = sha256_hex(&bytes);
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        println!("FAILED");
        bail!("SHA-256 mismatch — expected {expected_sha}, got {actual_sha}. Download discarded.");
    }
    println!("ok");

    std::fs::create_dir_all(&cfg.updates_dir)
        .with_context(|| format!("cannot create {}", cfg.updates_dir.display()))?;
    let dest = cfg.updates_dir.join(&cfg.jar_name);
    std::fs::write(&dest, &bytes).with_context(|| format!("failed to write {}", dest.display()))?;

    Ok(format!(
        "{jar_name} (build {build_id}, {} KiB) verified and staged as {} — applied on next restart",
        bytes.len() / 1024,
        dest.display()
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
