//! Versions: PaperMC build discovery, jar metadata, and safe stage/install.
//!
//! Fill v3 build lists are newest-first and `builds/latest` ignores channels, so
//! "latest stable" is always computed from the list.

use anyhow::{bail, Context, Result};
use std::future::Future;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Channel {
    Stable,
    Beta,
    Alpha,
    Unknown,
}

impl Channel {
    pub fn parse(raw: &str) -> Channel {
        match raw.trim().to_ascii_uppercase().as_str() {
            "STABLE" => Channel::Stable,
            "BETA" => Channel::Beta,
            "ALPHA" => Channel::Alpha,
            _ => Channel::Unknown,
        }
    }

    pub fn is_stable(self) -> bool {
        matches!(self, Channel::Stable)
    }

    pub fn label(self) -> &'static str {
        match self {
            Channel::Stable => "STABLE",
            Channel::Beta => "BETA",
            Channel::Alpha => "ALPHA",
            Channel::Unknown => "UNKNOWN",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionGroup {
    pub major: String,
    pub versions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    pub id: u64,
    pub channel: Channel,
    pub published: String,
    pub sha256: String,
    pub size: u64,
    pub url: String,
    /// Raw upstream version string (loader version, Forge/NeoForge build,
    /// Modrinth version id, or Minecraft id). Installer engines need it to
    /// build their headless install command; direct-jar engines may leave it
    /// empty.
    pub version: String,
}

/// A selected jar. `build == 0` means "unknown" (detected from a jar rather
/// than from Fill metadata).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub project: String,
    pub mc: String,
    pub build: u64,
    pub channel: Channel,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldChange {
    Same,
    Upgrade,
    Downgrade,
    Unknown,
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

pub fn parse_versions(json: &serde_json::Value) -> Result<Vec<VersionGroup>> {
    let map = json
        .get("versions")
        .and_then(|v| v.as_object())
        .context("Fill project response has no 'versions' object")?;
    let mut groups = Vec::with_capacity(map.len());
    for (major, releases) in map {
        let versions = releases
            .as_array()
            .with_context(|| format!("versions.{major} is not an array"))?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect::<Vec<_>>();
        groups.push(VersionGroup {
            major: major.clone(),
            versions,
        });
    }
    // serde_json maps are key-ordered, not API-ordered: sort newest-first by
    // the leading numeric components so 26.x sits above 1.21.
    groups.sort_by_key(|g| std::cmp::Reverse(version_key(&g.major)));
    Ok(groups)
}

fn version_key(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        })
        .collect()
}

pub fn parse_builds(json: &serde_json::Value) -> Result<Vec<Build>> {
    let entries = json
        .as_array()
        .context("Fill builds response is not an array")?;
    let mut builds = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(id) = entry.get("id").and_then(|v| v.as_u64()) else {
            continue;
        };
        let downloads = entry.get("downloads");
        let download = downloads.and_then(|d| d.get("server:default")).or_else(|| {
            downloads
                .and_then(|d| d.as_object())
                .and_then(|o| o.values().next())
        });
        let Some(download) = download else { continue };
        let Some(sha256) = download
            .get("checksums")
            .and_then(|c| c.get("sha256"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(url) = download.get("url").and_then(|v| v.as_str()) else {
            continue;
        };
        builds.push(Build {
            id,
            channel: entry
                .get("channel")
                .and_then(|v| v.as_str())
                .map(Channel::parse)
                .unwrap_or(Channel::Unknown),
            published: entry
                .get("time")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            sha256: sha256.to_string(),
            size: download.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
            url: url.to_string(),
            version: String::new(),
        });
    }
    Ok(builds)
}

pub fn latest_stable(builds: &[Build]) -> Option<&Build> {
    builds.iter().find(|b| b.channel.is_stable())
}

pub fn is_experimental_version(mc: &str) -> bool {
    mc.contains("-pre") || mc.contains("-rc")
}

pub fn direction_from_order(
    groups: &[VersionGroup],
    target_mc: &str,
    current_mc: &str,
) -> WorldChange {
    if target_mc == current_mc {
        return WorldChange::Same;
    }
    let position = |mc: &str| {
        let mut index = 0;
        for group in groups {
            for version in &group.versions {
                if version == mc {
                    return Some(index);
                }
                index += 1;
            }
        }
        None
    };
    match (position(target_mc), position(current_mc)) {
        (Some(target), Some(current)) if target < current => WorldChange::Upgrade,
        (Some(target), Some(current)) if target > current => WorldChange::Downgrade,
        _ => WorldChange::Unknown,
    }
}

// ---------------------------------------------------------------------------
// Jar metadata and sidecars
// ---------------------------------------------------------------------------

use crate::config::Config;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What a jar's `version.json` says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarVersion {
    pub mc: String,
    pub world_version: Option<u32>,
}

/// One sidecar file next to the staged/installed jar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sidecar {
    pub project: String,
    pub mc: String,
    pub build: u64,
    pub channel: Channel,
    pub sha256: String,
    pub world_version: Option<u32>,
    pub stamped_at_unix: u64,
}

/// Read `version.json` from a Paper jar. Any unreadable jar yields `None`.
pub fn read_jar_version(path: &Path) -> Option<JarVersion> {
    let file = std::fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let entry = archive.by_name("version.json").ok()?;
    let raw: serde_json::Value = serde_json::from_reader(entry).ok()?;
    Some(JarVersion {
        mc: raw.get("id")?.as_str()?.to_string(),
        world_version: raw
            .get("world_version")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32),
    })
}

