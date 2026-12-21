//! Configuration loading: the single source of server-specific behaviour.
//!
//! Everything in this module comes from `supervisor.toml`. The rest of the
//! crate stays completely server-agnostic — no branding, no hardcoded
//! commands, no hardcoded messages.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn default_server_name() -> String {
    "My Minecraft Server".to_string()
}
fn default_java_bin() -> String {
    "java".to_string()
}
fn default_java_args() -> Vec<String> {
    vec!["-Xms1G".to_string(), "-Xmx3G".to_string()]
}
fn default_updates_dir() -> PathBuf {
    PathBuf::from("updates")
}
fn default_drain_timeout() -> u64 {
    60
}
fn default_paper_project() -> String {
    "paper".to_string()
}
fn default_minecraft_version() -> String {
    "1.21.11".to_string()
}
fn default_playit_enabled() -> bool {
    true
}

/// The raw shape of `supervisor.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_server_name")]
    pub server_name: String,

    /// Absolute path to the Minecraft server directory.
    pub server_dir: PathBuf,

    /// Server jar filename inside `server_dir`.
    pub jar_name: String,

    #[serde(default = "default_java_bin")]
    pub java_bin: String,

    #[serde(default = "default_java_args")]
    pub java_args: Vec<String>,

    /// Resolved (absolute) staging directory for pending updates.
    #[serde(default = "default_updates_dir")]
    pub updates_dir: PathBuf,

    #[serde(default)]
    pub maintenance_kick_message: String,

    #[serde(default)]
    pub drain_command: String,

    #[serde(default)]
    pub drain_ready_marker: String,

    #[serde(default)]
    pub drain_broadcast_message: String,

    #[serde(default = "default_drain_timeout")]
    pub drain_timeout_secs: u64,

    #[serde(default = "default_paper_project")]
    pub paper_project: String,

    #[serde(default = "default_minecraft_version")]
    pub minecraft_version: String,

    /// Optional tunnel agent (playit.gg or similar), started and stopped with
    /// the server. Empty means "auto-detect the agent inside `server_dir`";
    /// a relative path is resolved against `server_dir`.
    #[serde(default)]
    pub playit_command: String,

    /// Extra arguments for the tunnel agent (empty = none).
    #[serde(default)]
    pub playit_args: Vec<String>,

    /// Directory the config file was loaded from; used to resolve relative paths.
    #[serde(skip)]
    pub config_dir: PathBuf,

    /// Workspace that owns this server's cache, runtimes, tools and backups.
    /// GUI-owned (`workspaces.toml` + `workspace.json`), never serialized.
    /// `None` keeps the historical `config_dir` layout for the CLI.
    #[serde(skip, default)]
    pub workspace_root: Option<PathBuf>,

    /// Slug of the workspace entry this config was derived from.
    #[serde(skip, default)]
    pub workspace_slug: Option<String>,

    /// Whether the tunnel agent may start. Workspace entries can opt out;
    /// a hand-written `supervisor.toml` defaults to enabled.
    #[serde(skip, default = "default_playit_enabled")]
    pub playit_enabled: bool,
}

impl Config {
    /// Parse config text, resolving relative paths against `base_dir`.
    pub fn parse_toml(text: &str, base_dir: &Path) -> Result<Self> {
        let mut cfg: Config = toml::from_str(text).context("failed to parse supervisor.toml")?;
        cfg.config_dir = base_dir.to_path_buf();
        cfg.resolve_paths(base_dir);
        Ok(cfg)
    }

