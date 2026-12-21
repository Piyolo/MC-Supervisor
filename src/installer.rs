//! On-demand headless installers for Quilt, NeoForge, Forge and Modrinth.
//!
//! Nothing is bundled: installer jars and `.mrpack` archives are downloaded
//! only when the user starts an install, run headlessly with the resolved
//! Java runtime inside the server folder, and temporary downloads are removed
//! afterwards. Pure command/URL builders and `.mrpack` parsing live here so
//! they are unit-testable without network or Java.

use crate::config::Config;
use crate::versions::{Build, Target};
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256, Sha512};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallPhase {
    Downloading,
    Extracting,
    Installing,
    Ready,
}

impl InstallPhase {
    pub fn label(self) -> &'static str {
        match self {
            InstallPhase::Downloading => "Downloading",
            InstallPhase::Extracting => "Extracting",
            InstallPhase::Installing => "Installing",
            InstallPhase::Ready => "Ready",
        }
    }
}

pub fn is_installer_engine(engine: &str) -> bool {
    matches!(
        crate::engines::normalize(engine).as_str(),
        "quilt" | "neoforge" | "forge" | "modrinth"
    )
}

/// Short badge shown on Software cards and engine chips.
pub fn badge(engine: &str) -> &'static str {
    match crate::engines::normalize(engine).as_str() {
        "modrinth" => "MODPACK",
        "quilt" | "neoforge" | "forge" => "INSTALLER",
        _ => "DIRECT",
    }
}

// ---------------------------------------------------------------------------
// Command / URL builders
// ---------------------------------------------------------------------------

pub fn quilt_installer_url_latest() -> &'static str {
    "https://meta.quiltmc.org/v3/versions/installer"
}

/// Extract the newest installer jar URL from Quilt's installer metadata.
pub fn parse_quilt_installer(json: &serde_json::Value) -> Result<String> {
    let entries = json
        .as_array()
        .context("Quilt installer metadata is not an array")?;
    let entry = entries
        .first()
        .context("Quilt installer metadata is empty")?;
    if let Some(url) = entry
        .get("url")
        .and_then(|u| u.as_str())
        .filter(|u| !u.is_empty())
    {
        return Ok(url.to_string());
    }
    let version = entry
        .get("version")
        .and_then(|v| v.as_str())
        .context("Quilt installer entry has no version")?;
    Ok(format!(
        "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-installer/{version}/quilt-installer-{version}.jar"
    ))
}

pub fn neoforge_installer_url(raw: &str) -> String {
    format!(
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/{raw}/neoforge-{raw}-installer.jar"
    )
}

pub fn forge_installer_url(raw: &str) -> String {
    format!(
        "https://maven.minecraftforge.net/net/minecraftforge/forge/{raw}/forge-{raw}-installer.jar"
    )
}

/// Forge's Maven coordinate is `<mc>-<forge>` (e.g. `1.20.1-47.2.0`), while
/// `.mrpack` dependencies store just the loader version (`47.2.0`).
pub fn forge_raw(mc: &str, version: &str) -> String {
    let prefix = format!("{mc}-");
    if version.starts_with(&prefix) {
        version.to_string()
    } else {
        format!("{prefix}{version}")
    }
}

pub fn quilt_install_args(installer: &Path, mc: &str, loader: &str) -> Vec<String> {
    vec![
        "-jar".into(),
        installer.to_string_lossy().into_owned(),
        "install".into(),
        "server".into(),
        mc.into(),
        loader.into(),
        "--download-server".into(),
    ]
}

pub fn installer_jar_args(installer: &Path, headless_flag: &str) -> Vec<String> {
    vec![
        "-jar".into(),
        installer.to_string_lossy().into_owned(),
        headless_flag.into(),
    ]
}

pub fn fabric_server_url(mc: &str, loader: &str) -> String {
    format!("https://meta.fabricmc.net/v2/versions/loader/{mc}/{loader}/1.0.1/server/jar")
}

// ---------------------------------------------------------------------------
// .mrpack model / parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MrpackLoader {
    Vanilla,
    Fabric(String),
    Quilt(String),
    Forge(String),
    NeoForge(String),
}

