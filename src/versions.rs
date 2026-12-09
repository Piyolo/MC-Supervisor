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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    groups.sort_by(|a, b| version_key(&b.major).cmp(&version_key(&a.major)));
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
            .user_agent("mc-supervisor (+local)")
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
mod tests {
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
        }
    }
}