    /// Load from an explicit path, or search `.` then the executable's folder.
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let path = match explicit {
            Some(p) => {
                if !p.exists() {
                    bail!("config file not found: {}", p.display());
                }
                p.to_path_buf()
            }
            None => find_config()?,
        };
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let base = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        Self::parse_toml(&text, &base)
    }

    fn resolve_paths(&mut self, base_dir: &Path) {
        // An empty `server_dir` is the installer's "no server selected yet"
        // placeholder - joining it onto base_dir would fake a valid folder.
        if !self.server_dir.as_os_str().is_empty() && self.server_dir.is_relative() {
            self.server_dir = base_dir.join(&self.server_dir);
        }
        if self.updates_dir.is_relative() {
            self.updates_dir = base_dir.join(&self.updates_dir);
        }
    }

    /// True when `server_dir` is the empty placeholder ("no server selected
    /// yet" - the GUI shows the Projects Hub's Create Server / Import
    /// Existing Folder flow instead of a phantom server).
    pub fn is_unconfigured(&self) -> bool {
        self.server_dir.as_os_str().is_empty()
    }

    /// Validate that the pointed-at server actually exists. Clear errors only —
    /// never creates or modifies a server.
    pub fn validate(&self) -> Result<()> {
        if self.is_unconfigured() {
            bail!(
                "no server selected yet - use Create Server / Import Existing Folder \
                 in the Projects Hub"
            );
        }
        if !self.server_dir.is_dir() {
            bail!(
                "server_dir does not exist or is not a directory: {}",
                self.server_dir.display()
            );
        }
        if crate::installer::launch_target_for(
            &self.server_dir,
            &self.jar_name,
            &self.paper_project,
        )
        .is_none()
        {
            bail!(
                "jar_name '{}' (or a generated loader launcher) not found inside server_dir: {}",
                self.jar_name,
                self.server_dir.display()
            );
        }
        Ok(())
    }

    pub fn updates_plugins_dir(&self) -> PathBuf {
        self.updates_dir.join("plugins")
    }

    pub fn updates_backup_dir(&self) -> PathBuf {
        self.updates_dir.join("backups")
    }

    /// Shared jar cache: `<workspace>/cache/jars/`, or the legacy
    /// `<config_dir>/cache/jars/` when no workspace is set.
    pub fn cache_root(&self) -> PathBuf {
        match &self.workspace_root {
            Some(root) => root.join("cache").join("jars"),
            None => self.config_dir.join("cache").join("jars"),
        }
    }

    /// Shared JDK store: `<workspace>/runtimes/`, or the legacy
    /// `<config_dir>/runtimes/` when no workspace is set.
    pub fn runtimes_root(&self) -> PathBuf {
        match &self.workspace_root {
            Some(root) => root.join("runtimes"),
            None => self.config_dir.join("runtimes"),
        }
    }

    /// Shared tools directory (`<workspace>/tools/`), if any.
    pub fn tools_dir(&self) -> Option<PathBuf> {
        self.workspace_root.as_ref().map(|root| root.join("tools"))
    }

    /// Where world snapshots land. Workspace servers are centralized under
    /// `<workspace>/backups/<slug>/`; the CLI keeps `updates/backups/`.
    pub fn backups_dir(&self) -> PathBuf {
        match (&self.workspace_root, &self.workspace_slug) {
            (Some(root), Some(slug)) => root.join("backups").join(slug),
            (Some(root), None) => root.join("backups"),
            (None, _) => self.updates_backup_dir(),
        }
    }

    /// Bare in-memory `Config` with the repo's defaults — used by the GUI
    /// wizard before a `supervisor.toml` exists. `config_dir` is the parent
    /// of `server_dir` (falling back to the current directory when
    /// `server_dir` has no parent), so relative paths resolve alongside the
    /// chosen server folder.
    pub fn with_defaults(server_dir: PathBuf, jar_name: String) -> Config {
        let config_dir = server_dir
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        Config {
            server_name: default_server_name(),
            server_dir,
            jar_name,
            java_bin: default_java_bin(),
            java_args: default_java_args(),
            updates_dir: default_updates_dir(),
            maintenance_kick_message: String::new(),
            drain_command: String::new(),
            drain_ready_marker: String::new(),
            drain_broadcast_message: String::new(),
            drain_timeout_secs: default_drain_timeout(),
            paper_project: default_paper_project(),
            minecraft_version: default_minecraft_version(),
            playit_command: String::new(),
            playit_args: Vec::new(),
            config_dir,
            workspace_root: None,
            workspace_slug: None,
            playit_enabled: true,
        }
    }

    /// Resolve the tunnel agent binary, or `None` when the feature is off.
    ///
    /// An explicit `playit_command` wins; a relative path is resolved against
    /// `server_dir` (that is where the agent usually lives). When it is empty
    /// we auto-detect the conventional binary name inside `server_dir`, so a
    /// server folder that already ships `playit.exe` works with no config at
    /// all.
    pub fn resolved_playit_command(&self) -> Option<PathBuf> {
        if !self.playit_enabled {
            return None;
        }
        let explicit = self.playit_command.trim();
        if !explicit.is_empty() {
            let p = PathBuf::from(explicit);
            return Some(if p.is_absolute() {
                p
            } else {
                self.server_dir.join(p)
            });
        }
        let name = if cfg!(windows) {
            "playit.exe"
        } else {
            "playit"
        };
        let candidate = self.server_dir.join(name);
        if !self.is_unconfigured() && candidate.is_file() {
            return Some(candidate);
        }
        // Workspace-managed servers share one deduplicated binary.
        let shared = self.tools_dir()?.join(name);
        shared.is_file().then_some(shared)
    }

    /// Overlay the remembered GUI choices onto this config. Touches ONLY
    /// `server_dir` and `jar_name`; never reads or writes any file — the
    /// on-disk `supervisor.toml` stays byte-identical (its comments are the
    /// CLI's contract).
    pub fn apply_settings(&mut self, s: &AppSettings) {
        self.server_dir = s.server_dir.clone();
        self.jar_name = s.jar_name.clone();
    }
}