impl MrpackLoader {
    pub fn engine_key(&self) -> &'static str {
        match self {
            MrpackLoader::Vanilla => "vanilla",
            MrpackLoader::Fabric(_) => "fabric",
            MrpackLoader::Quilt(_) => "quilt",
            MrpackLoader::Forge(_) => "forge",
            MrpackLoader::NeoForge(_) => "neoforge",
        }
    }

    pub fn version(&self) -> &str {
        match self {
            MrpackLoader::Vanilla => "",
            MrpackLoader::Fabric(v)
            | MrpackLoader::Quilt(v)
            | MrpackLoader::Forge(v)
            | MrpackLoader::NeoForge(v) => v,
        }
    }

    pub fn label(&self) -> String {
        match self {
            MrpackLoader::Vanilla => "Vanilla".into(),
            MrpackLoader::Fabric(v) => format!("Fabric {v}"),
            MrpackLoader::Quilt(v) => format!("Quilt {v}"),
            MrpackLoader::Forge(v) => format!("Forge {v}"),
            MrpackLoader::NeoForge(v) => format!("NeoForge {v}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerEnv {
    Required,
    Optional,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrpackFile {
    pub path: String,
    pub urls: Vec<String>,
    pub sha512: Option<String>,
    pub sha256: Option<String>,
    pub size: u64,
    pub server: ServerEnv,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MrpackIndex {
    pub name: Option<String>,
    pub version_id: Option<String>,
    pub mc: String,
    pub loader: MrpackLoader,
    pub files: Vec<MrpackFile>,
}

impl MrpackIndex {
    /// Files needed by a server: `required` and `optional`, never
    /// `server: unsupported` (client-only mods).
    pub fn server_files(&self) -> Vec<&MrpackFile> {
        self.files
            .iter()
            .filter(|f| !matches!(f.server, ServerEnv::Unsupported))
            .collect()
    }
}

pub fn parse_mrpack_index(json: &str) -> Result<MrpackIndex> {
    let root: serde_json::Value =
        serde_json::from_str(json).context("modrinth.index.json is not valid JSON")?;
    let deps = root
        .get("dependencies")
        .and_then(|d| d.as_object())
        .context("modrinth.index.json has no dependencies")?;
    let mc = deps
        .get("minecraft")
        .and_then(|v| v.as_str())
        .context("modpack declares no Minecraft version")?
        .to_string();
    let dep = |key: &str| deps.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let loader = if let Some(v) = dep("neoforge") {
        MrpackLoader::NeoForge(v)
    } else if let Some(v) = dep("forge") {
        MrpackLoader::Forge(v)
    } else if let Some(v) = dep("quilt-loader") {
        MrpackLoader::Quilt(v)
    } else if let Some(v) = dep("fabric-loader") {
        MrpackLoader::Fabric(v)
    } else {
        MrpackLoader::Vanilla
    };

    let mut files = Vec::new();
    if let Some(arr) = root.get("files").and_then(|f| f.as_array()) {
        for entry in arr {
            let Some(path) = entry.get("path").and_then(|p| p.as_str()) else {
                continue;
            };
            let urls: Vec<String> = entry
                .get("downloads")
                .and_then(|d| d.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|u| u.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let hash = |key: &str| {
                entry
                    .get("hashes")
                    .and_then(|h| h.get(key))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            let server = match entry
                .get("env")
                .and_then(|e| e.get("server"))
                .and_then(|s| s.as_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("unsupported") => ServerEnv::Unsupported,
                Some("optional") => ServerEnv::Optional,
                _ => ServerEnv::Required,
            };
            files.push(MrpackFile {
                path: path.to_string(),
                urls,
                sha512: hash("sha512"),
                sha256: hash("sha256"),
                size: entry
                    .get("fileSize")
                    .and_then(|s| s.as_u64())
                    .or_else(|| entry.get("size").and_then(|s| s.as_u64()))
                    .unwrap_or(0),
                server,
            });
        }
    }
    Ok(MrpackIndex {
        name: root.get("name").and_then(|n| n.as_str()).map(str::to_string),
        version_id: root
            .get("versionId")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        mc,
        loader,
        files,
    })
}

/// Validate a pack-provided relative path: no absolute paths, drives, or
/// parent traversal. Returns the safe relative path.
pub fn safe_relative_path(raw: &str) -> Result<PathBuf> {
    let normalized = raw.replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.contains(':')
        || normalized.contains('\0')
    {
        bail!("unsafe modpack path '{raw}'");
    }
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            bail!("unsafe modpack path '{raw}' (parent traversal)");
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        bail!("unsafe modpack path '{raw}'");
    }
    // Defense in depth: only normal components may remain.
    for component in out.components() {
        if !matches!(component, Component::Normal(_)) {
            bail!("unsafe modpack path '{raw}'");
        }
    }
    Ok(out)
}

/// Map an archive entry under `overrides/` or `server-overrides/` to a
/// server-relative target. `client-overrides/` (and anything else) is ignored.
pub fn override_target(entry_name: &str) -> Option<Result<PathBuf>> {
    let name = entry_name.replace('\\', "/");
    if let Some(rest) = name.strip_prefix("overrides/") {
        if rest.is_empty() || rest.ends_with('/') {
            return None;
        }
        return Some(safe_relative_path(rest));
    }
    if let Some(rest) = name.strip_prefix("server-overrides/") {
        if rest.is_empty() || rest.ends_with('/') {
            return None;
        }
        return Some(safe_relative_path(rest));
    }
    None
}

fn reqwest_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(900))
        .user_agent("MC-Supervisor (+local)")
        .build()
        .context("failed to build HTTP client")
}

fn phase(cb: &mut (dyn FnMut(InstallPhase, u64, Option<u64>) + Send), p: InstallPhase, a: u64, b: Option<u64>) {
    cb(p, a, b);
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

async fn download_bytes_to_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_sha256: &str,
    expected_sha512: Option<&str>,
    phase_kind: InstallPhase,
    base_done: u64,
    base_total: Option<u64>,
    cb: &mut (dyn FnMut(InstallPhase, u64, Option<u64>) + Send),
) -> Result<u64> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let mut resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("download failed: {url}"))?;
    if !resp.status().is_success() {
        bail!("download failed with status {} for {url}", resp.status());
    }
    let total = resp.content_length();
    let mut file = std::fs::File::create(dest)
        .with_context(|| format!("cannot create {}", dest.display()))?;
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut downloaded = 0u64;
    while let Some(chunk) = resp.chunk().await.context("failed to read download body")? {
        sha256.update(&chunk);
        sha512.update(&chunk);
        file.write_all(&chunk).context("failed to write download")?;
        downloaded += chunk.len() as u64;
        let aggregate_total = match (base_total, total) {
            (Some(b), Some(t)) => Some(b + t),
            _ => base_total.or(total.map(|t| base_done + t)),
        };
        phase(cb, phase_kind, base_done + downloaded, aggregate_total);
    }
    file.flush().context("failed to flush download")?;
    let got256 = hex(&sha256.finalize());
    if !expected_sha256.trim().is_empty() && !got256.eq_ignore_ascii_case(expected_sha256) {
        let _ = std::fs::remove_file(dest);
        bail!("SHA-256 mismatch — expected {expected_sha256}, got {got256}. Download discarded.");
    }
    if let Some(expected) = expected_sha512.filter(|s| !s.trim().is_empty()) {
        let got = hex(&sha512.finalize());
        if !got.eq_ignore_ascii_case(expected) {
            let _ = std::fs::remove_file(dest);
            bail!("SHA-512 mismatch for {url}. Download discarded.");
        }
    }
    Ok(downloaded)
}

async fn fetch_json(client: &reqwest::Client, url: &str) -> Result<serde_json::Value> {
    let resp = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .with_context(|| format!("request failed: {url}"))?;
    if !resp.status().is_success() {
        bail!("request returned {} for {url}", resp.status());
    }
    resp.json().await.context("invalid JSON response")
}

async fn run_headless(
    java: &Path,
    args: &[String],
    cwd: &Path,
    label: &str,
) -> Result<()> {
    std::fs::create_dir_all(cwd).with_context(|| format!("cannot create {}", cwd.display()))?;
    let mut cmd = tokio::process::Command::new(java);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    crate::cmd::hide_console_window(&mut cmd);
    let output = cmd
        .output()
        .await
        .with_context(|| format!("could not start Java for {label}: {}", java.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let combined = format!("{stdout}\n{stderr}");
        let tail: String = combined
            .lines()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        bail!(
            "{label} failed ({}): {}",
            output.status,
            if tail.trim().is_empty() {
                "no output".to_string()
            } else {
                tail
            }
        );
    }
    Ok(())
}

fn tmp_path(cfg: &Config, name: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(&cfg.updates_dir)
        .with_context(|| format!("cannot create {}", cfg.updates_dir.display()))?;
    Ok(cfg.updates_dir.join(name))
}

pub struct InstallOutcome {
    pub sha256: String,
}

/// Dispatch a headless install for one of the installer engines.
pub async fn install_build(
    cfg: &Config,
    target: &Target,
    build: &Build,
    java: &Path,
    cb: &mut (dyn FnMut(InstallPhase, u64, Option<u64>) + Send),
) -> Result<InstallOutcome> {
    let client = reqwest_client()?;
    match crate::engines::normalize(&target.project).as_str() {
        "quilt" => {
            install_quilt(cfg, &client, &target.mc, &build.version, java, cb).await?;
            Ok(InstallOutcome { sha256: String::new() })
        }
        "neoforge" => {
            install_neoforge(cfg, &client, &build.version, java, cb).await?;
            Ok(InstallOutcome { sha256: String::new() })
        }
        "forge" => {
            install_forge(cfg, &client, &build.version, java, cb).await?;
            Ok(InstallOutcome { sha256: String::new() })
        }
        "modrinth" => install_modrinth(cfg, &client, target, build, java, cb).await,
        other => bail!("{other} is not an installer-based engine"),
    }
}

async fn install_quilt(
    cfg: &Config,
    client: &reqwest::Client,
    mc: &str,
    loader: &str,
    java: &Path,
    cb: &mut (dyn FnMut(InstallPhase, u64, Option<u64>) + Send),
) -> Result<()> {
    if loader.trim().is_empty() {
        bail!("this Quilt build has no loader version");
    }
    phase(cb, InstallPhase::Downloading, 0, None);
    let meta = fetch_json(client, quilt_installer_url_latest()).await?;
    let url = parse_quilt_installer(&meta)?;
    let tmp = tmp_path(cfg, ".tmp-quilt-installer.jar")?;
    let outcome = async {
        download_bytes_to_file(
            client,
            &url,
            &tmp,
            "",
            None,
            InstallPhase::Downloading,
            0,
            None,
            cb,
        )
        .await?;
        phase(cb, InstallPhase::Installing, 0, None);
        let args = quilt_install_args(&tmp, mc, loader);
        run_headless(java, &args, &cfg.server_dir, "Quilt server installer").await?;
        ensure_quilt_launch(&cfg.server_dir)
    }
    .await;
    let _ = std::fs::remove_file(&tmp);
    outcome
}

fn ensure_quilt_launch(server_dir: &Path) -> Result<()> {
    if server_dir.join("quilt-server-launch.jar").is_file()
        || server_dir.join("server.jar").is_file()
    {
        return Ok(());
    }
    bail!("Quilt installer finished but produced no server launcher in {}", server_dir.display())
}

async fn install_neoforge(
    cfg: &Config,
    client: &reqwest::Client,
    raw: &str,
    java: &Path,
    cb: &mut (dyn FnMut(InstallPhase, u64, Option<u64>) + Send),
) -> Result<()> {
    if raw.trim().is_empty() {
        bail!("this NeoForge build has no installer version");
    }
    let url = neoforge_installer_url(raw);
    let tmp = tmp_path(cfg, &format!(".tmp-neoforge-{raw}-installer.jar"))?;
    let outcome = async {
        phase(cb, InstallPhase::Downloading, 0, None);
        download_bytes_to_file(client, &url, &tmp, "", None, InstallPhase::Downloading, 0, None, cb)
            .await?;
        phase(cb, InstallPhase::Installing, 0, None);
        let args = installer_jar_args(&tmp, "--installServer");
        run_headless(java, &args, &cfg.server_dir, "NeoForge server installer").await?;
        ensure_script_launch(&cfg.server_dir)
    }
    .await;
    let _ = std::fs::remove_file(&tmp);
    outcome
}

async fn install_forge(
    cfg: &Config,
    client: &reqwest::Client,
    raw: &str,
    java: &Path,
    cb: &mut (dyn FnMut(InstallPhase, u64, Option<u64>) + Send),
) -> Result<()> {
    if raw.trim().is_empty() {
        bail!("this Forge build has no installer version");
    }
    let url = forge_installer_url(raw);
    let tmp = tmp_path(cfg, &format!(".tmp-forge-{raw}-installer.jar"))?;
    let outcome = async {
        phase(cb, InstallPhase::Downloading, 0, None);
        download_bytes_to_file(client, &url, &tmp, "", None, InstallPhase::Downloading, 0, None, cb)
            .await?;
        phase(cb, InstallPhase::Installing, 0, None);
        let args = installer_jar_args(&tmp, "--installServer");
        run_headless(java, &args, &cfg.server_dir, "Forge server installer").await?;
        ensure_script_launch(&cfg.server_dir)
    }
    .await;
    let _ = std::fs::remove_file(&tmp);
    outcome
}

fn ensure_script_launch(server_dir: &Path) -> Result<()> {
    if server_dir.join("run.bat").is_file()
        || server_dir.join("run.sh").is_file()
        || server_dir.join("user_jvm_args.txt").is_file()
        || has_args_file(server_dir)
        || find_forge_server_jar(server_dir).is_some()
    {
        return Ok(());
    }
    bail!("installer finished but produced no run script or launch args in {}", server_dir.display())
}

/// How a server folder launches: a jar via `-jar`, or generated Forge/
/// NeoForge launch args via `@<args-file>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchTarget {
    Jar(PathBuf),
    Args(PathBuf),
}

fn args_relative(server_dir: &Path, args: &Path) -> PathBuf {
    args.strip_prefix(server_dir).unwrap_or(args).to_path_buf()
}

/// Resolve the launch artifact for a configured engine and server folder.
/// Installer engines prefer their generated launchers (Quilt launcher,
/// Forge/NeoForge args file) while direct engines launch the configured jar.
pub fn launch_target_for(server_dir: &Path, jar_name: &str, engine: &str) -> Option<LaunchTarget> {
    let engine = crate::engines::normalize(engine);
    let configured = server_dir.join(jar_name);
    let configured_is_jar = jar_name.to_ascii_lowercase().ends_with(".jar") && configured.is_file();
    match engine.as_str() {
        "quilt" => {
            if server_dir.join("quilt-server-launch.jar").is_file() {
                return Some(LaunchTarget::Jar(PathBuf::from("quilt-server-launch.jar")));
            }
            if configured_is_jar {
                return Some(LaunchTarget::Jar(PathBuf::from(jar_name)));
            }
            if let Some(args) = args_file_path(server_dir) {
                return Some(LaunchTarget::Args(args_relative(server_dir, &args)));
            }
            find_forge_server_jar(server_dir)
                .map(|p| LaunchTarget::Jar(p.strip_prefix(server_dir).unwrap_or(&p).to_path_buf()))
        }
        "forge" | "neoforge" => {
            if let Some(args) = args_file_path(server_dir) {
                return Some(LaunchTarget::Args(args_relative(server_dir, &args)));
            }
            if let Some(jar) = find_forge_server_jar(server_dir) {
                return Some(LaunchTarget::Jar(
                    jar.strip_prefix(server_dir).unwrap_or(&jar).to_path_buf(),
                ));
            }
            if configured_is_jar {
                return Some(LaunchTarget::Jar(PathBuf::from(jar_name)));
            }
            None
        }
        "modrinth" => {
            if let Some(args) = args_file_path(server_dir) {
                return Some(LaunchTarget::Args(args_relative(server_dir, &args)));
            }
            if let Some(jar) = find_forge_server_jar(server_dir) {
                return Some(LaunchTarget::Jar(
                    jar.strip_prefix(server_dir).unwrap_or(&jar).to_path_buf(),
                ));
            }
            if server_dir.join("quilt-server-launch.jar").is_file() {
                return Some(LaunchTarget::Jar(PathBuf::from("quilt-server-launch.jar")));
            }
            if configured_is_jar {
                return Some(LaunchTarget::Jar(PathBuf::from(jar_name)));
            }
            None
        }
        _ => configured_is_jar.then(|| LaunchTarget::Jar(PathBuf::from(jar_name))),
    }
}

/// Engine-agnostic resolution (used by validation/config when no engine is
/// at hand): any generated loader launcher wins over the configured jar.
pub fn launch_target(server_dir: &Path, jar_name: &str) -> Option<LaunchTarget> {
    if let Some(args) = args_file_path(server_dir) {
        return Some(LaunchTarget::Args(args_relative(server_dir, &args)));
    }
    if server_dir.join("quilt-server-launch.jar").is_file() {
        return Some(LaunchTarget::Jar(PathBuf::from("quilt-server-launch.jar")));
    }
    let configured = server_dir.join(jar_name);
    if jar_name.to_ascii_lowercase().ends_with(".jar") && configured.is_file() {
        return Some(LaunchTarget::Jar(PathBuf::from(jar_name)));
    }
    find_forge_server_jar(server_dir)
        .map(|p| LaunchTarget::Jar(p.strip_prefix(server_dir).unwrap_or(&p).to_path_buf()))
}

/// Marker persisted as `jar_name` when a Forge/NeoForge install produced no
/// top-level jar (modern versions launch from `run.bat` + args files). The
/// marker is only a name for settings/validation; launch resolution still
/// uses the generated args file.
pub fn launch_marker(server_dir: &Path) -> Option<String> {
    for marker in ["run.bat", "run.sh", "user_jvm_args.txt"] {
        if server_dir.join(marker).is_file() {
            return Some(marker.to_string());
        }
    }
    args_file_path(server_dir)
        .map(|p| p.strip_prefix(server_dir).unwrap_or(&p).to_string_lossy().replace('\\', "/"))
}

/// Keep `user_jvm_args.txt` intact for custom JVM flags while syncing the
/// chosen heap. Only rewrites when a heap was chosen and the file exists;
/// every non-heap line (comments included) is preserved verbatim.
pub fn sync_user_jvm_args(server_dir: &Path, ram_mb: u64) -> Result<()> {
    let path = server_dir.join("user_jvm_args.txt");
    if !path.is_file() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let mut lines: Vec<String> = text
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !(trimmed.starts_with("-Xms") || trimmed.starts_with("-Xmx"))
        })
        .map(str::to_string)
        .collect();
    lines.push(format!("-Xms{ram_mb}M"));
    lines.push(format!("-Xmx{ram_mb}M"));
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(&path, out)
        .with_context(|| format!("cannot write {}", path.display()))
}