pub fn read_sidecar(path: &Path) -> Option<Sidecar> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_sidecar(path: &Path, sidecar: &Sidecar) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let json = serde_json::to_vec_pretty(sidecar).context("failed to encode sidecar")?;
    std::fs::write(path, json).with_context(|| format!("cannot write {}", path.display()))
}

pub fn staged_sidecar_path(cfg: &Config) -> PathBuf {
    cfg.updates_dir.join("staged.json")
}

pub fn installed_sidecar_path(cfg: &Config) -> PathBuf {
    cfg.updates_dir.join("installed.json")
}

/// Record of the MC version the server last booted on — the downgrade
/// warning compares against this, not against whatever is merely installed
/// (a jar can be installed and never successfully run).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastBoot {
    pub mc: String,
    pub at_unix: u64,
}

pub fn last_boot_path(cfg: &Config) -> PathBuf {
    cfg.updates_dir.join("last_boot.json")
}

/// Record that the server booted with `mc` (stamped now).
pub fn write_last_boot(cfg: &Config, mc: &str) -> Result<()> {
    let path = last_boot_path(cfg);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let rec = LastBoot {
        mc: mc.into(),
        at_unix: now_unix_millis() as u64,
    };
    let json = serde_json::to_vec_pretty(&rec).context("failed to encode last boot")?;
    std::fs::write(&path, json).with_context(|| format!("cannot write {}", path.display()))
}

/// What `last_boot.json` says, if anything.
pub fn read_last_boot(cfg: &Config) -> Option<LastBoot> {
    let text = std::fs::read_to_string(last_boot_path(cfg)).ok()?;
    serde_json::from_str(&text).ok()
}

fn sidecar_target(sidecar: Sidecar) -> Target {
    Target {
        project: sidecar.project,
        mc: sidecar.mc,
        build: sidecar.build,
        channel: sidecar.channel,
        sha256: sidecar.sha256,
    }
}

fn jar_target(cfg: &Config, version: JarVersion) -> Target {
    Target {
        project: cfg.paper_project.clone(),
        mc: version.mc,
        build: 0,
        channel: Channel::Unknown,
        sha256: String::new(),
    }
}

/// Target of a staged jar: sidecar first, then the jar itself.
pub fn read_staged(cfg: &Config) -> Option<Target> {
    if let Some(sidecar) = read_sidecar(&staged_sidecar_path(cfg)) {
        return Some(sidecar_target(sidecar));
    }
    let jar = cfg.updates_dir.join(&cfg.jar_name);
    if jar.is_file() {
        if let Some(version) = read_jar_version(&jar) {
            return Some(jar_target(cfg, version));
        }
    }
    None
}

/// Target of the live jar: sidecar, then `version.json`, then
/// `version_history.json`, then "unknown".
pub fn read_installed(cfg: &Config) -> Option<Target> {
    if let Some(sidecar) = read_sidecar(&installed_sidecar_path(cfg)) {
        return Some(sidecar_target(sidecar));
    }
    let jar = cfg.server_dir.join(&cfg.jar_name);
    let from_jar = read_jar_version(&jar);
    let from_history = std::fs::read_to_string(cfg.server_dir.join("version_history.json"))
        .ok()
        .and_then(|text| parse_version_history(&text));
    match (from_jar, from_history) {
        (Some(version), Some((_, build))) => Some(Target {
            build,
            ..jar_target(cfg, version)
        }),
        (Some(version), None) => Some(jar_target(cfg, version)),
        (None, Some((mc, build))) => Some(Target {
            project: cfg.paper_project.clone(),
            mc,
            build,
            channel: Channel::Unknown,
            sha256: String::new(),
        }),
        (None, None) => None,
    }
}

/// World format of the live jar: sidecar first, then `version.json`.
pub fn installed_version(cfg: &Config) -> Option<JarVersion> {
    if let Some(sidecar) = read_sidecar(&installed_sidecar_path(cfg)) {
        if sidecar.world_version.is_some() {
            return Some(JarVersion {
                mc: sidecar.mc,
                world_version: sidecar.world_version,
            });
        }
    }
    read_jar_version(&cfg.server_dir.join(&cfg.jar_name))
}

/// The two-layer world gate: only differing *formats* change anything.
pub fn world_change(current: Option<&JarVersion>, target: &JarVersion) -> WorldChange {
    let (Some(current), Some(target)) =
        (current.and_then(|c| c.world_version), target.world_version)
    else {
        return WorldChange::Unknown;
    };
    if current == target {
        WorldChange::Same
    } else if target > current {
        WorldChange::Upgrade
    } else {
        WorldChange::Downgrade
    }
}

/// Best-effort build number from Paper's `version_history.json`, whose
/// `currentVersion` looks like `1.21.11-132-c5eb079 (MC: 1.21.11)`.
pub fn parse_version_history(text: &str) -> Option<(String, u64)> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    let value = json.get("currentVersion")?.as_str()?;
    let mut parts = value.split(" (MC: ");
    let stamp = parts.next()?;
    let mc = parts.next()?.strip_suffix(')')?;
    let mut stamp_parts = stamp.split('-');
    stamp_parts.next()?;
    let build = stamp_parts.next()?.parse::<u64>().ok()?;
    Some((mc.to_string(), build))
}

