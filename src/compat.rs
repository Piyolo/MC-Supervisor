//! Content compatibility inspection for plugins, mods, resource packs and
//! data packs. Reads the metadata bundled inside each archive and compares
//! its loader and Minecraft version requirements with the active server.

use crate::engines;
use crate::plugins::ContentKind;

use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const MAX_META_BYTES: u64 = 2 * 1024 * 1024;

/// Compatibility verdict shown on a content row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatStatus {
    /// Matches the active software and Minecraft version.
    Compatible,
    /// Does not match; the string explains the requirement.
    Unsupported(String),
    /// Metadata is missing or could not be read.
    Unknown(String),
}

impl CompatStatus {
    pub fn label(&self) -> &'static str {
        match self {
            CompatStatus::Compatible => "Compatible",
            CompatStatus::Unsupported(_) => "Unsupported",
            CompatStatus::Unknown(_) => "Unknown",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            CompatStatus::Compatible => None,
            CompatStatus::Unsupported(reason) | CompatStatus::Unknown(reason) => Some(reason),
        }
    }
}

/// One compatibility axis (software loader or Minecraft version).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatCheck {
    /// Matches the active server; the string is the positive detail.
    Compatible(String),
    /// Conflicts with the active server; the string explains the mismatch.
    NotCompatible(String),
    /// Metadata did not declare this axis or could not be read.
    Unknown(String),
}

impl CompatCheck {
    pub fn detail(&self) -> &str {
        match self {
            CompatCheck::Compatible(detail)
            | CompatCheck::NotCompatible(detail)
            | CompatCheck::Unknown(detail) => detail,
        }
    }
}

/// Result of inspecting one archive against the active engine/version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatInfo {
    /// Overall badge, derived from `software` and `version`.
    pub status: CompatStatus,
    /// Software check: does the archive run on the active server engine?
    pub software: CompatCheck,
    /// Version check: does the archive target the active Minecraft version?
    pub version: CompatCheck,
    /// Real error/reason when metadata is missing or unreadable.
    pub error: Option<String>,
    /// Loader/software family declared by the file, when known.
    pub loader: Option<String>,
    /// Minecraft version or range declared by the file, when known.
    pub built_for: Option<String>,
}

/// Combine the two explicit checks into the overall status: any
/// `NotCompatible` axis marks the item `Unsupported`; both compatible is
/// `Compatible`; anything else is `Unknown`.
fn finalize(
    software: CompatCheck,
    version: CompatCheck,
    error: Option<String>,
    loader: Option<String>,
    built_for: Option<String>,
) -> CompatInfo {
    let mut mismatches: Vec<&str> = Vec::new();
    if let CompatCheck::NotCompatible(detail) = &software {
        mismatches.push(detail);
    }
    if let CompatCheck::NotCompatible(detail) = &version {
        mismatches.push(detail);
    }
    let status = if !mismatches.is_empty() {
        CompatStatus::Unsupported(mismatches.join(" • "))
    } else if matches!(software, CompatCheck::Compatible(_))
        && matches!(version, CompatCheck::Compatible(_))
    {
        CompatStatus::Compatible
    } else {
        CompatStatus::Unknown(error.clone().unwrap_or_else(|| "Unknown".to_string()))
    };
    CompatInfo {
        status,
        software,
        version,
        error,
        loader,
        built_for,
    }
}

fn unknown_info(error: String) -> CompatInfo {
    finalize(
        CompatCheck::Unknown("Unknown".into()),
        CompatCheck::Unknown("Unknown".into()),
        Some(error),
        None,
        None,
    )
}

fn software_check(loader: &str, engine: &str) -> CompatCheck {
    if engine_supports(loader, engine) {
        CompatCheck::Compatible(format!("{loader} (matches server)"))
    } else {
        CompatCheck::NotCompatible(format!(
            "Requires {loader} — server is {}",
            server_software_label(engine)
        ))
    }
}

fn server_software_label(engine: &str) -> String {
    let active = engines::normalize(engine);
    if active.is_empty() {
        return "unknown".to_string();
    }
    let label = engines::label(&active);
    if label.is_empty() {
        active
    } else {
        label.to_string()
    }
}

/// Mark an archive that is readable but sits in the wrong content folder.
fn mark_wrong_folder(mut info: CompatInfo, note: &str) -> CompatInfo {
    if !matches!(info.status, CompatStatus::Unsupported(_)) {
        info.status = CompatStatus::Unsupported(note.to_string());
    }
    info.error = Some(note.to_string());
    info
}

/// Metadata entries and pack-layout flags read from one archive.
struct Archive {
    found: HashMap<&'static str, Vec<u8>>,
    entry_error: Option<String>,
    has_assets: bool,
    has_data: bool,
}

fn read_archive(path: &Path) -> Result<Archive, String> {
    let file = File::open(path).map_err(|e| format!("Cannot open file: {e}"))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| format!("Not a readable .jar/.zip archive: {e}"))?;
    let mut archive = Archive {
        found: HashMap::new(),
        entry_error: None,
        has_assets: false,
        has_data: false,
    };
    for i in 0..zip.len() {
        let mut entry = match zip.by_index(i) {
            Ok(entry) => entry,
            Err(e) => {
                archive
                    .entry_error
                    .get_or_insert_with(|| format!("Cannot read archive entry: {e}"));
                continue;
            }
        };
        let name = match entry.name() {
            Ok(name) => name,
            Err(e) => {
                archive.entry_error.get_or_insert_with(|| {
                    format!("Cannot read archive entry name: {e}")
                });
                continue;
            }
        };
        let lower = name.replace('\\', "/").to_ascii_lowercase();
        if has_root_dir(&lower, "assets") {
            archive.has_assets = true;
        }
        if has_root_dir(&lower, "data") {
            archive.has_data = true;
        }
        if entry.is_dir() {
            continue;
        }
        let Some(meta) = classify_entry(&lower) else {
            continue;
        };
        if archive.found.contains_key(meta) {
            continue;
        }
        let mut buf = Vec::new();
        if let Err(e) = (&mut entry).take(MAX_META_BYTES).read_to_end(&mut buf) {
            return Err(format!("Cannot read {meta} metadata: {e}"));
        }
        archive.found.insert(meta, buf);
    }
    Ok(archive)
}