pub fn has_args_file(server_dir: &Path) -> bool {
    args_file_path(server_dir).is_some()
}

/// Locate the generated Forge/NeoForge `win_args.txt` (Windows) or
/// `unix_args.txt` (other platforms), preferring the platform's own file.
pub fn args_file_path(server_dir: &Path) -> Option<PathBuf> {
    let preferred = if cfg!(windows) { "win_args.txt" } else { "unix_args.txt" };
    let fallback = if cfg!(windows) { "unix_args.txt" } else { "win_args.txt" };
    let mut found: Option<PathBuf> = None;
    let libs = server_dir.join("libraries");
    collect_args_files(&libs, preferred, fallback, &mut found, 0);
    found
}

fn collect_args_files(
    dir: &Path,
    preferred: &str,
    fallback: &str,
    best: &mut Option<PathBuf>,
    depth: u32,
) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_args_files(&path, preferred, fallback, best, depth + 1);
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name == preferred {
                // Keep the lexicographically/newest-looking last match.
                *best = Some(path);
            } else if name == fallback && best.is_none() {
                *best = Some(path);
            }
        }
    }
}

pub fn find_forge_server_jar(server_dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(server_dir).ok()?;
    let mut jars: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| (n.starts_with("forge-") || n.starts_with("neoforge-"))
                        && n.ends_with("-server.jar"))
        })
        .collect();
    jars.sort();
    jars.pop()
}