// ---------------------------------------------------------------------------
// Stage / install / cancel
// ---------------------------------------------------------------------------

use sha2::{Digest, Sha256};
use std::io::{BufWriter, Read, Write};
use std::time::{SystemTime, UNIX_EPOCH};

/// A jar ready to be applied on the next start/restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub target: Target,
    pub path: PathBuf,
}

/// A jar swapped into the live server directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub target: Target,
    pub world_change: WorldChange,
    pub backup: Option<PathBuf>,
}

pub(crate) fn hex(out: impl AsRef<[u8]>) -> String {
    let out = out.as_ref();
    let mut s = String::with_capacity(out.len() * 2);
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).context("failed to hash file")?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex(hasher.finalize()))
}

/// Two-layer world gate for both staging and installing: only a *known*
/// differing format is refused. An unknown current format is the UI's job —
/// the tab requires acknowledgement before it dispatches anything.
/// Returns the change alongside the target's `version.json`.
fn world_gate(
    cfg: &Config,
    target: &Target,
    src: &Path,
    acknowledge_world_change: bool,
) -> Result<(WorldChange, JarVersion)> {
    let engine = crate::engines::normalize(&target.project);
    let target_version = match read_jar_version(src) {
        Some(v) => v,
        None if engine == "paper" => {
            bail!("downloaded jar has no version.json")
        }
        // Vanilla, plugin forks and mod loaders do not ship Paper's
        // version.json; the selected target is the source of truth.
        None => JarVersion {
            mc: target.mc.clone(),
            world_version: None,
        },
    };
    let installed = installed_version(cfg);
    let change = world_change(installed.as_ref(), &target_version);
    if matches!(change, WorldChange::Upgrade | WorldChange::Downgrade) && !acknowledge_world_change
    {
        bail!("the downloaded jar targets a different world format; confirm and retry");
    }
    Ok((change, target_version))
}

fn verify_hash(target: &Target, src: &Path) -> Result<()> {
    if target.sha256.trim().is_empty() {
        // Engines without a published checksum (Mojang, Spigot, Fabric).
        return Ok(());
    }
    let actual = sha256_file(src)?;
    if !actual.eq_ignore_ascii_case(&target.sha256) {
        bail!(
            "SHA-256 mismatch — expected {}, got {actual}. Download discarded.",
            target.sha256
        );
    }
    Ok(())
}

/// Verify, apply the world gate, then place the jar in the staging area.
pub fn stage_from_file(
    cfg: &Config,
    target: &Target,
    src: &Path,
    acknowledge_world_change: bool,
) -> Result<Staged> {
    verify_hash(target, src)?;
    let (_, target_version) = world_gate(cfg, target, src, acknowledge_world_change)?;

    std::fs::create_dir_all(&cfg.updates_dir)
        .with_context(|| format!("cannot create {}", cfg.updates_dir.display()))?;
    let dest = cfg.updates_dir.join(&cfg.jar_name);
    std::fs::copy(src, &dest)
        .map(|_| ())
        .or_else(|_| std::fs::rename(src, &dest))
        .with_context(|| format!("failed to stage {}", dest.display()))?;

    let sidecar = Sidecar {
        project: target.project.clone(),
        mc: target.mc.clone(),
        build: target.build,
        channel: target.channel,
        sha256: target.sha256.clone(),
        world_version: target_version.world_version,
        stamped_at_unix: now_unix(),
    };
    write_sidecar(&staged_sidecar_path(cfg), &sidecar)?;
    Ok(Staged {
        target: target.clone(),
        path: dest,
    })
}

/// Verify, apply the world gate, back up the live jar, swap the new one in.
pub fn install_from_file(
    cfg: &Config,
    target: &Target,
    src: &Path,
    acknowledge_world_change: bool,
) -> Result<Installed> {
    verify_hash(target, src)?;
    let (change, target_version) = world_gate(cfg, target, src, acknowledge_world_change)?;

    // Full world backup first: a switch to another Minecraft version must
    // never touch the worlds without a copy on disk (same-version build
    // swaps skip this — nothing about the world format changes).
    if crate::worlds::backup_needed(cfg, &target.mc) {
        crate::worlds::backup_all(cfg).context("world backup failed before the version switch")?;
    }

    let live = cfg.server_dir.join(&cfg.jar_name);
    let mut backup = None;
    if live.is_file() {
        std::fs::create_dir_all(cfg.backups_dir())
            .with_context(|| format!("cannot create {}", cfg.backups_dir().display()))?;
        let dest = cfg
            .backups_dir()
            .join(format!("{}.{}", cfg.jar_name, now_unix_millis()));
        std::fs::rename(&live, &dest)
            .or_else(|_| {
                std::fs::copy(&live, &dest)?;
                std::fs::remove_file(&live)
            })
            .with_context(|| format!("failed to back up {}", live.display()))?;
        backup = Some(dest);
    }
    std::fs::create_dir_all(&cfg.server_dir)
        .with_context(|| format!("cannot create {}", cfg.server_dir.display()))?;
    std::fs::copy(src, &live).with_context(|| format!("failed to install {}", live.display()))?;

    let sidecar = Sidecar {
        project: target.project.clone(),
        mc: target.mc.clone(),
        build: target.build,
        channel: target.channel,
        sha256: target.sha256.clone(),
        world_version: target_version.world_version,
        stamped_at_unix: now_unix(),
    };
    write_sidecar(&installed_sidecar_path(cfg), &sidecar)?;

    let _ = std::fs::remove_file(cfg.updates_dir.join(&cfg.jar_name));
    let _ = std::fs::remove_file(staged_sidecar_path(cfg));

    Ok(Installed {
        target: target.clone(),
        world_change: change,
        backup,
    })
}