/// `dir` at the archive root (optionally under a single wrapper folder).
fn has_root_dir(path: &str, dir: &str) -> bool {
    let path = path.trim_start_matches('/');
    let nested = path.split_once('/').map(|(_, rest)| rest).unwrap_or("");
    [path, nested].iter().any(|candidate| {
        *candidate == dir
            || candidate
                .strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Guess which content kind an archive belongs to from its metadata.
/// Returns the real open/read error when the file is not a readable archive.
pub fn detect_kind(path: &Path) -> Result<Option<ContentKind>, String> {
    let archive = read_archive(path)?;
    Ok(kind_from_archive(&archive))
}

fn kind_from_archive(archive: &Archive) -> Option<ContentKind> {
    if archive.found.contains_key("plugin") || archive.found.contains_key("paper_plugin") {
        return Some(ContentKind::Plugins);
    }
    if archive.found.keys().any(|k| is_mod_meta(k)) {
        return Some(ContentKind::Mods);
    }
    if archive.has_data && !archive.has_assets {
        return Some(ContentKind::DataPacks);
    }
    if archive.has_assets || archive.found.contains_key("pack") {
        return Some(ContentKind::ResourcePacks);
    }
    None
}

/// Inspect one content archive against the active engine and Minecraft
/// version. Never fails: missing/unreadable metadata becomes `Unknown` with
/// the real reason in `error`.
pub fn inspect_file(kind: ContentKind, path: &Path, engine: &str, mc_version: &str) -> CompatInfo {
    let archive = match read_archive(path) {
        Ok(archive) => archive,
        Err(err) => return unknown_info(err),
    };
    let mut info = match kind {
        ContentKind::Plugins => plugin_info(&archive, engine, mc_version),
        ContentKind::Mods => mod_info(&archive, engine, mc_version),
        ContentKind::ResourcePacks | ContentKind::DataPacks => {
            pack_info(&archive, kind, mc_version)
        }
    };
    if matches!(info.status, CompatStatus::Unknown(_)) {
        if let Some(err) = &archive.entry_error {
            info.error = Some(err.clone());
            info.status = CompatStatus::Unknown(err.clone());
        }
    }
    info
}

fn classify_entry(lower: &str) -> Option<&'static str> {
    let base = lower.rsplit('/').next().unwrap_or(lower);
    if lower == "fabric.mod.json" || lower.ends_with("/fabric.mod.json") || base == "fabric.mod.json" {
        return Some("fabric");
    }
    if lower == "quilt.mod.json" || lower.ends_with("/quilt.mod.json") || base == "quilt.mod.json" {
        return Some("quilt");
    }
    if lower == "meta-inf/neoforge.mods.toml" || lower.ends_with("/meta-inf/neoforge.mods.toml") {
        return Some("neoforge_toml");
    }
    if lower == "meta-inf/mods.toml" || lower.ends_with("/meta-inf/mods.toml") {
        return Some("mods_toml");
    }
    if lower == "paper-plugin.yml" || lower.ends_with("/paper-plugin.yml") {
        return Some("paper_plugin");
    }
    if lower == "plugin.yml" || lower.ends_with("/plugin.yml") {
        return Some("plugin");
    }
    if lower == "pack.mcmeta" || lower.ends_with("/pack.mcmeta") || base == "pack.mcmeta" {
        return Some("pack");
    }
    None
}

// -- Plugins ---------------------------------------------------------------

fn plugin_info(archive: &Archive, engine: &str, mc_version: &str) -> CompatInfo {
    let has_paper = archive.found.contains_key("paper_plugin");
    let has_plugin = archive.found.contains_key("plugin");
    if !has_paper && !has_plugin {
        if archive.found.keys().any(|k| is_mod_meta(k)) {
            return mark_wrong_folder(
                mod_metadata_info(archive, engine, mc_version),
                "Mods belong in mods/ (move it out of plugins/)",
            );
        }
        return unknown_info(
            "Missing plugin metadata (plugin.yml / paper-plugin.yml)".to_string(),
        );
    }

    let (manifest, bytes) = if has_plugin {
        (
            "plugin.yml",
            archive.found.get("plugin").map(Vec::as_slice).unwrap_or(&[]),
        )
    } else {
        (
            "paper-plugin.yml",
            archive
                .found
                .get("paper_plugin")
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        )
    };
    let text = String::from_utf8_lossy(bytes);
    let api_version = yaml_field(&text, "api-version");
    let loader = if has_paper && !has_plugin {
        "Paper"
    } else {
        "Paper/Spigot"
    };
    let software = software_check(loader, engine);
    let version = plugin_version_check(api_version.as_deref(), mc_version);
    let error = if api_version.is_none() {
        Some(format!("{manifest} does not declare an api-version"))
    } else {
        None
    };
    finalize(
        software,
        version,
        error,
        Some(loader.to_string()),
        api_version,
    )
}

fn plugin_version_check(api_version: Option<&str>, mc_version: &str) -> CompatCheck {
    let Some(api) = api_version.map(str::trim).filter(|s| !s.is_empty()) else {
        return CompatCheck::Unknown("Unknown".into());
    };
    let active = mc_version.trim();
    if active.is_empty() {
        return CompatCheck::Unknown("Unknown".into());
    }
    let active_parts = version_parts(active);
    let api_parts = version_parts(api);
    if active_parts.is_empty() || api_parts.is_empty() {
        return CompatCheck::Unknown("Unknown".into());
    }
    if cmp_versions(&active_parts, &api_parts) != std::cmp::Ordering::Less {
        CompatCheck::Compatible(format!("API {api} (supported)"))
    } else {
        CompatCheck::NotCompatible(format!("Built for API {api} — server is {active}"))
    }
}

fn yaml_field(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix(key) else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        let value = value.trim();
        let value = value
            .split(" #")
            .next()
            .unwrap_or(value)
            .trim()
            .trim_matches(|c| c == '\'' || c == '"');
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

// -- Mods ------------------------------------------------------------------

fn is_mod_meta(key: &str) -> bool {
    matches!(key, "fabric" | "quilt" | "neoforge_toml" | "mods_toml")
}

fn mod_info(archive: &Archive, engine: &str, mc_version: &str) -> CompatInfo {
    if archive.found.keys().any(|k| is_mod_meta(k)) {
        return mod_metadata_info(archive, engine, mc_version);
    }
    if archive.found.contains_key("plugin") || archive.found.contains_key("paper_plugin") {
        let bytes = archive
            .found
            .get("plugin")
            .or_else(|| archive.found.get("paper_plugin"))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let text = String::from_utf8_lossy(bytes);
        let api = yaml_field(&text, "api-version");
        let loader = "Paper/Spigot";
        let info = finalize(
            software_check(loader, engine),
            plugin_version_check(api.as_deref(), mc_version),
            None,
            Some(loader.to_string()),
            api,
        );
        return mark_wrong_folder(info, "Plugins belong in plugins/ (move it out of mods/)");
    }
    unknown_info("Missing mod metadata (fabric.mod.json / quilt.mod.json / mods.toml)".to_string())
}

fn mod_metadata_info(archive: &Archive, engine: &str, mc_version: &str) -> CompatInfo {
    if let Some(bytes) = archive.found.get("fabric") {
        fabric_info(bytes, engine, mc_version)
    } else if let Some(bytes) = archive.found.get("quilt") {
        quilt_info(bytes, engine, mc_version)
    } else if let Some(bytes) = archive.found.get("neoforge_toml") {
        toml_info(bytes, "neoforge_toml", engine, mc_version)
    } else if let Some(bytes) = archive.found.get("mods_toml") {
        toml_info(bytes, "mods_toml", engine, mc_version)
    } else {
        unknown_info(
            "Missing mod metadata (fabric.mod.json / quilt.mod.json / mods.toml)".to_string(),
        )
    }
}

fn mod_version_check(
    constraints: &[String],
    mc_version: &str,
    built_for: Option<&str>,
) -> CompatCheck {
    let built = built_for.unwrap_or("Unknown");
    if constraints.iter().all(|c| c.trim().is_empty()) || mc_version.trim().is_empty() {
        return CompatCheck::Unknown("Unknown".into());
    }
    if constraints_match(constraints, mc_version) {
        CompatCheck::Compatible(format!("{built} (matches server)"))
    } else {
        CompatCheck::NotCompatible(format!(
            "Built for {built} — server is {}",
            mc_version.trim()
        ))
    }
}

fn fabric_info(bytes: &[u8], engine: &str, mc_version: &str) -> CompatInfo {
    let root = match serde_json::from_slice::<Value>(bytes) {
        Ok(root) => root,
        Err(e) => {
            return unknown_info(format!(
                "Malformed fabric.mod.json: {}",
                single_line(&e.to_string())
            ))
        }
    };
    let constraints = root
        .get("depends")
        .and_then(Value::as_object)
        .and_then(|map| map.get("minecraft"))
        .map(collect_versions)
        .unwrap_or_default();
    let built_for = format_constraints(&constraints);
    let loader = "Fabric";
    let error = if constraints.is_empty() {
        Some("fabric.mod.json does not declare a Minecraft version".to_string())
    } else {
        None
    };
    finalize(
        software_check(loader, engine),
        mod_version_check(&constraints, mc_version, built_for.as_deref()),
        error,
        Some(loader.to_string()),
        built_for,
    )
}

fn quilt_info(bytes: &[u8], engine: &str, mc_version: &str) -> CompatInfo {
    let root = match serde_json::from_slice::<Value>(bytes) {
        Ok(root) => root,
        Err(e) => {
            return unknown_info(format!(
                "Malformed quilt.mod.json: {}",
                single_line(&e.to_string())
            ))
        }
    };
    let loader_obj = root.get("quilt_loader").unwrap_or(&root);
    let mut constraints = Vec::new();
    if let Some(depends) = loader_obj.get("depends") {
        match depends {
            Value::Array(items) => {
                for item in items {
                    let Some(obj) = item.as_object() else {
                        continue;
                    };
                    let id = obj.get("id").and_then(Value::as_str).unwrap_or("");
                    if id.eq_ignore_ascii_case("minecraft") {
                        if let Some(v) = obj.get("versions") {
                            constraints.extend(collect_versions(v));
                        } else if let Some(v) = obj.get("version") {
                            constraints.extend(collect_versions(v));
                        }
                    }
                }
            }
            Value::Object(map) => {
                if let Some(v) = map.get("minecraft") {
                    match v {
                        Value::Object(o) => {
                            if let Some(vv) = o.get("versions").or_else(|| o.get("version")) {
                                constraints.extend(collect_versions(vv));
                            }
                        }
                        _ => constraints.extend(collect_versions(v)),
                    }
                }
            }
            _ => {}
        }
    }
    let built_for = format_constraints(&constraints);
    let loader = "Quilt";
    let error = if constraints.is_empty() {
        Some("quilt.mod.json does not declare a Minecraft version".to_string())
    } else {
        None
    };
    finalize(
        software_check(loader, engine),
        mod_version_check(&constraints, mc_version, built_for.as_deref()),
        error,
        Some(loader.to_string()),
        built_for,
    )
}

fn toml_info(bytes: &[u8], manifest: &str, engine: &str, mc_version: &str) -> CompatInfo {
    let text = String::from_utf8_lossy(bytes);
    let label = if manifest == "neoforge_toml" {
        "META-INF/neoforge.mods.toml"
    } else {
        "META-INF/mods.toml"
    };
    let root = match toml::from_str::<toml::Value>(&text) {
        Ok(root) => root,
        Err(e) => {
            return unknown_info(format!("Malformed {label}: {}", single_line(&e.to_string())))
        }
    };
    let mut loader = if manifest == "neoforge_toml" {
        "NeoForge".to_string()
    } else {
        "Forge".to_string()
    };
    let mut constraints = Vec::new();
    if let Some(deps) = root.get("dependencies").and_then(|v| v.as_table()) {
        for dep_value in deps.values() {
            let Some(items) = dep_value.as_array() else {
                continue;
            };
            for item in items {
                let Some(table) = item.as_table() else {
                    continue;
                };
                let mod_id = table
                    .get("modId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if mod_id.eq_ignore_ascii_case("minecraft") {
                    if let Some(range) = table.get("versionRange").and_then(|v| v.as_str()) {
                        constraints.push(range.to_string());
                    }
                }
                if mod_id.eq_ignore_ascii_case("neoforge") && manifest != "neoforge_toml" {
                    loader = "NeoForge".to_string();
                } else if mod_id.eq_ignore_ascii_case("forge") && manifest != "neoforge_toml" {
                    loader = "Forge".to_string();
                }
            }
        }
    }
    let built_for = format_constraints(&constraints);
    let error = if constraints.is_empty() {
        Some(format!("{label} does not declare a minecraft dependency"))
    } else {
        None
    };
    finalize(
        software_check(&loader, engine),
        mod_version_check(&constraints, mc_version, built_for.as_deref()),
        error,
        Some(loader),
        built_for,
    )
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn engine_supports(loader: &str, engine: &str) -> bool {
    let active = engines::normalize(engine);
    match loader {
        "Fabric" => matches!(active.as_str(), "fabric" | "quilt" | "modrinth"),
        "Quilt" => matches!(active.as_str(), "quilt" | "modrinth"),
        "NeoForge" => matches!(active.as_str(), "neoforge" | "arclight" | "modrinth"),
        "Forge" => matches!(active.as_str(), "forge" | "arclight" | "modrinth"),
        "Paper" => matches!(active.as_str(), "paper" | "purpur"),
        "Paper/Spigot" => matches!(
            active.as_str(),
            "paper" | "spigot" | "purpur" | "arclight"
        ),
        _ => false,
    }
}

// -- Resource / data packs -------------------------------------------------

fn pack_info(archive: &Archive, kind: ContentKind, mc_version: &str) -> CompatInfo {
    let software = CompatCheck::Compatible("Works on any server".into());
    let Some(bytes) = archive.found.get("pack") else {
        return unknown_info("Missing pack.mcmeta metadata".to_string());
    };
    let root = match serde_json::from_slice::<Value>(bytes) {
        Ok(root) => root,
        Err(e) => {
            return unknown_info(format!(
                "Malformed pack.mcmeta: {}",
                single_line(&e.to_string())
            ))
        }
    };
    let Some(pack) = root.get("pack") else {
        return unknown_info("pack.mcmeta is missing the pack section".to_string());
    };
    let Some((min, max)) = pack_format_range(pack) else {
        return unknown_info("pack.mcmeta is missing pack_format".to_string());
    };
    let built_for = pack_format_label(kind, min, max);
    let active = mc_version.trim();
    let Some(expected) = expected_pack_format(kind, active) else {
        let reason = if active.is_empty() {
            "Server Minecraft version is unknown".to_string()
        } else {
            format!(
                "No {} pack format known for server version {active}",
                match kind {
                    ContentKind::DataPacks => "data",
                    _ => "resource",
                }
            )
        };
        return finalize(
            software,
            CompatCheck::Unknown("Unknown".into()),
            Some(reason),
            None,
            Some(built_for),
        );
    };
    let compatible = expected >= min - 0.001 && expected <= max + 0.001;
    let version = if compatible {
        CompatCheck::Compatible(format!("{built_for} (matches server)"))
    } else {
        CompatCheck::NotCompatible(format!("Built for {built_for} — server is {active}"))
    };
    finalize(software, version, None, None, Some(built_for))
}

fn pack_format_range(pack: &Value) -> Option<(f64, f64)> {
    if let Some(supported) = pack.get("supported_formats") {
        match supported {
            Value::Number(_) | Value::String(_) => {
                if let Some(n) = json_f64(supported) {
                    return Some((n, n));
                }
            }
            Value::Array(arr) => {
                if arr.len() == 1 {
                    let n = json_f64(&arr[0])?;
                    return Some((n, n));
                }
                if arr.len() >= 2 {
                    let a = json_f64(&arr[0])?;
                    let b = json_f64(&arr[1])?;
                    return Some((a.min(b), a.max(b)));
                }
            }
            Value::Object(map) => {
                let lo = map
                    .get("min_inclusive")
                    .or_else(|| map.get("min"))
                    .and_then(json_f64);
                let hi = map
                    .get("max_inclusive")
                    .or_else(|| map.get("max"))
                    .and_then(json_f64);
                if let (Some(a), Some(b)) = (lo, hi) {
                    return Some((a.min(b), a.max(b)));
                }
                if let Some(a) = lo.or(hi) {
                    return Some((a, a));
                }
            }
            _ => {}
        }
    }
    let min_fmt = pack.get("min_format").and_then(json_f64);
    let max_fmt = pack.get("max_format").and_then(json_f64);
    if let (Some(a), Some(b)) = (min_fmt, max_fmt) {
        return Some((a.min(b), a.max(b)));
    }
    if let Some(a) = min_fmt.or(max_fmt) {
        return Some((a, a));
    }
    if let Some(single) = pack.get("pack_format").and_then(json_f64) {
        return Some((single, single));
    }
    None
}

fn json_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Array(arr) => {
            let a = json_f64(arr.first()?)?;
            let b = arr.get(1).and_then(json_f64).unwrap_or(0.0);
            Some(a + b / 100.0)
        }
        _ => None,
    }
}

fn expected_pack_format(kind: ContentKind, mc_version: &str) -> Option<f64> {
    let active = mc_version.trim();
    if active.is_empty() {
        return None;
    }
    let table = pack_format_table(kind);
    if let Some((_, format)) = table.iter().find(|(v, _)| v.eq_ignore_ascii_case(active)) {
        return Some(*format);
    }
    // Patch releases inherit their minor line's format (26.4.2 → 26.4).
    table
        .iter()
        .filter(|(v, _)| {
            active.len() > v.len()
                && active.as_bytes()[..v.len()].eq_ignore_ascii_case(v.as_bytes())
                && active.as_bytes()[v.len()] == b'.'
        })
        .max_by_key(|(v, _)| v.len())
        .map(|(_, format)| *format)
}

fn pack_format_label(kind: ContentKind, min: f64, max: f64) -> String {
    let table = pack_format_table(kind);
    let hits: Vec<(&str, f64)> = table
        .iter()
        .filter(|(_, format)| *format >= min - 0.001 && *format <= max + 0.001)
        .map(|(version, format)| (*version, *format))
        .collect();
    if hits.is_empty() {
        if (min - max).abs() < 0.001 {
            return format!("pack format {}", format_pack_number(min));
        }
        return format!(
            "pack format {}–{}",
            format_pack_number(min),
            format_pack_number(max)
        );
    }
    let first = hits.first().copied().unwrap();
    let last = hits.last().copied().unwrap();
    if (first.1 - last.1).abs() < 0.001 {
        last.0.to_string()
    } else {
        format!("{} – {}", first.0, last.0)
    }
}

fn format_pack_number(n: f64) -> String {
    if (n.fract()).abs() < 0.001 {
        format!("{}", n.round() as i64)
    } else {
        format!("{n}")
    }
}

fn pack_format_table(kind: ContentKind) -> &'static [(&'static str, f64)] {
    match kind {
        ContentKind::ResourcePacks => &[
            ("1.13", 4.0),
            ("1.14", 4.0),
            ("1.15", 5.0),
            ("1.16", 5.0),
            ("1.16.2", 6.0),
            ("1.17", 7.0),
            ("1.18", 8.0),
            ("1.19", 9.0),
            ("1.19.3", 12.0),
            ("1.19.4", 13.0),
            ("1.20", 15.0),
            ("1.20.1", 15.0),
            ("1.20.2", 18.0),
            ("1.20.3", 22.0),
            ("1.20.4", 22.0),
            ("1.20.5", 32.0),
            ("1.20.6", 32.0),
            ("1.21", 34.0),
            ("1.21.1", 34.0),
            ("1.21.2", 42.0),
            ("1.21.3", 42.0),
            ("1.21.4", 46.0),
            ("1.21.5", 55.0),
            ("1.21.6", 63.0),
            ("1.21.7", 64.0),
            ("1.21.8", 64.0),
            ("1.21.9", 69.0),
            ("1.21.10", 69.0),
            ("1.21.11", 75.0),
            ("26.1", 84.0),
            ("26.1.1", 84.0),
            ("26.1.2", 84.0),
            ("26.2", 88.0),
            ("26.3", 97.01),
            ("26.4", 104.0),
            ("26.4.1", 104.0),
        ],
        _ => &[
            ("1.13", 4.0),
            ("1.14", 4.0),
            ("1.15", 5.0),
            ("1.16", 5.0),
            ("1.16.2", 6.0),
            ("1.17", 7.0),
            ("1.18", 8.0),
            ("1.19", 10.0),
            ("1.19.3", 12.0),
            ("1.19.4", 15.0),
            ("1.20", 15.0),
            ("1.20.1", 15.0),
            ("1.20.2", 18.0),
            ("1.20.3", 26.0),
            ("1.20.4", 26.0),
            ("1.20.5", 41.0),
            ("1.20.6", 41.0),
            ("1.21", 48.0),
            ("1.21.1", 48.0),
            ("1.21.2", 57.0),
            ("1.21.3", 57.0),
            ("1.21.4", 61.0),
            ("1.21.5", 71.0),
            ("1.21.6", 80.0),
            ("1.21.7", 81.0),
            ("1.21.8", 81.0),
            ("1.21.9", 88.0),
            ("1.21.10", 88.0),
            ("1.21.11", 94.0),
            ("26.1", 101.01),
            ("26.1.1", 101.01),
            ("26.1.2", 101.01),
            ("26.3", 121.0),
            ("26.4", 129.0),
            ("26.4.1", 129.0),
        ],
    }
}