/// GUI-only preferences kept in `app_settings.toml` — deliberately separate
/// from `supervisor.toml` so the wizard never rewrites that file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub server_dir: PathBuf,
    pub jar_name: String,
    /// RFC 3339 timestamp of the last successful validation.
    pub validated_at: String,
    /// GUI-only Java major override: `None` = automatic selection.
    /// (Attribute documents intent — serde already defaults a missing Option.)
    #[serde(default)]
    pub java_override: Option<u32>,
    /// Preferred width (px) of the Versions tab's left rail, saved after a
    /// divider drag. Missing/None uses the built-in default width.
    #[serde(default)]
    pub versions_rail_width: Option<u32>,
    /// Preferred width (px) of the left sidebar, saved after a divider drag.
    /// Missing/None uses the built-in default width.
    #[serde(default)]
    pub sidebar_width: Option<u32>,
}

/// `<config_dir>/app_settings.toml`.
pub fn settings_path(config_dir: &Path) -> PathBuf {
    config_dir.join("app_settings.toml")
}

/// Load settings, returning `None` on a missing file or malformed TOML —
/// never panics and never propagates an error.
pub fn load_settings(path: &Path) -> Option<AppSettings> {
    let text = std::fs::read_to_string(path).ok()?;
    toml::from_str(&text).ok()
}

/// Persist settings, creating parent directories as needed.
pub fn save_settings(path: &Path, s: &AppSettings) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let text = toml::to_string(s).context("failed to serialize app_settings.toml")?;
    std::fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

fn find_config() -> Result<PathBuf> {
    let cwd = std::env::current_dir().ok();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    if let Some(found) =
        find_config_in(cwd.as_deref(), exe_dir.as_deref(), appdata_dir().as_deref())
    {
        return Ok(found);
    }
    bail!(
        "supervisor.toml not found (searched the current directory, the executable's \
         directory, its parent directories, and %APPDATA%\\MC-Supervisor). Create one \
         next to the binary or pass --config <path>."
    );
}