/// Drop the staged jar and its sidecar. Missing files are not an error.
pub fn cancel_staged(cfg: &Config) -> Result<()> {
    let jar = cfg.updates_dir.join(&cfg.jar_name);
    if let Err(e) = std::fs::remove_file(&jar) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e).with_context(|| format!("failed to remove {}", jar.display()));
        }
    }
    let sidecar = staged_sidecar_path(cfg);
    if let Err(e) = std::fs::remove_file(&sidecar) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e).with_context(|| format!("failed to remove {}", sidecar.display()));
        }
    }
    Ok(())
}

async fn resolve_build<C: BuildSource>(src: &C, target: &Target) -> Result<Build> {
    let builds = src.builds(&target.mc).await?;
    let build = builds
        .into_iter()
        .find(|b| b.id == target.build)
        .with_context(|| {
            format!(
                "build {} is no longer published for {} {}",
                target.build, target.project, target.mc
            )
        })?;
    if !target.sha256.trim().is_empty() && !build.sha256.eq_ignore_ascii_case(&target.sha256) {
        bail!(
            "build {} checksum changed since it was listed (expected {}, got {})",
            target.build,
            target.sha256,
            build.sha256
        );
    }
    Ok(build)
}

async fn download_verified(
    cfg: &Config,
    url: &str,
    expected_sha: &str,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<PathBuf> {
    std::fs::create_dir_all(&cfg.updates_dir)
        .with_context(|| format!("cannot create {}", cfg.updates_dir.display()))?;
    let tag = if expected_sha.trim().is_empty() {
        "unverified"
    } else {
        expected_sha
    };
    let temp = cfg.updates_dir.join(format!(".tmp-{tag}.jar"));
    let result = download_to(&temp, url, expected_sha, progress).await;
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

async fn download_to(
    path: &Path,
    url: &str,
    expected_sha: &str,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<PathBuf> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .user_agent("MC-Supervisor (+local)")
        .build()
        .context("failed to build HTTP client")?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("download failed: {url}"))?;
    if !resp.status().is_success() {
        bail!("download failed with status {}", resp.status());
    }
    let total = resp.content_length();

    let mut file = BufWriter::new(
        std::fs::File::create(path).with_context(|| format!("cannot create {}", path.display()))?,
    );
    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    while let Some(chunk) = resp.chunk().await.context("failed to read download body")? {
        hasher.update(&chunk);
        file.write_all(&chunk).context("failed to write download")?;
        downloaded += chunk.len() as u64;
        progress(downloaded, total);
    }
    file.flush().context("failed to flush download")?;

    let actual = hex(hasher.finalize());
    if !expected_sha.trim().is_empty() && !actual.eq_ignore_ascii_case(expected_sha) {
        bail!("SHA-256 mismatch — expected {expected_sha}, got {actual}. Download discarded.");
    }
    Ok(path.to_path_buf())
}

/// Give a downloaded jar its actual hash when the engine publishes none,
/// so cache names and sidecars still carry a real checksum.
async fn download_for_target<C: BuildSource>(
    cfg: &Config,
    src: &C,
    target: &Target,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<(Target, PathBuf)> {
    let build = resolve_build(src, target).await?;
    let temp = download_verified(cfg, &build.url, &target.sha256, progress).await?;
    let mut effective = target.clone();
    if effective.sha256.trim().is_empty() {
        effective.sha256 = sha256_file(&temp)?;
    }
    Ok((effective, temp))
}

/// Download the target build and stage it (applies on the next start).
pub async fn stage<C: BuildSource>(
    cfg: &Config,
    src: &C,
    target: &Target,
    acknowledge_world_change: bool,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<Staged> {
    if crate::installer::is_installer_engine(&target.project) {
        bail!(
            "{} installs run headless inside the server folder while OFFLINE — stop the server and choose Install",
            crate::engines::label(&target.project)
        );
    }
    // Cache hit: serve it locally — no network, no progress events. The
    // cached file is still hash-verified against `target` by stage_from_file.
    if let Some(cached) = crate::cache::lookup(cfg, &target.project, &target.mc, target.build) {
        return stage_from_file(cfg, target, &cached.path, acknowledge_world_change);
    }
    let (effective, temp) = download_for_target(cfg, src, target, progress).await?;
    // download_verified checked the SHA-256 (when published), so the bytes are
    // worth keeping even if the world gate below rejects the swap.
    let _ = crate::cache::store(cfg, &effective, &temp);
    let outcome = stage_from_file(cfg, &effective, &temp, acknowledge_world_change);
    let _ = std::fs::remove_file(&temp);
    outcome
}

/// Download the target build and swap it into the live jar (server OFFLINE).
pub async fn install_now<C: BuildSource>(
    cfg: &Config,
    src: &C,
    target: &Target,
    acknowledge_world_change: bool,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<Installed> {
    if crate::installer::is_installer_engine(&target.project) {
        bail!(
            "{} installs run headless inside the server folder while OFFLINE — stop the server and choose Install",
            crate::engines::label(&target.project)
        );
    }
    // Cache hit: instant switch, no download (see `stage`).
    if let Some(cached) = crate::cache::lookup(cfg, &target.project, &target.mc, target.build) {
        return install_from_file(cfg, target, &cached.path, acknowledge_world_change);
    }
    let (effective, temp) = download_for_target(cfg, src, target, progress).await?;
    let _ = crate::cache::store(cfg, &effective, &temp);
    let outcome = install_from_file(cfg, &effective, &temp, acknowledge_world_change);
    let _ = std::fs::remove_file(&temp);
    outcome
}

/// Headless install for Quilt, NeoForge, Forge and Modrinth. The installer
/// or `.mrpack` is fetched on demand, run inside `cfg.server_dir` with the
/// resolved Java runtime, and only applied while the server is offline.
pub async fn install_engine<C: BuildSource>(
    cfg: &Config,
    src: &C,
    target: &Target,
    acknowledge_world_change: bool,
    java: &Path,
    cb: &mut (dyn FnMut(crate::installer::InstallPhase, u64, Option<u64>) + Send),
) -> Result<Installed> {
    let target_version = JarVersion {
        mc: target.mc.clone(),
        world_version: None,
    };
    let installed = installed_version(cfg);
    let change = world_change(installed.as_ref(), &target_version);
    if matches!(change, WorldChange::Upgrade | WorldChange::Downgrade)
        && !acknowledge_world_change
    {
        bail!("the selected version targets a different world format; confirm and retry");
    }
    let build = resolve_build(src, target).await?;
    // Back up before the installer writes into the server folder — a version
    // switch must never touch worlds without a copy on disk.
    if crate::worlds::backup_needed(cfg, &target.mc) {
        crate::worlds::backup_all(cfg).context("world backup failed before the version switch")?;
    }
    std::fs::create_dir_all(&cfg.server_dir)
        .with_context(|| format!("cannot create {}", cfg.server_dir.display()))?;
    let outcome = crate::installer::install_build(cfg, target, &build, java, cb).await?;
    let sha256 = if !outcome.sha256.trim().is_empty() {
        outcome.sha256
    } else if !target.sha256.trim().is_empty() {
        target.sha256.clone()
    } else {
        build.sha256.clone()
    };
    let effective = Target {
        sha256,
        ..target.clone()
    };
    let sidecar = Sidecar {
        project: effective.project.clone(),
        mc: effective.mc.clone(),
        build: effective.build,
        channel: effective.channel,
        sha256: effective.sha256.clone(),
        world_version: None,
        stamped_at_unix: now_unix(),
    };
    write_sidecar(&installed_sidecar_path(cfg), &sidecar)?;
    // A pending staged direct-jar update must not override the fresh install.
    let _ = cancel_staged(cfg);
    cb(crate::installer::InstallPhase::Ready, 0, None);
    Ok(Installed {
        target: effective,
        world_change: change,
        backup: None,
    })
}

// ---------------------------------------------------------------------------
// Source
// ---------------------------------------------------------------------------

pub trait BuildSource {
    fn versions(&self) -> impl Future<Output = Result<Vec<VersionGroup>>> + Send;
    fn builds(&self, mc: &str) -> impl Future<Output = Result<Vec<Build>>> + Send;
}

pub struct PaperSource {
    client: reqwest::Client,
    project: String,
}

impl PaperSource {
    pub fn new(project: impl Into<String>) -> Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .user_agent("MC-Supervisor (+local)")
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            client,
            project: project.into(),
        })
    }

    async fn get_json(&self, url: &str) -> Result<serde_json::Value> {
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .with_context(|| format!("request failed: {url}"))?;
        if !resp.status().is_success() {
            bail!("Fill API returned {} for {url}", resp.status());
        }
        resp.json().await.context("invalid Fill API response")
    }
}

impl BuildSource for PaperSource {
    async fn versions(&self) -> Result<Vec<VersionGroup>> {
        let url = format!("https://fill.papermc.io/v3/projects/{}", self.project);
        parse_versions(&self.get_json(&url).await?)
    }

    async fn builds(&self, mc: &str) -> Result<Vec<Build>> {
        let url = format!(
            "https://fill.papermc.io/v3/projects/{}/versions/{mc}/builds",
            self.project
        );
        parse_builds(&self.get_json(&url).await?)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn parse_versions_preserves_api_order() {
        let json: serde_json::Value = serde_json::from_str(
            r#"{
                "project": "paper",
                "versions": {
                    "26.4": ["26.4"],
                    "1.21": ["1.21.11", "1.21.11-rc3", "1.21.11-pre5", "1.21"]
                }
            }"#,
        )
        .unwrap();
        let groups = parse_versions(&json).unwrap();
        assert_eq!(groups[0].major, "26.4");
        assert_eq!(groups[1].major, "1.21");
        assert_eq!(
            groups[1].versions,
            vec!["1.21.11", "1.21.11-rc3", "1.21.11-pre5", "1.21"]
        );
    }

    #[test]
    fn parse_builds_keeps_checksummed_builds_and_marks_unknown_channels() {
        let json: serde_json::Value = serde_json::from_str(
            r#"[{
                "id": 132, "time": "2026-05-11T11:43:09Z", "channel": "STABLE",
                "downloads": {"server:default": {"name": "paper.jar", "size": 10,
                    "checksums": {"sha256": "aa"}, "url": "https://example/132.jar"}}
            }, {
                "id": 131, "time": "2026-05-10T00:00:00Z", "channel": "BETA",
                "downloads": {"server:default": {"name": "paper.jar", "size": 11,
                    "checksums": {"sha256": "bb"}, "url": "https://example/131.jar"}}
            }, {
                "id": 130, "time": "2026-05-09T00:00:00Z", "channel": "ALPHA",
                "downloads": {"server:default": {"name": "paper.jar", "size": 12,
                    "checksums": {"sha256": "cc"}, "url": "https://example/130.jar"}}
            }, {
                "id": 129, "time": "2026-05-08T00:00:00Z", "channel": "STABLE",
                "downloads": {"server:default": {"name": "paper.jar", "size": 13,
                    "checksums": {}, "url": "https://example/129.jar"}}
            }, {
                "id": 128, "time": "2026-05-07T00:00:00Z", "channel": "CANARY",
                "downloads": {"server:default": {"name": "paper.jar", "size": 14,
                    "checksums": {"sha256": "dd"}, "url": "https://example/128.jar"}}
            }]"#,
        )
        .unwrap();
        let builds = parse_builds(&json).unwrap();
        assert_eq!(
            builds.iter().map(|b| b.id).collect::<Vec<_>>(),
            vec![132, 131, 130, 128]
        );
        assert_eq!(builds[0].channel, Channel::Stable);
        assert_eq!(builds[3].channel, Channel::Unknown);
        assert_eq!(builds[0].sha256, "aa");
        assert_eq!(builds[0].size, 10);
    }

    #[test]
    fn latest_stable_skips_beta_and_alpha() {
        let builds = vec![
            build(133, Channel::Beta, "aa"),
            build(132, Channel::Stable, "bb"),
            build(131, Channel::Stable, "cc"),
        ];
        assert_eq!(latest_stable(&builds).map(|b| b.id), Some(132));
        assert!(latest_stable(&[build(1, Channel::Alpha, "dd")]).is_none());
    }

    #[test]
    fn pre_and_rc_versions_are_experimental() {
        assert!(is_experimental_version("1.21.11-rc3"));
        assert!(is_experimental_version("1.21.11-pre5"));
        assert!(!is_experimental_version("1.21.11"));
        assert!(!is_experimental_version("26.4"));
    }

    #[test]
    fn direction_from_order_covers_all_four_cases() {
        let groups = vec![
            VersionGroup {
                major: "26.4".into(),
                versions: vec!["26.4".into()],
            },
            VersionGroup {
                major: "1.21".into(),
                versions: vec!["1.21.11".into(), "1.21".into()],
            },
        ];
        assert_eq!(
            direction_from_order(&groups, "1.21.11", "1.21.11"),
            WorldChange::Same
        );
        assert_eq!(
            direction_from_order(&groups, "26.4", "1.21.11"),
            WorldChange::Upgrade
        );
        assert_eq!(
            direction_from_order(&groups, "1.21.11", "26.4"),
            WorldChange::Downgrade
        );
        assert_eq!(
            direction_from_order(&groups, "1.20.6", "1.21.11"),
            WorldChange::Unknown
        );
    }

    fn build(id: u64, channel: Channel, sha: &str) -> Build {
        Build {
            id,
            channel,
            published: "2026-05-11T11:43:09Z".into(),
            sha256: sha.into(),
            size: 1,
            url: format!("https://example/{id}.jar"),
            version: id.to_string(),
        }
    }

    // -- Task 2 fixtures ----------------------------------------------------

    use std::path::{Path, PathBuf};

    pub(crate) fn test_jar(dir: &Path, mc: &str, world_version: u32) -> PathBuf {
        use std::io::Write;
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(format!("fixture-{mc}-{world_version}.jar"));
        let file = std::fs::File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("version.json", opts).unwrap();
        write!(
            zip,
            r#"{{"id":"{mc}","world_version":{world_version},"stable":true}}"#
        )
        .unwrap();
        zip.finish().unwrap();
        path
    }

    pub(crate) fn cfg_in(tmp: &Path) -> crate::config::Config {
        let mut cfg = crate::config::Config::with_defaults(tmp.join("server"), "server.jar".into());
        cfg.updates_dir = tmp.join("updates");
        cfg
    }

    #[test]
    fn last_boot_sidecar_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        assert!(read_last_boot(&cfg).is_none(), "no record yet");

        write_last_boot(&cfg, "1.21.11").unwrap();
        let rec = read_last_boot(&cfg).expect("record");
        assert_eq!(rec.mc, "1.21.11");
        assert!(rec.at_unix > 0);
    }

    #[test]
    fn read_jar_version_reads_version_json() {
        let tmp = tempfile::tempdir().unwrap();
        let jar = test_jar(tmp.path(), "1.21.11", 4671);
        assert_eq!(read_jar_version(&jar).unwrap().mc, "1.21.11");
        assert_eq!(read_jar_version(&jar).unwrap().world_version, Some(4671));
        assert!(read_jar_version(&tmp.path().join("missing.jar")).is_none());
    }

    #[test]
    fn sidecar_round_trips_and_tolerates_unknown_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("installed.json");
        let s = Sidecar {
            project: "paper".into(),
            mc: "1.21.11".into(),
            build: 132,
            channel: Channel::Stable,
            sha256: "abc".into(),
            world_version: Some(4671),
            stamped_at_unix: 1,
        };
        write_sidecar(&path, &s).unwrap();
        assert_eq!(read_sidecar(&path).unwrap().build, 132);
        std::fs::write(
            &path,
            r#"{"project":"paper","mc":"1.21.11","build":132,"channel":"STABLE",
                "sha256":"abc","world_version":4671,"stamped_at_unix":1,
                "future_field":true}"#,
        )
        .unwrap();
        assert_eq!(read_sidecar(&path).unwrap().channel, Channel::Stable);
        std::fs::write(&path, "{not json").unwrap();
        assert!(
            read_sidecar(&path).is_none(),
            "corrupt sidecar never panics"
        );
    }

    #[test]
    fn installed_target_falls_back_to_jar_then_history() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        std::fs::create_dir_all(&cfg.server_dir).unwrap();
        assert!(read_installed(&cfg).is_none());
        let jar = test_jar(tmp.path(), "1.21.11", 4671);
        std::fs::copy(&jar, cfg.server_dir.join("server.jar")).unwrap();
        let from_jar = read_installed(&cfg).unwrap();
        assert_eq!(from_jar.mc, "1.21.11");
        assert_eq!(from_jar.build, 0, "build unknown before any install");
        std::fs::write(
            cfg.server_dir.join("version_history.json"),
            r#"{"currentVersion":"1.21.11-132-c5eb079 (MC: 1.21.11)"}"#,
        )
        .unwrap();
        let from_history = read_installed(&cfg).unwrap();
        assert_eq!(from_history.build, 132);
        let sidecar = Sidecar {
            project: "paper".into(),
            mc: "1.21.11".into(),
            build: 133,
            channel: Channel::Stable,
            sha256: "dd".into(),
            world_version: Some(4671),
            stamped_at_unix: 2,
        };
        write_sidecar(&installed_sidecar_path(&cfg), &sidecar).unwrap();
        assert_eq!(read_installed(&cfg).unwrap().build, 133, "sidecar wins");
    }

    #[test]
    fn world_change_matrix() {
        let current = JarVersion {
            mc: "1.21.11".into(),
            world_version: Some(4671),
        };
        let same = JarVersion {
            mc: "26.4".into(),
            world_version: Some(4671),
        };
        let newer = JarVersion {
            mc: "26.4".into(),
            world_version: Some(4700),
        };
        let older = JarVersion {
            mc: "1.21".into(),
            world_version: Some(4600),
        };
        let cur = &current;
        assert_eq!(world_change(Some(cur), &same), WorldChange::Same);
        assert_eq!(world_change(Some(cur), &newer), WorldChange::Upgrade);
        assert_eq!(world_change(Some(cur), &older), WorldChange::Downgrade);
        assert_eq!(world_change(None, &newer), WorldChange::Unknown);
        assert_eq!(
            world_change(
                Some(cur),
                &JarVersion {
                    mc: "x".into(),
                    world_version: None
                }
            ),
            WorldChange::Unknown
        );
    }

    #[test]
    fn version_history_parser_handles_real_and_garbage_values() {
        assert_eq!(
            parse_version_history(r#"{"currentVersion":"1.21.11-132-c5eb079 (MC: 1.21.11)"}"#),
            Some(("1.21.11".into(), 132))
        );
        assert_eq!(
            parse_version_history(r#"{"currentVersion":"26.4-53-abc (MC: 26.4)"}"#),
            Some(("26.4".into(), 53))
        );
        assert_eq!(parse_version_history("not json"), None);
        assert_eq!(parse_version_history(r#"{"currentVersion":"weird"}"#), None);
    }

    // -- Task 3: stage / install / cancel ---------------------------------

    fn target_for(path: &Path, mc: &str, build: u64) -> Target {
        Target {
            project: "paper".into(),
            mc: mc.into(),
            build,
            channel: Channel::Stable,
            sha256: sha256_file(path).unwrap(),
        }
    }

    #[test]
    fn stage_from_file_writes_jar_and_sidecar_and_rejects_a_bad_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let jar = test_jar(tmp.path(), "1.21.11", 4671);
        let target = target_for(&jar, "1.21.11", 133);
        let staged = stage_from_file(&cfg, &target, &jar, false).unwrap();
        assert!(staged.path.ends_with("server.jar"));
        assert!(read_staged(&cfg).is_some());
        assert_eq!(read_staged(&cfg).unwrap().build, 133);

        let bad = Target {
            sha256: "deadbeef".into(),
            ..target_for(&jar, "1.21.11", 134)
        };
        let err = stage_from_file(&cfg, &bad, &jar, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("SHA-256"), "{err}");
    }

    /// A source that fails the test if anything asks the network — the cache
    /// branch must never reach it.
    struct NoNetwork;
    impl BuildSource for NoNetwork {
        async fn versions(&self) -> Result<Vec<VersionGroup>> {
            unreachable!("network hit")
        }
        async fn builds(&self, _mc: &str) -> Result<Vec<Build>> {
            unreachable!("network hit")
        }
    }

    #[tokio::test]
    async fn install_and_stage_serve_from_cache_without_the_network() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        std::fs::create_dir_all(&cfg.server_dir).unwrap();
        let old = test_jar(&tmp.path().join("old"), "1.21.11", 4671);
        std::fs::copy(&old, cfg.server_dir.join("server.jar")).unwrap();

        let new = test_jar(&tmp.path().join("new"), "1.21.11", 4671);
        let target = target_for(&new, "1.21.11", 133);
        crate::cache::store(&cfg, &target, &new).unwrap();

        install_now(&cfg, &NoNetwork, &target, false, &mut |_, _| {})
            .await
            .expect("install must be served from the cache");
        assert_eq!(
            std::fs::read(cfg.server_dir.join("server.jar")).unwrap(),
            std::fs::read(&new).unwrap(),
            "cached jar swapped in"
        );
        assert_eq!(read_installed(&cfg).unwrap().build, 133);

        let newer = test_jar(&tmp.path().join("newer"), "1.21.11", 4671);
        let target2 = target_for(&newer, "1.21.11", 134);
        crate::cache::store(&cfg, &target2, &newer).unwrap();
        let staged = stage(&cfg, &NoNetwork, &target2, false, &mut |_, _| {})
            .await
            .expect("stage must be served from the cache");
        assert_eq!(
            std::fs::read(&staged.path).unwrap(),
            std::fs::read(&newer).unwrap()
        );
    }

    #[test]
    fn install_from_file_backs_up_swaps_and_writes_installed_sidecar() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        std::fs::create_dir_all(&cfg.server_dir).unwrap();
        let old = test_jar(&tmp.path().join("old"), "1.21.11", 4671);
        let old_bytes = std::fs::read(&old).unwrap();
        std::fs::copy(&old, cfg.server_dir.join("server.jar")).unwrap();
        let new = test_jar(&tmp.path().join("new"), "1.21.11", 4671);
        let target = target_for(&new, "1.21.11", 133);

        let out = install_from_file(&cfg, &target, &new, false).unwrap();
        assert_eq!(out.world_change, WorldChange::Same);
        let backup = out.backup.expect("backup");
        assert_eq!(std::fs::read(backup).unwrap(), old_bytes);
        assert_eq!(
            std::fs::read(cfg.server_dir.join("server.jar")).unwrap(),
            std::fs::read(&new).unwrap()
        );
        assert_eq!(read_installed(&cfg).unwrap().build, 133);
        assert!(read_staged(&cfg).is_none());
    }

    #[test]
    fn cross_format_install_without_ack_is_refused_and_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        std::fs::create_dir_all(&cfg.server_dir).unwrap();
        let old = test_jar(tmp.path(), "1.21.11", 4671);
        let old_bytes = std::fs::read(&old).unwrap();
        std::fs::copy(&old, cfg.server_dir.join("server.jar")).unwrap();
        let new = test_jar(tmp.path(), "26.4", 4700);
        let target = target_for(&new, "26.4", 53);

        let err = install_from_file(&cfg, &target, &new, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("world format"), "{err}");
        let stage_err = stage_from_file(&cfg, &target, &new, false)
            .unwrap_err()
            .to_string();
        assert!(stage_err.contains("world format"), "{stage_err}");
        assert_eq!(
            std::fs::read(cfg.server_dir.join("server.jar")).unwrap(),
            old_bytes
        );
        assert!(
            !installed_sidecar_path(&cfg).exists(),
            "no metadata written for a refused install"
        );

        let ok = install_from_file(&cfg, &target, &new, true).unwrap();
        assert_eq!(ok.world_change, WorldChange::Upgrade);
    }

    #[test]
    fn cross_format_stage_without_ack_is_refused_and_stages_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        std::fs::create_dir_all(&cfg.server_dir).unwrap();
        let old = test_jar(&tmp.path().join("old"), "1.21.11", 4671);
        std::fs::copy(&old, cfg.server_dir.join("server.jar")).unwrap();
        let new = test_jar(&tmp.path().join("new"), "26.4", 4700);
        let target = target_for(&new, "26.4", 53);

        let err = stage_from_file(&cfg, &target, &new, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("world format"), "{err}");
        assert!(!cfg.updates_dir.join("server.jar").exists());
        assert!(!staged_sidecar_path(&cfg).exists());

        // With the acknowledgement the same stage succeeds.
        stage_from_file(&cfg, &target, &new, true).unwrap();
        assert!(read_staged(&cfg).is_some());
    }

    #[test]
    fn equal_world_version_across_mc_versions_needs_no_ack() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        std::fs::create_dir_all(&cfg.server_dir).unwrap();
        let old = test_jar(tmp.path(), "1.21.11", 4671);
        std::fs::copy(&old, cfg.server_dir.join("server.jar")).unwrap();
        let new = test_jar(tmp.path(), "26.4", 4671);
        let out = install_from_file(&cfg, &target_for(&new, "26.4", 53), &new, false).unwrap();
        assert_eq!(out.world_change, WorldChange::Same);
    }

    #[test]
    fn cancel_removes_staged_files_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let jar = test_jar(tmp.path(), "1.21.11", 4671);
        stage_from_file(&cfg, &target_for(&jar, "1.21.11", 133), &jar, false).unwrap();
        cancel_staged(&cfg).unwrap();
        assert!(read_staged(&cfg).is_none());
        assert!(!cfg.updates_dir.join("server.jar").exists());
        cancel_staged(&cfg).unwrap();
    }

    #[tokio::test]
    async fn failed_download_leaves_no_temp_file() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = cfg_in(tmp.path());
        let mut progress = |_, _| {};
        let err = download_verified(&cfg, "http://127.0.0.1:1/nope.jar", "aa", &mut progress).await;
        assert!(err.is_err());
        let leftovers: Vec<_> = std::fs::read_dir(&cfg.updates_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }
}