// -- Version constraints ----------------------------------------------------

fn collect_versions(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
        Value::Number(n) => out.push(n.to_string()),
        Value::Array(arr) => {
            for item in arr {
                out.extend(collect_versions(item));
            }
        }
        _ => {}
    }
    out
}

fn format_constraints(constraints: &[String]) -> Option<String> {
    let items: Vec<&str> = constraints
        .iter()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty())
        .collect();
    if items.is_empty() {
        return None;
    }
    if items.len() == 1 {
        return Some(items[0].to_string());
    }
    let all_plain = items.iter().all(|c| {
        !c.contains(['>', '<', '=', '~', '^', '|', ',', ' ', '*', 'x', 'X', '[', '(', ')', ']'])
    });
    if all_plain {
        Some(items.join(" / "))
    } else {
        Some(items.join(" | "))
    }
}

fn constraints_match(constraints: &[String], active: &str) -> bool {
    let constraints: Vec<&String> = constraints
        .iter()
        .filter(|c| !c.trim().is_empty())
        .collect();
    if constraints.is_empty() {
        return true;
    }
    let active = active.trim();
    if active.is_empty() {
        return false;
    }
    constraints
        .iter()
        .any(|constraint| satisfies_constraint(constraint, active))
}

fn version_parts(version: &str) -> Vec<u64> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut started = false;
    for ch in version.trim().chars() {
        if ch.is_ascii_digit() {
            current.push(ch);
            started = true;
        } else if started {
            out.push(current.parse::<u64>().unwrap_or(0));
            current.clear();
            started = false;
        }
    }
    if started {
        out.push(current.parse::<u64>().unwrap_or(0));
    }
    out
}