/// `%APPDATA%` — the per-user folder the Windows installer keeps the config
/// in, so an install under Program Files still has a writable home.
pub(crate) fn appdata_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Search order: `<cwd>/supervisor.toml`, then `<exe_dir>/supervisor.toml`,
/// then each ancestor of `exe_dir`, then `%APPDATA%\MC-Supervisor\`. The
/// ancestor walk is what makes a double-clicked
/// `target/release/mc-supervisor-gui.exe` find the project root's config (the
/// shell's working directory is the exe's folder); the `%APPDATA%` fallback
/// is the installer's config home and is deliberately last, so a dev or
/// portable config always wins.
fn find_config_in(
    cwd: Option<&Path>,
    exe_dir: Option<&Path>,
    appdata: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(cwd) = cwd {
        let candidate = cwd.join("supervisor.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let mut dir = exe_dir;
    while let Some(d) = dir {
        let candidate = d.join("supervisor.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        dir = d.parent();
    }
    let candidate = appdata?.join("MC-Supervisor").join("supervisor.toml");
    candidate.is_file().then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
        server_dir = "C:/servers/test"
        jar_name = "server.jar"
    "#;

    #[test]
    fn minimal_config_gets_defaults() {
        let cfg = Config::parse_toml(MINIMAL, Path::new("C:/base")).unwrap();
        assert_eq!(cfg.server_name, "My Minecraft Server");
        assert_eq!(cfg.java_bin, "java");
        assert_eq!(cfg.java_args, vec!["-Xms1G", "-Xmx3G"]);
        assert_eq!(cfg.paper_project, "paper");
        assert_eq!(cfg.minecraft_version, "1.21.11");
        assert_eq!(cfg.drain_timeout_secs, 60);
        assert_eq!(cfg.drain_command, "");
        assert_eq!(cfg.drain_ready_marker, "");
        assert!(cfg.maintenance_kick_message.is_empty());
    }

    #[test]
    fn relative_paths_resolve_against_config_dir() {
        let cfg = Config::parse_toml(MINIMAL, Path::new("C:/base")).unwrap();
        assert_eq!(cfg.updates_dir, PathBuf::from("C:/base/updates"));
        assert_eq!(
            cfg.updates_plugins_dir(),
            PathBuf::from("C:/base/updates/plugins")
        );
        // absolute server_dir is left untouched
        assert_eq!(cfg.server_dir, PathBuf::from("C:/servers/test"));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let bad = format!("{MINIMAL}\nbogus_key = 1\n");
        assert!(Config::parse_toml(&bad, Path::new(".")).is_err());
    }

    #[test]
    fn missing_required_field_fails() {
        assert!(Config::parse_toml("server_name = \"x\"", Path::new(".")).is_err());
    }

    // -- Installer placeholder: server_dir = "" means "no server yet" -------

    #[test]
    fn empty_server_dir_is_the_no_server_selected_placeholder() {
        let cfg = Config::parse_toml(
            "server_dir = \"\"\njar_name = \"server.jar\"\n",
            Path::new("C:/cfg"),
        )
        .unwrap();
        assert!(cfg.is_unconfigured());
        // The empty placeholder must not resolve into the config dir.
        assert_eq!(cfg.server_dir, PathBuf::from(""));
        assert!(
            cfg.validate().is_err(),
            "an unconfigured config never validates"
        );
        let msg = cfg.validate().unwrap_err().to_string();
        assert!(
            msg.contains("no server selected"),
            "clear guidance instead of a bogus path: {msg}"
        );
    }

    #[test]
    fn unconfigured_config_still_resolves_the_workspace_tools_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let tools = ws.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let name = if cfg!(windows) {
            "playit.exe"
        } else {
            "playit"
        };
        let shared = tools.join(name);

        let mut cfg =
            Config::parse_toml("server_dir = \"\"\njar_name = \"server.jar\"\n", tmp.path())
                .unwrap();
        cfg.workspace_root = Some(ws);
        assert!(cfg.is_unconfigured());
        assert_eq!(cfg.resolved_playit_command(), None, "no tools agent yet");

        std::fs::write(&shared, "").unwrap();
        assert_eq!(
            cfg.resolved_playit_command(),
            Some(shared),
            "the guided Playit setup works before any server exists"
        );
    }

    // --- Task 4: app_settings.toml persistence + Config overlay ---

    #[test]
    fn app_settings_save_load_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        // settings_path points at <config_dir>/app_settings.toml, and
        // save_settings creates missing parent dirs (nested here on purpose).
        let path = settings_path(&tmp.path().join("nested/deep"));
        assert_eq!(path, tmp.path().join("nested/deep/app_settings.toml"));

        let s = AppSettings {
            server_dir: PathBuf::from("C:/servers/round-trip"),
            jar_name: "paper-1.21.11.jar".to_string(),
            validated_at: "2026-12-08T00:00:00Z".to_string(),
            java_override: None,
            versions_rail_width: Some(236),
            sidebar_width: None,
        };
        save_settings(&path, &s).unwrap();

        let loaded = load_settings(&path).expect("settings should load after save");
        assert_eq!(loaded.server_dir, PathBuf::from("C:/servers/round-trip"));
        assert_eq!(loaded.jar_name, "paper-1.21.11.jar");
        assert_eq!(loaded.validated_at, "2026-12-08T00:00:00Z");
        assert_eq!(loaded, s);
    }

    #[test]
    fn app_settings_round_trip_keeps_java_override() {
        let tmp = tempfile::tempdir().unwrap();
        let path = settings_path(tmp.path());

        // save with Some(17) → load → Some(17)
        let mut s = AppSettings {
            server_dir: PathBuf::from("C:/servers/java-override"),
            jar_name: "server.jar".to_string(),
            validated_at: "2026-12-09T00:00:00Z".to_string(),
            java_override: Some(17),
            versions_rail_width: None,
            sidebar_width: None,
        };
        save_settings(&path, &s).unwrap();
        assert_eq!(
            load_settings(&path)
                .expect("settings should load")
                .java_override,
            Some(17)
        );

        // An old file without the key → None (serde default), other fields intact.
        std::fs::write(
            &path,
            "server_dir = \"C:/servers/old\"\njar_name = \"old.jar\"\n\
             validated_at = \"2026-01-01T00:00:00Z\"\n",
        )
        .unwrap();
        let old = load_settings(&path).expect("old settings should load");
        assert_eq!(old.java_override, None);
        assert_eq!(old.versions_rail_width, None);
        assert_eq!(old.sidebar_width, None);
        assert_eq!(old.jar_name, "old.jar");

        // Load → modify → save preserves the override.
        s.java_override = Some(21);
        save_settings(&path, &s).unwrap();
        assert_eq!(load_settings(&path).unwrap().java_override, Some(21));
    }

    #[test]
    fn load_settings_missing_file_returns_none() {
        let tmp = tempfile::tempdir().unwrap();
        let path = settings_path(tmp.path());
        assert!(!path.exists());
        assert!(load_settings(&path).is_none());
    }

    #[test]
    fn load_settings_malformed_toml_returns_none() {
        let tmp = tempfile::tempdir().unwrap();
        let path = settings_path(tmp.path());
        std::fs::write(&path, "this is { not valid toml").unwrap();
        assert!(load_settings(&path).is_none());
        // valid TOML but wrong shape / missing fields also yields None, no panic
        std::fs::write(&path, "server_dir = 42\n").unwrap();
        assert!(load_settings(&path).is_none());
        std::fs::write(&path, "server_dir = \"C:/s\"\n").unwrap();
        assert!(load_settings(&path).is_none());
    }

    #[test]
    fn apply_settings_touches_only_server_dir_and_jar_name() {
        let mut cfg = Config::parse_toml(MINIMAL, Path::new("C:/base")).unwrap();
        let java_args_before = cfg.java_args.clone();
        let drain_before = cfg.drain_command.clone();
        let kick_before = cfg.maintenance_kick_message.clone();

        cfg.apply_settings(&AppSettings {
            server_dir: PathBuf::from("C:/servers/new-choice"),
            jar_name: "custom.jar".to_string(),
            validated_at: "2026-12-08T00:00:00Z".to_string(),
            java_override: None,
            versions_rail_width: None,
            sidebar_width: None,
        });

        // changed:
        assert_eq!(cfg.server_dir, PathBuf::from("C:/servers/new-choice"));
        assert_eq!(cfg.jar_name, "custom.jar");
        // untouched:
        assert_eq!(cfg.java_args, java_args_before);
        assert_eq!(cfg.drain_command, drain_before);
        assert_eq!(cfg.maintenance_kick_message, kick_before);
        assert_eq!(cfg.java_args, vec!["-Xms1G", "-Xmx3G"]);
        assert_eq!(cfg.drain_command, "");
        assert!(cfg.maintenance_kick_message.is_empty());
    }

    #[test]
    fn with_defaults_uses_repo_defaults() {
        let cfg = Config::with_defaults(
            PathBuf::from("C:/servers/defaults"),
            "server.jar".to_string(),
        );
        assert_eq!(cfg.java_args, vec!["-Xms1G", "-Xmx3G"]);
        assert_eq!(cfg.jar_name, "server.jar");
        assert_eq!(cfg.server_dir, PathBuf::from("C:/servers/defaults"));
        assert_eq!(cfg.java_bin, "java");
        // config_dir = parent of server_dir
        assert_eq!(cfg.config_dir, PathBuf::from("C:/servers"));
    }

    #[test]
    fn apply_settings_never_writes_supervisor_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("supervisor.toml");
        let fixture = MINIMAL.to_string();
        std::fs::write(&cfg_path, fixture.as_bytes()).unwrap();
        let before = std::fs::read(&cfg_path).unwrap();

        let mut cfg = Config::parse_toml(&fixture, tmp.path()).unwrap();
        cfg.apply_settings(&AppSettings {
            server_dir: PathBuf::from("C:/servers/overlay"),
            jar_name: "overlay.jar".to_string(),
            validated_at: "2026-12-08T00:00:00Z".to_string(),
            java_override: None,
            versions_rail_width: None,
            sidebar_width: None,
        });

        let after = std::fs::read(&cfg_path).unwrap();
        assert_eq!(
            before, after,
            "apply_settings must leave supervisor.toml bytes unchanged"
        );
        // sanity: the overlay itself was applied
        assert_eq!(cfg.server_dir, PathBuf::from("C:/servers/overlay"));
        assert_eq!(cfg.jar_name, "overlay.jar");
    }

    #[test]
    fn config_search_walks_up_from_the_exe_directory() {
        // Layout: root/supervisor.toml + root/target/release/ (the exe).
        // Double-clicking the exe makes cwd = target/release; the ancestor
        // walk must still find the project root's config.
        let root = tempfile::tempdir().unwrap();
        let exe_dir = root.path().join("target").join("release");
        std::fs::create_dir_all(&exe_dir).unwrap();
        let cfg_path = root.path().join("supervisor.toml");
        std::fs::write(
            &cfg_path,
            "server_dir = \"C:/servers/x\"\njar_name = \"server.jar\"\n",
        )
        .unwrap();

        let found = find_config_in(Some(&exe_dir), Some(&exe_dir), None);
        assert_eq!(found.as_deref(), Some(cfg_path.as_path()));
    }

    #[test]
    fn config_search_prefers_the_current_directory() {
        let cwd = tempfile::tempdir().unwrap();
        let exe = tempfile::tempdir().unwrap();
        std::fs::write(cwd.path().join("supervisor.toml"), "x = 1").unwrap();
        std::fs::write(exe.path().join("supervisor.toml"), "x = 2").unwrap();

        assert_eq!(
            find_config_in(Some(cwd.path()), Some(exe.path()), None),
            Some(cwd.path().join("supervisor.toml"))
        );
    }

    #[test]
    fn config_search_returns_none_when_nothing_exists() {
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            find_config_in(Some(empty.path()), Some(empty.path()), None),
            None
        );
    }

    #[test]
    fn config_search_falls_back_to_the_installed_appdata_home() {
        let empty = tempfile::tempdir().unwrap();
        let appdata = tempfile::tempdir().unwrap();
        let home = appdata.path().join("MC-Supervisor");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("supervisor.toml"), "x = 1").unwrap();

        assert_eq!(
            find_config_in(Some(empty.path()), Some(empty.path()), Some(appdata.path())),
            Some(home.join("supervisor.toml")),
            "the installer's config home is searched last"
        );
    }

    #[test]
    fn config_search_never_lets_appdata_shadow_a_local_config() {
        let cwd = tempfile::tempdir().unwrap();
        std::fs::write(cwd.path().join("supervisor.toml"), "x = 1").unwrap();
        let appdata = tempfile::tempdir().unwrap();
        let home = appdata.path().join("MC-Supervisor");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("supervisor.toml"), "x = 2").unwrap();

        assert_eq!(
            find_config_in(Some(cwd.path()), Some(cwd.path()), Some(appdata.path())),
            Some(cwd.path().join("supervisor.toml")),
            "a dev or portable config always wins over the install"
        );
    }

    // -- playit agent resolution (bounded batch) ---------------------------

    #[test]
    fn playit_auto_detects_the_agent_inside_the_server_dir() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::with_defaults(dir.path().to_path_buf(), "server.jar".into());
        assert_eq!(cfg.playit_command, "", "default = auto-detect");
        assert!(cfg.playit_args.is_empty());
        assert_eq!(cfg.resolved_playit_command(), None, "nothing to detect yet");

        let name = if cfg!(windows) {
            "playit.exe"
        } else {
            "playit"
        };
        std::fs::write(dir.path().join(name), "").unwrap();
        assert_eq!(cfg.resolved_playit_command(), Some(dir.path().join(name)));
    }

    #[test]
    fn playit_explicit_command_wins_and_relative_paths_resolve_against_server_dir() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::with_defaults(dir.path().to_path_buf(), "server.jar".into());

        cfg.playit_command = "bin/playit".to_string();
        assert_eq!(
            cfg.resolved_playit_command(),
            Some(dir.path().join("bin/playit")),
            "relative → server_dir"
        );

        let elsewhere = dir.path().join("tools").join("playit-elsewhere.exe");
        cfg.playit_command = elsewhere.to_string_lossy().into_owned();
        assert_eq!(cfg.resolved_playit_command(), Some(elsewhere));
    }

    #[test]
    fn playit_keys_parse_from_toml() {
        let text = r#"
            server_dir = "C:/servers/test"
            jar_name = "server.jar"
            playit_command = "C:/tools/playit.exe"
            playit_args = ["--secret", "x"]
        "#;
        let cfg = Config::parse_toml(text, std::path::Path::new("C:/cfg")).unwrap();
        assert_eq!(cfg.playit_command, "C:/tools/playit.exe");
        assert_eq!(
            cfg.playit_args,
            vec!["--secret".to_string(), "x".to_string()]
        );
    }

    // -- Workspace-aware paths (Projects Hub, slice A) ---------------------

    #[test]
    fn legacy_paths_stay_under_config_dir_without_a_workspace() {
        let cfg = Config::parse_toml(MINIMAL, Path::new("C:/base")).unwrap();
        assert!(cfg.workspace_root.is_none());
        assert_eq!(cfg.cache_root(), PathBuf::from("C:/base/cache/jars"));
        assert_eq!(cfg.runtimes_root(), PathBuf::from("C:/base/runtimes"));
        assert_eq!(cfg.tools_dir(), None);
        assert_eq!(cfg.backups_dir(), PathBuf::from("C:/base/updates/backups"));
        assert!(cfg.playit_enabled, "hand-written configs keep the agent on");
    }

    #[test]
    fn workspace_paths_route_to_the_shared_root() {
        let mut cfg = Config::parse_toml(MINIMAL, Path::new("C:/base")).unwrap();
        cfg.workspace_root = Some(PathBuf::from("C:/ws"));
        cfg.workspace_slug = Some("pvp-test".into());
        assert_eq!(cfg.cache_root(), PathBuf::from("C:/ws/cache/jars"));
        assert_eq!(cfg.runtimes_root(), PathBuf::from("C:/ws/runtimes"));
        assert_eq!(cfg.tools_dir(), Some(PathBuf::from("C:/ws/tools")));
        assert_eq!(cfg.backups_dir(), PathBuf::from("C:/ws/backups/pvp-test"));
    }

    #[test]
    fn playit_falls_back_to_the_shared_workspace_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let tools = ws.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let name = if cfg!(windows) {
            "playit.exe"
        } else {
            "playit"
        };
        let shared = tools.join(name);

        let mut cfg = Config::with_defaults(tmp.path().join("server"), "server.jar".into());
        cfg.workspace_root = Some(ws.clone());
        assert_eq!(cfg.resolved_playit_command(), None, "nothing installed yet");

        std::fs::write(&shared, "").unwrap();
        assert_eq!(cfg.resolved_playit_command(), Some(shared));

        cfg.playit_enabled = false;
        assert_eq!(
            cfg.resolved_playit_command(),
            None,
            "an entry can opt out of the tunnel"
        );
    }
}