async fn install_modrinth(
    cfg: &Config,
    client: &reqwest::Client,
    _target: &Target,
    build: &Build,
    java: &Path,
    cb: &mut (dyn FnMut(InstallPhase, u64, Option<u64>) + Send),
) -> Result<InstallOutcome> {
    let (url, sha) = if !build.url.trim().is_empty() {
        (build.url.clone(), build.sha256.clone())
    } else {
        let source = crate::engines::EngineSource::new("modrinth")?;
        source.modrinth_version_file(&build.version).await?
    };
    let tmp = tmp_path(cfg, &format!(".tmp-modrinth-{}.mrpack", build.id))?;
    let outcome = async {
        phase(cb, InstallPhase::Downloading, 0, None);
        download_bytes_to_file(
            client,
            &url,
            &tmp,
            &sha,
            None,
            InstallPhase::Downloading,
            0,
            None,
            cb,
        )
        .await?;
        let pack_sha = crate::versions::sha256_file(&tmp)?;
        let index = read_mrpack_index(&tmp)?;
        phase(cb, InstallPhase::Extracting, 0, None);

        // Mod files first: server-supported files only.
        let files = index.server_files();
        let total: Option<u64> = if files.iter().all(|f| f.size > 0) {
            Some(files.iter().map(|f| f.size).sum())
        } else {
            None
        };
        let mut done = 0u64;
        for file in &files {
            let rel = safe_relative_path(&file.path)?;
            let dest = cfg.server_dir.join(rel);
            let tmp_file = tmp_path(cfg, &format!(".tmp-modrinth-file-{}", build.id))?;
            let mut last_err = None;
            let mut fetched = false;
            for file_url in &file.urls {
                match download_bytes_to_file(
                    client,
                    file_url,
                    &tmp_file,
                    file.sha256.as_deref().unwrap_or(""),
                    file.sha512.as_deref(),
                    InstallPhase::Downloading,
                    done,
                    total,
                    cb,
                )
                .await
                {
                    Ok(bytes) => {
                        done += bytes;
                        if let Some(parent) = dest.parent() {
                            std::fs::create_dir_all(parent).with_context(|| {
                                format!("cannot create {}", parent.display())
                            })?;
                        }
                        if dest.exists() {
                            let _ = std::fs::remove_file(&dest);
                        }
                        std::fs::rename(&tmp_file, &dest)
                            .or_else(|_| std::fs::copy(&tmp_file, &dest).map(|_| ()))
                            .with_context(|| format!("cannot place {}", dest.display()))?;
                        let _ = std::fs::remove_file(&tmp_file);
                        fetched = true;
                        break;
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            let _ = std::fs::remove_file(&tmp_file);
            if !fetched {
                return Err(last_err.unwrap_or_else(|| {
                    anyhow::anyhow!("no download URL for modpack file {}", file.path)
                }));
            }
        }

        // Overrides: overrides/ first, then server-overrides/ (overwrites);
        // client-overrides/ is never applied.
        phase(cb, InstallPhase::Extracting, done, total);
        apply_overrides(&tmp, &cfg.server_dir)?;

        // Install the pack's matching loader automatically.
        phase(cb, InstallPhase::Installing, done, total);
        match &index.loader {
            MrpackLoader::Fabric(loader) => {
                let tmp_jar = tmp_path(cfg, &format!(".tmp-fabric-{}.jar", build.id))?;
                let dest = cfg.server_dir.join(&cfg.jar_name);
                let result = download_bytes_to_file(
                    client,
                    &fabric_server_url(&index.mc, loader),
                    &tmp_jar,
                    "",
                    None,
                    InstallPhase::Downloading,
                    done,
                    total,
                    cb,
                )
                .await;
                match result {
                    Ok(_) => {
                        std::fs::create_dir_all(&cfg.server_dir)?;
                        if dest.exists() {
                            let _ = std::fs::remove_file(&dest);
                        }
                        std::fs::rename(&tmp_jar, &dest)
                            .or_else(|_| std::fs::copy(&tmp_jar, &dest).map(|_| ()))
                            .with_context(|| format!("cannot install {}", dest.display()))?;
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp_jar);
                        return Err(e);
                    }
                }
                let _ = std::fs::remove_file(&tmp_jar);
            }
            MrpackLoader::Quilt(loader) => {
                install_quilt(cfg, client, &index.mc, loader, java, cb).await?;
            }
            MrpackLoader::Forge(version) => {
                let raw = forge_raw(&index.mc, version);
                install_forge(cfg, client, &raw, java, cb).await?;
            }
            MrpackLoader::NeoForge(version) => {
                install_neoforge(cfg, client, version, java, cb).await?;
            }
            MrpackLoader::Vanilla => {
                install_vanilla(cfg, client, &index.mc, cb).await?;
            }
        }
        Ok(InstallOutcome { sha256: pack_sha })
    }
    .await;
    let _ = std::fs::remove_file(&tmp);
    outcome
}

fn read_mrpack_index(path: &Path) -> Result<MrpackIndex> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("modpack is not a valid .mrpack zip")?;
    let mut entry = archive
        .by_name("modrinth.index.json")
        .context("modpack is missing modrinth.index.json")?;
    let mut text = String::new();
    entry
        .read_to_string(&mut text)
        .context("cannot read modrinth.index.json")?;
    parse_mrpack_index(&text)
}

/// Copy `overrides/` then `server-overrides/` out of the pack. Client-only
/// overrides and unsafe paths are skipped.
pub fn apply_overrides(pack: &Path, server_dir: &Path) -> Result<usize> {
    let file = std::fs::File::open(pack)
        .with_context(|| format!("cannot open {}", pack.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("invalid modpack archive")?;
    let mut names: Vec<String> = (0..archive.len())
        .filter_map(|i| archive.by_index(i).ok().and_then(|e| e.name().ok().map(|n| n.into_owned())))
        .collect();
    // Deterministic: all `overrides/` entries before `server-overrides/`,
    // so server overrides win on collisions.
    names.sort_by_key(|n| {
        let rank = if n.replace('\\', "/").starts_with("overrides/") {
            0
        } else {
            1
        };
        (rank, n.clone())
    });
    let mut written = 0usize;
    for name in names {
        let Some(target) = override_target(&name) else {
            continue;
        };
        let rel = target?;
        let mut entry = archive
            .by_name(&name)
            .with_context(|| format!("cannot read {name}"))?;
        if entry.is_dir() {
            continue;
        }
        let dest = server_dir.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        std::fs::write(&dest, bytes)
            .with_context(|| format!("cannot write {}", dest.display()))?;
        written += 1;
    }
    Ok(written)
}

pub async fn mojang_server_url(client: &reqwest::Client, mc: &str) -> Result<String> {
    let manifest = fetch_json(
        client,
        "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
    )
    .await?;
    let meta_url = manifest
        .get("versions")
        .and_then(|v| v.as_array())
        .and_then(|a| {
            a.iter()
                .find(|v| v.get("id").and_then(|i| i.as_str()) == Some(mc))
        })
        .and_then(|v| v.get("url"))
        .and_then(|u| u.as_str())
        .context("Minecraft version not found in Mojang manifest")?;
    let meta = fetch_json(client, meta_url).await?;
    meta.get("downloads")
        .and_then(|d| d.get("server"))
        .and_then(|s| s.get("url"))
        .and_then(|u| u.as_str())
        .map(str::to_string)
        .context("this Minecraft version has no server download")
}

async fn install_vanilla(
    cfg: &Config,
    client: &reqwest::Client,
    mc: &str,
    cb: &mut (dyn FnMut(InstallPhase, u64, Option<u64>) + Send),
) -> Result<()> {
    let url = mojang_server_url(client, mc).await?;
    let tmp = tmp_path(cfg, ".tmp-vanilla-server.jar")?;
    let result = download_bytes_to_file(
        client,
        &url,
        &tmp,
        "",
        None,
        InstallPhase::Downloading,
        0,
        None,
        cb,
    )
    .await;
    match result {
        Ok(_) => {
            let dest = cfg.server_dir.join(&cfg.jar_name);
            if dest.exists() {
                let _ = std::fs::remove_file(&dest);
            }
            std::fs::rename(&tmp, &dest)
                .or_else(|_| std::fs::copy(&tmp, &dest).map(|_| ()))
                .with_context(|| format!("cannot install {}", dest.display()))?;
            let _ = std::fs::remove_file(&tmp);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_split_direct_installer_and_modpack() {
        assert_eq!(badge("paper"), "DIRECT");
        assert_eq!(badge("vanilla"), "DIRECT");
        assert_eq!(badge("quilt"), "INSTALLER");
        assert_eq!(badge("neoforge"), "INSTALLER");
        assert_eq!(badge("forge"), "INSTALLER");
        assert_eq!(badge("modrinth"), "MODPACK");
        for key in ["quilt", "neoforge", "forge", "modrinth"] {
            assert!(is_installer_engine(key), "{key} is installer-based");
            assert!(crate::engines::info(key).installable, "{key} must be unlocked");
        }
        assert!(!is_installer_engine("paper"));
    }

    #[test]
    fn installer_urls_and_commands_match_upstream_layout() {
        assert_eq!(
            neoforge_installer_url("21.1.219"),
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.219/neoforge-21.1.219-installer.jar"
        );
        assert_eq!(
            forge_installer_url("1.20.1-47.2.0"),
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar"
        );
        assert_eq!(forge_raw("1.20.1", "47.2.0"), "1.20.1-47.2.0");
        assert_eq!(forge_raw("1.21", "1.21-51.0.33"), "1.21-51.0.33");

        let args = quilt_install_args(Path::new("/tmp/q.jar"), "1.21.4", "0.27.1");
        assert_eq!(
            args,
            vec![
                "-jar", "/tmp/q.jar", "install", "server", "1.21.4", "0.27.1",
                "--download-server"
            ]
        );
        let args = installer_jar_args(Path::new("i.jar"), "--installServer");
        assert_eq!(args, vec!["-jar", "i.jar", "--installServer"]);
    }

    #[test]
    fn quilt_installer_metadata_resolves_url() {
        let json: serde_json::Value = serde_json::from_str(
            r#"[{"version":"0.11.2","url":"https://meta.example/quilt-installer.jar"}]"#,
        )
        .unwrap();
        assert_eq!(
            parse_quilt_installer(&json).unwrap(),
            "https://meta.example/quilt-installer.jar"
        );
        let fallback: serde_json::Value =
            serde_json::from_str(r#"[{"version":"0.11.2"}]"#).unwrap();
        assert!(parse_quilt_installer(&fallback)
            .unwrap()
            .ends_with("quilt-installer-0.11.2.jar"));
        assert!(parse_quilt_installer(&serde_json::json!([])).is_err());
    }

    #[test]
    fn mrpack_index_parses_dependencies_files_and_server_filter() {
        let json = r#"{
            "formatVersion": 1,
            "game": "minecraft",
            "versionId": "2.1.0",
            "name": "Test Pack",
            "dependencies": {"minecraft": "1.21.1", "neoforge": "21.1.219"},
            "files": [
                {"path": "mods/required.jar", "hashes": {"sha512": "aa"},
                 "downloads": ["https://cdn.example/a.jar"], "fileSize": 10,
                 "env": {"client": "required", "server": "required"}},
                {"path": "mods/optional.jar", "hashes": {}, "downloads": ["https://cdn.example/b.jar"],
                 "fileSize": 20, "env": {"client": "required", "server": "optional"}},
                {"path": "mods/client-only.jar", "hashes": {}, "downloads": ["https://cdn.example/c.jar"],
                 "fileSize": 30, "env": {"client": "required", "server": "unsupported"}},
                {"path": "config/plain.txt", "hashes": {}, "downloads": ["https://cdn.example/d"],
                 "fileSize": 5}
            ]
        }"#;
        let index = parse_mrpack_index(json).unwrap();
        assert_eq!(index.mc, "1.21.1");
        assert_eq!(index.loader, MrpackLoader::NeoForge("21.1.219".into()));
        assert_eq!(index.name.as_deref(), Some("Test Pack"));
        assert_eq!(index.files.len(), 4);
        let server: Vec<&str> = index
            .server_files()
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(
            server,
            vec!["mods/required.jar", "mods/optional.jar", "config/plain.txt"]
        );
        assert_eq!(index.files[0].sha512.as_deref(), Some("aa"));
        assert_eq!(index.files[1].server, ServerEnv::Optional);
        assert_eq!(index.files[2].server, ServerEnv::Unsupported);
    }

    #[test]
    fn mrpack_index_detects_each_loader_kind() {
        for (dep, label) in [
            (r#"{"minecraft":"1.21.4","fabric-loader":"0.16.9"}"#, "Fabric 0.16.9"),
            (r#"{"minecraft":"1.21.4","quilt-loader":"0.27.1"}"#, "Quilt 0.27.1"),
            (r#"{"minecraft":"1.20.1","forge":"47.2.0"}"#, "Forge 47.2.0"),
            (r#"{"minecraft":"1.21.1","neoforge":"21.1.219"}"#, "NeoForge 21.1.219"),
            (r#"{"minecraft":"1.21.4"}"#, "Vanilla"),
        ] {
            let json = format!(r#"{{"dependencies":{dep},"files":[]}}"#);
            let index = parse_mrpack_index(&json).unwrap();
            assert_eq!(index.loader.label(), label);
        }
        assert!(parse_mrpack_index(r#"{"dependencies":{},"files":[]}"#).is_err());
    }

    #[test]
    fn path_validation_rejects_traversal_and_absolute_paths() {
        assert_eq!(
            safe_relative_path("mods/a.jar").unwrap(),
            PathBuf::from("mods").join("a.jar")
        );
        assert_eq!(
            safe_relative_path("config\\nested\\x.toml").unwrap(),
            PathBuf::from("config").join("nested").join("x.toml")
        );
        for bad in [
            "../evil.jar",
            "mods/../../evil.jar",
            "/etc/passwd",
            "C:/Windows/evil",
            "..\\evil",
            "",
        ] {
            assert!(safe_relative_path(bad).is_err(), "{bad} must be rejected");
        }
    }

    #[test]
    fn override_targets_apply_overrides_then_server_overrides_only() {
        assert_eq!(
            override_target("overrides/config/a.toml").unwrap().unwrap(),
            PathBuf::from("config").join("a.toml")
        );
        assert_eq!(
            override_target("server-overrides/config/a.toml")
                .unwrap()
                .unwrap(),
            PathBuf::from("config").join("a.toml")
        );
        assert!(override_target("client-overrides/options.txt").is_none());
        assert!(override_target("modrinth.index.json").is_none());
        assert!(override_target("overrides/").is_none());
        assert!(override_target("overrides/../evil").unwrap().is_err());
    }

    #[test]
    fn apply_overrides_writes_server_files_and_ignores_client_ones() {
        use std::io::Write as _;
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("pack.mrpack");
        let file = std::fs::File::create(&pack).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("modrinth.index.json", opts).unwrap();
        zip.write_all(b"{}").unwrap();
        zip.start_file("overrides/config/shared.txt", opts).unwrap();
        zip.write_all(b"from-overrides").unwrap();
        zip.start_file("server-overrides/config/shared.txt", opts).unwrap();
        zip.write_all(b"from-server-overrides").unwrap();
        zip.start_file("overrides/server.properties", opts).unwrap();
        zip.write_all(b"motd=pack\n").unwrap();
        zip.start_file("client-overrides/options.txt", opts).unwrap();
        zip.write_all(b"client").unwrap();
        zip.finish().unwrap();

        let server_dir = tmp.path().join("server");
        std::fs::create_dir_all(&server_dir).unwrap();
        let written = apply_overrides(&pack, &server_dir).unwrap();
        assert_eq!(written, 3, "client overrides and index are skipped");
        assert_eq!(
            std::fs::read_to_string(server_dir.join("config/shared.txt")).unwrap(),
            "from-server-overrides",
            "server-overrides wins over overrides"
        );
        assert_eq!(
            std::fs::read_to_string(server_dir.join("server.properties")).unwrap(),
            "motd=pack\n"
        );
        assert!(!server_dir.join("options.txt").exists());
        assert!(!server_dir.join("client-overrides").exists());
        assert!(!server_dir.join("modrinth.index.json").exists());
    }

    #[test]
    fn args_file_and_forge_jar_resolution_finds_generated_launchers() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(args_file_path(dir).is_none());
        let nested = dir
            .join("libraries")
            .join("net")
            .join("neoforged")
            .join("neoforge")
            .join("21.1.219");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("win_args.txt"), "@libraries/...").unwrap();
        std::fs::write(nested.join("unix_args.txt"), "@libraries/...").unwrap();
        let found = args_file_path(dir).expect("args file located");
        assert!(found.ends_with("win_args.txt") || found.ends_with("unix_args.txt"));
        assert!(ensure_script_launch(dir).is_ok());

        let tmp2 = tempfile::tempdir().unwrap();
        assert!(ensure_script_launch(tmp2.path()).is_err());
        std::fs::write(tmp2.path().join("forge-1.20.1-47.2.0-server.jar"), b"x").unwrap();
        assert!(find_forge_server_jar(tmp2.path()).is_some());
        assert!(ensure_script_launch(tmp2.path()).is_ok());
    }

    #[test]
    fn launch_target_prefers_generated_loader_launchers_per_engine() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(launch_target_for(dir, "server.jar", "paper").is_none());
        std::fs::write(dir.join("server.jar"), b"x").unwrap();
        assert_eq!(
            launch_target_for(dir, "server.jar", "paper"),
            Some(LaunchTarget::Jar(PathBuf::from("server.jar")))
        );
        std::fs::write(dir.join("quilt-server-launch.jar"), b"x").unwrap();
        assert_eq!(
            launch_target_for(dir, "server.jar", "quilt"),
            Some(LaunchTarget::Jar(PathBuf::from("quilt-server-launch.jar")))
        );
        let nested = dir.join("libraries").join("net").join("neoforged");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("win_args.txt"), "@libraries/x").unwrap();
        std::fs::write(nested.join("unix_args.txt"), "@libraries/x").unwrap();
        let args = launch_target_for(dir, "server.jar", "neoforge");
        assert!(matches!(args, Some(LaunchTarget::Args(_))), "args file wins: {args:?}");
        let args = launch_target_for(dir, "server.jar", "forge");
        assert!(matches!(args, Some(LaunchTarget::Args(_))));
        let args = launch_target_for(dir, "server.jar", "modrinth");
        assert!(matches!(args, Some(LaunchTarget::Args(_))));
        // A generated marker name is never launched as a jar.
        assert!(launch_target_for(dir, "run.bat", "paper").is_none());
        assert!(launch_marker(dir).is_some(), "script-only launch keeps a marker");
    }

    #[test]
    fn sync_user_jvm_args_preserves_custom_flags_and_replaces_heap() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(sync_user_jvm_args(dir, 4096).is_ok(), "missing file is a no-op");
        std::fs::write(
            dir.join("user_jvm_args.txt"),
            "# custom flags
-XX:+UseG1GC
-Xms1G
-Xmx2G
-Dfile.encoding=UTF-8
",
        )
        .unwrap();
        sync_user_jvm_args(dir, 4096).unwrap();
        let text = std::fs::read_to_string(dir.join("user_jvm_args.txt")).unwrap();
        assert!(text.contains("# custom flags"));
        assert!(text.contains("-XX:+UseG1GC"));
        assert!(text.contains("-Dfile.encoding=UTF-8"));
        assert!(text.contains("-Xmx4096M"));
        assert!(text.contains("-Xms4096M"));
        assert!(!text.contains("-Xmx2G"));
        assert!(!text.contains("-Xms1G"));
    }
}