fn cmp_versions(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let len = a.len().max(b.len());
    for i in 0..len {
        let av = a.get(i).copied().unwrap_or(0);
        let bv = b.get(i).copied().unwrap_or(0);
        match av.cmp(&bv) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

fn satisfies_constraint(constraint: &str, active: &str) -> bool {
    let spec = constraint.trim();
    if spec.is_empty() || spec == "*" {
        return true;
    }
    if spec.contains("||") {
        return spec
            .split("||")
            .any(|part| satisfies_constraint(part, active));
    }
    if spec.starts_with('[') || spec.starts_with('(') {
        if let Some(ranges) = parse_maven_ranges(spec) {
            let active_parts = version_parts(active);
            return ranges.iter().any(|range| range.matches(&active_parts, active));
        }
    }
    let normalized = spec.replace(',', " ");
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.is_empty() {
        return true;
    }
    let mut atoms: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        if matches!(token, ">=" | "<=" | ">" | "<" | "=" | "==" | "!=" | "~" | "~>" | "^")
            && i + 1 < tokens.len()
        {
            atoms.push(format!("{}{}", token, tokens[i + 1]));
            i += 2;
        } else {
            atoms.push(token.to_string());
            i += 1;
        }
    }
    atoms
        .iter()
        .all(|atom| satisfies_atom(atom, active))
}

fn satisfies_atom(atom: &str, active: &str) -> bool {
    let spec = atom.trim();
    if spec.is_empty() || spec == "*" {
        return true;
    }
    let operators = [">=", "<=", "!=", "==", "~>", ">", "<", "=", "~", "^"];
    let mut op = "";
    let mut target = spec;
    for candidate in operators {
        if let Some(rest) = spec.strip_prefix(candidate) {
            op = candidate;
            target = rest.trim();
            break;
        }
    }
    if target.is_empty() {
        return true;
    }
    if target == "*" || target.eq_ignore_ascii_case("x") {
        return true;
    }
    if target.contains('*') || target.contains('x') || target.contains('X') {
        let active_parts = version_parts(active);
        let prefix: Vec<u64> = target
            .split('.')
            .take_while(|part| {
                !part.eq_ignore_ascii_case("x") && !part.contains('*') && !part.is_empty()
            })
            .filter_map(|part| version_parts(part).first().copied())
            .collect();
        if prefix.is_empty() {
            return true;
        }
        return active_parts.len() >= prefix.len()
            && active_parts[..prefix.len()] == prefix[..];
    }
    let active_parts = version_parts(active);
    let target_parts = version_parts(target);
    if target_parts.is_empty() {
        return true;
    }
    let ord = cmp_versions(&active_parts, &target_parts);
    match op {
        ">=" => ord != std::cmp::Ordering::Less,
        "<=" => ord != std::cmp::Ordering::Greater,
        ">" => ord == std::cmp::Ordering::Greater,
        "<" => ord == std::cmp::Ordering::Less,
        "!=" => ord != std::cmp::Ordering::Equal,
        "=" | "==" => ord == std::cmp::Ordering::Equal,
        "~" | "~>" => {
            if ord == std::cmp::Ordering::Less {
                return false;
            }
            let upper = tilde_upper(&target_parts);
            cmp_versions(&active_parts, &upper) == std::cmp::Ordering::Less
        }
        "^" => {
            if ord == std::cmp::Ordering::Less {
                return false;
            }
            let upper = caret_upper(&target_parts);
            cmp_versions(&active_parts, &upper) == std::cmp::Ordering::Less
        }
        _ => ord == std::cmp::Ordering::Equal,
    }
}

fn tilde_upper(parts: &[u64]) -> Vec<u64> {
    if parts.len() <= 1 {
        return vec![parts.first().copied().unwrap_or(0) + 1];
    }
    let idx = parts.len() - 2;
    let mut upper = parts[..=idx].to_vec();
    upper[idx] += 1;
    upper
}

fn caret_upper(parts: &[u64]) -> Vec<u64> {
    if parts.is_empty() {
        return vec![1];
    }
    if parts[0] > 0 {
        return vec![parts[0] + 1];
    }
    if parts.len() >= 2 && parts[1] > 0 {
        return vec![0, parts[1] + 1];
    }
    if parts.len() >= 3 {
        return vec![0, 0, parts[2] + 1];
    }
    vec![0, 0, parts.last().copied().unwrap_or(0) + 1]
}

#[derive(Debug, Clone)]
struct MavenRange {
    lower: Option<Vec<u64>>,
    lower_inclusive: bool,
    upper: Option<Vec<u64>>,
    upper_inclusive: bool,
    exact: bool,
}

impl MavenRange {
    fn matches(&self, active: &[u64], active_text: &str) -> bool {
        if self.exact {
            if let Some(lower) = &self.lower {
                return cmp_versions(active, lower) == std::cmp::Ordering::Equal;
            }
            return true;
        }
        if let Some(lower) = &self.lower {
            let ord = cmp_versions(active, lower);
            if self.lower_inclusive {
                if ord == std::cmp::Ordering::Less {
                    return false;
                }
            } else if ord != std::cmp::Ordering::Greater {
                return false;
            }
        }
        if let Some(upper) = &self.upper {
            let ord = cmp_versions(active, upper);
            if self.upper_inclusive {
                if ord == std::cmp::Ordering::Greater {
                    return false;
                }
            } else if ord != std::cmp::Ordering::Less {
                return false;
            }
        }
        !active_text.is_empty()
    }
}

fn parse_maven_ranges(spec: &str) -> Option<Vec<MavenRange>> {
    let chars: Vec<char> = spec.chars().collect();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == ',') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let open = chars[i];
        if open != '[' && open != '(' {
            return None;
        }
        let close_needed = if open == '[' { ']' } else { ')' };
        let mut j = i + 1;
        let mut close_idx = None;
        while j < chars.len() {
            if chars[j] == ']' || chars[j] == ')' {
                close_idx = Some(j);
                break;
            }
            j += 1;
        }
        let close_idx = close_idx?;
        let close = chars[close_idx];
        let _ = close_needed;
        let body: String = chars[i + 1..close_idx].iter().collect();
        if let Some((lo, hi)) = body.split_once(',') {
            let lo = lo.trim();
            let hi = hi.trim();
            let lower = if lo.is_empty() {
                None
            } else {
                Some(version_parts(lo))
            };
            let upper = if hi.is_empty() {
                None
            } else {
                Some(version_parts(hi))
            };
            ranges.push(MavenRange {
                lower,
                lower_inclusive: open == '[',
                upper,
                upper_inclusive: close == ']',
                exact: false,
            });
        } else {
            let body = body.trim();
            let parts = if body.is_empty() {
                None
            } else {
                Some(version_parts(body))
            };
            ranges.push(MavenRange {
                lower: parts.clone(),
                lower_inclusive: true,
                upper: parts,
                upper_inclusive: true,
                exact: true,
            });
        }
        i = close_idx + 1;
    }
    if ranges.is_empty() {
        None
    } else {
        Some(ranges)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    fn zip_with(name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mc-supervisor-compat-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let file = File::create(&path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        for (entry, bytes) in entries {
            writer.start_file(*entry, options).unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
        path
    }

    fn ok(detail: &str) -> CompatCheck {
        CompatCheck::Compatible(detail.to_string())
    }

    fn bad(detail: &str) -> CompatCheck {
        CompatCheck::NotCompatible(detail.to_string())
    }

    fn unk() -> CompatCheck {
        CompatCheck::Unknown("Unknown".to_string())
    }

    fn raw_file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mc-supervisor-compat-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn fabric_mod_matches_engine_and_version() {
        let path = zip_with(
            "fabric.jar",
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"demo","version":"1.0","depends":{"fabricloader":">=0.15","minecraft":"1.21.11"}}"#,
            )],
        );
        let matched = inspect_file(ContentKind::Mods, &path, "fabric", "1.21.11");
        assert_eq!(matched.status, CompatStatus::Compatible);
        assert_eq!(matched.software, ok("Fabric (matches server)"));
        assert_eq!(matched.version, ok("1.21.11 (matches server)"));
        assert_eq!(matched.error, None);
        assert_eq!(matched.loader.as_deref(), Some("Fabric"));
        assert_eq!(matched.built_for.as_deref(), Some("1.21.11"));

        let wrong_software = inspect_file(ContentKind::Mods, &path, "paper", "1.21.11");
        assert_eq!(
            wrong_software.software,
            bad("Requires Fabric — server is Paper")
        );
        assert_eq!(wrong_software.version, ok("1.21.11 (matches server)"));
        assert_eq!(
            wrong_software.status,
            CompatStatus::Unsupported("Requires Fabric — server is Paper".into())
        );

        let wrong_version = inspect_file(ContentKind::Mods, &path, "fabric", "26.3");
        assert_eq!(wrong_version.software, ok("Fabric (matches server)"));
        assert_eq!(
            wrong_version.version,
            bad("Built for 1.21.11 — server is 26.3")
        );
        assert_eq!(
            wrong_version.status,
            CompatStatus::Unsupported("Built for 1.21.11 — server is 26.3".into())
        );
    }

    #[test]
    fn both_mismatched_axes_join_into_one_unsupported_status() {
        let path = zip_with(
            "fabric-both.jar",
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"demo","version":"1.0","depends":{"minecraft":"1.21.11"}}"#,
            )],
        );
        let info = inspect_file(ContentKind::Mods, &path, "paper", "26.3");
        assert_eq!(
            info.software,
            bad("Requires Fabric — server is Paper")
        );
        assert_eq!(
            info.version,
            bad("Built for 1.21.11 — server is 26.3")
        );
        assert_eq!(
            info.status,
            CompatStatus::Unsupported(
                "Requires Fabric — server is Paper • Built for 1.21.11 — server is 26.3".into()
            )
        );
    }

    #[test]
    fn fabric_ranges_and_quilt_metadata_parse() {
        let path = zip_with(
            "ranges.jar",
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"demo","version":"1.0","depends":{"minecraft":">=1.21.2 <1.21.6"}}"#,
            )],
        );
        assert_eq!(
            inspect_file(ContentKind::Mods, &path, "fabric", "1.21.4").status,
            CompatStatus::Compatible
        );
        assert!(matches!(
            inspect_file(ContentKind::Mods, &path, "fabric", "1.21.6").status,
            CompatStatus::Unsupported(_)
        ));

        let quilt = zip_with(
            "quilt.jar",
            &[(
                "quilt.mod.json",
                br#"{"schema_version":1,"quilt_loader":{"id":"demo","version":"1.0","depends":[{"id":"minecraft","versions":"1.21.11"}]}}"#,
            )],
        );
        assert_eq!(
            inspect_file(ContentKind::Mods, &quilt, "quilt", "1.21.11").status,
            CompatStatus::Compatible
        );
        assert!(matches!(
            inspect_file(ContentKind::Mods, &quilt, "fabric", "1.21.11").status,
            CompatStatus::Unsupported(_)
        ));
    }

    #[test]
    fn forge_and_neoforge_ranges_and_plugins_are_checked() {
        let forge = zip_with(
            "forge.jar",
            &[(
                "META-INF/mods.toml",
                br#"modLoader="javafml"
loaderVersion="[47,)"
[[mods]]
modId="demo"
[[dependencies.demo]]
modId="minecraft"
versionRange="[1.20.1,1.21)"
"#,
            )],
        );
        assert_eq!(
            inspect_file(ContentKind::Mods, &forge, "forge", "1.20.1").status,
            CompatStatus::Compatible
        );
        assert!(matches!(
            inspect_file(ContentKind::Mods, &forge, "neoforge", "1.20.1").status,
            CompatStatus::Unsupported(_)
        ));

        let neoforge = zip_with(
            "neoforge.jar",
            &[(
                "META-INF/neoforge.mods.toml",
                br#"[[mods]]
modId="demo"
[[dependencies.demo]]
modId="minecraft"
versionRange="[1.21.1,1.22)"
"#,
            )],
        );
        assert_eq!(
            inspect_file(ContentKind::Mods, &neoforge, "neoforge", "1.21.11").status,
            CompatStatus::Compatible
        );

        let plugin = zip_with(
            "plugin.jar",
            &[(
                "plugin.yml",
                b"name: Demo\nversion: 1.0\nmain: com.example.Demo\napi-version: '1.21'\n",
            )],
        );
        assert_eq!(
            inspect_file(ContentKind::Plugins, &plugin, "paper", "1.21.11").status,
            CompatStatus::Compatible
        );
        assert!(matches!(
            inspect_file(ContentKind::Plugins, &plugin, "fabric", "1.21.11").status,
            CompatStatus::Unsupported(_)
        ));
    }

    #[test]
    fn packs_and_missing_metadata_report_badges() {
        let pack = zip_with(
            "pack.zip",
            &[(
                "pack.mcmeta",
                br#"{"pack":{"pack_format":15,"description":"demo"}}"#,
            )],
        );
        let matched = inspect_file(ContentKind::ResourcePacks, &pack, "paper", "1.20.1");
        assert_eq!(matched.status, CompatStatus::Compatible);
        assert_eq!(matched.software, ok("Works on any server"));
        assert_eq!(matched.version, ok("1.20.1 (matches server)"));

        let mismatch = inspect_file(ContentKind::ResourcePacks, &pack, "paper", "1.21.11");
        assert_eq!(
            mismatch.version,
            bad("Built for 1.20.1 — server is 1.21.11")
        );
        assert_eq!(
            mismatch.status,
            CompatStatus::Unsupported("Built for 1.20.1 — server is 1.21.11".into())
        );

        let missing = std::env::temp_dir().join("mc-supervisor-no-such-file.jar");
        let info = inspect_file(ContentKind::Plugins, &missing, "paper", "1.21.11");
        assert!(matches!(info.status, CompatStatus::Unknown(_)));
        let err = info.error.expect("real reason");
        assert!(err.starts_with("Cannot open file:"), "real error, got {err:?}");
        assert!(!err.contains("File is not readable"));
    }

    #[test]
    fn real_world_fabric_and_26x_pack_ranges_match_active_servers() {
        let ambient = zip_with(
            "ambient.jar",
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"ambientsounds","version":"6.3.6","depends":{"fabricloader":">=0.19.3","fabric-api":"*","minecraft":">=26.2","creativecore":">=2.14.14"},"environment":"client"}"#,
            )],
        );
        let info = inspect_file(ContentKind::Mods, &ambient, "quilt", "26.4");
        assert_eq!(info.status, CompatStatus::Compatible);
        assert_eq!(info.software, ok("Fabric (matches server)"));
        assert_eq!(info.version, ok(">=26.2 (matches server)"));

        let bright = zip_with(
            "bright.zip",
            &[
                (
                    "pack.mcmeta",
                    br#"{"pack":{"min_format":[88,0],"max_format":[88,0],"description":"PureBright"}}"#,
                ),
                ("assets/minecraft/readme.txt", b"x"),
            ],
        );
        let on_262 = inspect_file(ContentKind::ResourcePacks, &bright, "quilt", "26.2");
        assert_eq!(on_262.status, CompatStatus::Compatible);
        assert_eq!(on_262.version, ok("26.2 (matches server)"));

        let on_264 = inspect_file(ContentKind::ResourcePacks, &bright, "quilt", "26.4");
        assert_eq!(on_264.software, ok("Works on any server"));
        assert_eq!(on_264.version, bad("Built for 26.2 — server is 26.4"));
        assert!(matches!(on_264.status, CompatStatus::Unsupported(_)));

        let data = zip_with(
            "datapack.zip",
            &[
                (
                    "pack.mcmeta",
                    br#"{"pack":{"min_format":[101,1],"max_format":[101,1]}}"#,
                ),
                ("data/demo/readme.txt", b"x"),
            ],
        );
        let info = inspect_file(ContentKind::DataPacks, &data, "paper", "26.1.2");
        assert_eq!(info.status, CompatStatus::Compatible);
        assert_eq!(info.version, ok("26.1.2 (matches server)"));

        // 26.4.2 inherits the 26.4 format.
        let patched = inspect_file(ContentKind::DataPacks, &data, "paper", "26.4.2");
        assert_eq!(patched.version, bad("Built for 26.1.2 — server is 26.4.2"));

        // An unmapped version is Unknown with a reason, never a false mismatch.
        let unmapped = inspect_file(ContentKind::DataPacks, &data, "paper", "26.2");
        assert_eq!(unmapped.software, ok("Works on any server"));
        assert_eq!(unmapped.version, unk());
        assert!(matches!(
            unmapped.status,
            CompatStatus::Unknown(ref reason)
                if reason.contains("No data pack format known for server version 26.2")
        ));
    }

    #[test]
    fn missing_metadata_wrong_folder_and_malformed_archives_are_explained() {
        let empty = zip_with("empty.jar", &[("readme.txt", b"nothing here")]);
        let info = inspect_file(ContentKind::Mods, &empty, "fabric", "1.21.11");
        assert_eq!(
            info.status,
            CompatStatus::Unknown(
                "Missing mod metadata (fabric.mod.json / quilt.mod.json / mods.toml)".into()
            )
        );
        assert_eq!(info.software, unk());
        assert_eq!(info.version, unk());
        assert_eq!(
            info.error.as_deref(),
            Some("Missing mod metadata (fabric.mod.json / quilt.mod.json / mods.toml)")
        );

        let no_plugin = zip_with("no-plugin.jar", &[("readme.txt", b"x")]);
        let info = inspect_file(ContentKind::Plugins, &no_plugin, "paper", "1.21.11");
        assert_eq!(
            info.error.as_deref(),
            Some("Missing plugin metadata (plugin.yml / paper-plugin.yml)")
        );

        // A fabric mod dropped in plugins/ keeps its checks but is flagged.
        let fabric = zip_with(
            "misplaced-mod.jar",
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"demo","version":"1.0","depends":{"minecraft":"1.21.11"}}"#,
            )],
        );
        let info = inspect_file(ContentKind::Plugins, &fabric, "fabric", "1.21.11");
        assert_eq!(info.software, ok("Fabric (matches server)"));
        assert_eq!(info.version, ok("1.21.11 (matches server)"));
        assert_eq!(
            info.status,
            CompatStatus::Unsupported("Mods belong in mods/ (move it out of plugins/)".into())
        );
        assert_eq!(
            info.error.as_deref(),
            Some("Mods belong in mods/ (move it out of plugins/)")
        );

        let plugin = zip_with(
            "plugin-in-mods.jar",
            &[("plugin.yml", b"name: Demo\napi-version: '1.21'\n")],
        );
        let info = inspect_file(ContentKind::Mods, &plugin, "paper", "1.21.11");
        assert_eq!(info.software, ok("Paper/Spigot (matches server)"));
        assert_eq!(info.version, ok("API 1.21 (supported)"));
        assert_eq!(
            info.status,
            CompatStatus::Unsupported("Plugins belong in plugins/ (move it out of mods/)".into())
        );

        let garbage = raw_file("broken.jar", b"definitely not a zip archive");
        let info = inspect_file(ContentKind::Mods, &garbage, "fabric", "1.21.11");
        assert!(matches!(info.status, CompatStatus::Unknown(_)));
        let err = info.error.expect("real reason");
        assert!(
            err.starts_with("Not a readable .jar/.zip archive:"),
            "got {err:?}"
        );

        let bad_fabric = zip_with("bad-fabric.jar", &[("fabric.mod.json", b"{not json")]);
        let info = inspect_file(ContentKind::Mods, &bad_fabric, "fabric", "1.21.11");
        let err = info.error.expect("real reason");
        assert!(err.starts_with("Malformed fabric.mod.json:"), "got {err:?}");

        let bad_toml = zip_with("bad-forge.jar", &[("META-INF/mods.toml", b"modLoader = [")]);
        let info = inspect_file(ContentKind::Mods, &bad_toml, "forge", "1.20.1");
        let err = info.error.expect("real reason");
        assert!(
            err.starts_with("Malformed META-INF/mods.toml:"),
            "got {err:?}"
        );

        let no_api = zip_with(
            "no-api.jar",
            &[("plugin.yml", b"name: Demo\nversion: 1.0\n")],
        );
        let info = inspect_file(ContentKind::Plugins, &no_api, "paper", "1.21.11");
        assert_eq!(info.software, ok("Paper/Spigot (matches server)"));
        assert_eq!(info.version, unk());
        assert_eq!(
            info.status,
            CompatStatus::Unknown("plugin.yml does not declare an api-version".into())
        );
    }

    #[test]
    fn detect_kind_reads_archive_metadata() {
        let plugin = zip_with(
            "detect-plugin.jar",
            &[("plugin.yml", b"name: Demo\napi-version: '1.21'\n")],
        );
        assert_eq!(detect_kind(&plugin).unwrap(), Some(ContentKind::Plugins));

        let paper = zip_with("detect-paper.jar", &[("paper-plugin.yml", b"name: Demo\n")]);
        assert_eq!(detect_kind(&paper).unwrap(), Some(ContentKind::Plugins));

        let mod_jar = zip_with(
            "detect-mod.jar",
            &[("fabric.mod.json", br#"{"schemaVersion":1,"id":"demo"}"#)],
        );
        assert_eq!(detect_kind(&mod_jar).unwrap(), Some(ContentKind::Mods));

        let forge = zip_with(
            "detect-forge.jar",
            &[("META-INF/mods.toml", b"[[mods]]\nmodId=\"demo\"\n")],
        );
        assert_eq!(detect_kind(&forge).unwrap(), Some(ContentKind::Mods));

        let resource = zip_with(
            "detect-resource.zip",
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":88}}"#),
                ("assets/minecraft/test.txt", b"x"),
            ],
        );
        assert_eq!(
            detect_kind(&resource).unwrap(),
            Some(ContentKind::ResourcePacks)
        );

        let data = zip_with(
            "detect-data.zip",
            &[
                ("pack.mcmeta", br#"{"pack":{"pack_format":121}}"#),
                ("data/demo/recipe.json", b"{}"),
            ],
        );
        assert_eq!(detect_kind(&data).unwrap(), Some(ContentKind::DataPacks));

        let bare = zip_with("detect-bare.zip", &[("readme.txt", b"x")]);
        assert_eq!(detect_kind(&bare).unwrap(), None);

        let broken = raw_file("detect-broken.jar", b"not a zip at all");
        let err = detect_kind(&broken).unwrap_err();
        assert!(
            err.starts_with("Not a readable .jar/.zip archive:"),
            "got {err:?}"
        );
    }
}
