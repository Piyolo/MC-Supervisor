//! Configuration loading: the single source of server-specific behaviour.
//!
//! Everything in this module comes from `supervisor.toml`. The rest of the
//! crate stays completely server-agnostic — no branding, no hardcoded
//! commands, no hardcoded messages.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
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

/// The raw shape of `supervisor.toml`.
#[derive(Debug, Deserialize)]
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

    /// Directory the config file was loaded from; used to resolve relative paths.
    #[serde(skip)]
    pub config_dir: PathBuf,
}

impl Config {
    /// Parse config text, resolving relative paths against `base_dir`.
    pub fn parse_toml(text: &str, base_dir: &Path) -> Result<Self> {
        let mut cfg: Config =
            toml::from_str(text).context("failed to parse supervisor.toml")?;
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
        if self.server_dir.is_relative() {
            self.server_dir = base_dir.join(&self.server_dir);
        }
        if self.updates_dir.is_relative() {
            self.updates_dir = base_dir.join(&self.updates_dir);
        }
    }

    /// Validate that the pointed-at server actually exists. Clear errors only —
    /// never creates or modifies a server.
    pub fn validate(&self) -> Result<()> {
        if !self.server_dir.is_dir() {
            bail!(
                "server_dir does not exist or is not a directory: {}",
                self.server_dir.display()
            );
        }
        let jar = self.server_dir.join(&self.jar_name);
        if !jar.is_file() {
            bail!(
                "jar_name '{}' not found inside server_dir: {}",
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
        self.updates_dir.join("backup")
    }
}

fn find_config() -> Result<PathBuf> {
    let candidates = [
        Some(PathBuf::from("supervisor.toml")),
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("supervisor.toml"))),
    ];
    for c in candidates.into_iter().flatten() {
        if c.exists() {
            return Ok(c);
        }
    }
    bail!(
        "supervisor.toml not found (searched current directory and the executable's \
         directory). Create one next to the binary or pass --config <path>."
    );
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
}
