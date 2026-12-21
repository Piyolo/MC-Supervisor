//! Server software catalog and multi-engine build sources.
//!
//! Every engine is addressed by its stable key (the same string stored in
//! [`crate::versions::Target::project`], pipeline sidecars and
//! [`crate::workspace::ServerEntry::engine`]). `paper` keeps the legacy
//! default so older workspaces keep working unchanged.

use crate::versions::{Build, BuildSource, Channel, VersionGroup};
use anyhow::{bail, Context, Result};
use std::time::Duration;

/// One selectable server engine in the Software panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineInfo {
    pub key: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub summary: &'static str,
    pub notes: &'static [&'static str],
    /// Direct server jars can be downloaded, verified and launched by the
    /// supervisor. Installer-based engines still list their published
    /// versions/builds for planning.
    pub installable: bool,
    /// Content folders this engine loads (content tab always shows all
    /// four; the Software panel highlights the relevant ones).
    pub content: &'static [&'static str],
}

pub const CATEGORY_VANILLA: &str = "Vanilla / Snapshot";
pub const CATEGORY_PLUGIN: &str = "Plugin Engines";
pub const CATEGORY_MODDED: &str = "Modded Engines";
pub const CATEGORY_HYBRID: &str = "Modpack / Hybrid";

pub const ENGINES: &[EngineInfo] = &[
    EngineInfo {
        key: "vanilla",
        name: "Vanilla",
        category: CATEGORY_VANILLA,
        summary: "Official Mojang release server",
        notes: &[
            "Supports resource packs and data packs only",
            "No plugins or mods",
        ],
        installable: true,
        content: &["resourcepacks", "datapacks"],
    },
    EngineInfo {
        key: "snapshot",
        name: "Snapshot",
        category: CATEGORY_VANILLA,
        summary: "Official Mojang snapshot server",
        notes: &[
            "Experimental features; worlds may not upgrade cleanly",
            "Supports resource packs and data packs only",
        ],
        installable: true,
        content: &["resourcepacks", "datapacks"],
    },
    EngineInfo {
        key: "paper",
        name: "Paper",
        category: CATEGORY_PLUGIN,
        summary: "High-performance Bukkit/Spigot-compatible server",
        notes: &[
            "Bukkit/Spigot plugins (.jar)",
            "Best plugin ecosystem compatibility",
        ],
        installable: true,
        content: &["plugins"],
    },
    EngineInfo {
        key: "spigot",
        name: "Spigot",
        category: CATEGORY_PLUGIN,
        summary: "Classic Bukkit server",
        notes: &[
            "Bukkit/Spigot plugins (.jar)",
            "Older versions may not publish a direct server jar",
        ],
        installable: true,
        content: &["plugins"],
    },
    EngineInfo {
        key: "purpur",
        name: "Purpur",
        category: CATEGORY_PLUGIN,
        summary: "Paper fork with extra gameplay options",
        notes: &[
            "Drop-in Paper/Bukkit plugin compatibility",
            "Builds tracked per Minecraft version",
        ],
        installable: true,
        content: &["plugins"],
    },
    EngineInfo {
        key: "fabric",
        name: "Fabric",
        category: CATEGORY_MODDED,
        summary: "Lightweight mod loader",
        notes: &[
            "Server + client mods (.jar) in /mods",
            "Pick a Fabric loader build per Minecraft version",
        ],
        installable: true,
        content: &["mods"],
    },
    EngineInfo {
        key: "quilt",
        name: "Quilt",
        category: CATEGORY_MODDED,
        summary: "Community mod loader compatible with Fabric mods",
        notes: &[
            "Server + client mods (.jar) in /mods",
            "Quilt publishes loader versions per Minecraft version",
        ],
        installable: true,
        content: &["mods"],
    },
    EngineInfo {
        key: "neoforge",
        name: "NeoForge",
        category: CATEGORY_MODDED,
        summary: "Modern mod loader for recent Minecraft versions",
        notes: &[
            "Server + client mods (.jar) in /mods",
            "Build versions map to their Minecraft version",
        ],
        installable: true,
        content: &["mods"],
    },
    EngineInfo {
        key: "forge",
        name: "Forge",
        category: CATEGORY_MODDED,
        summary: "Long-running modding platform",
        notes: &[
            "Server + client mods (.jar) in /mods",
            "Build versions map to their Minecraft version",
        ],
        installable: true,
        content: &["mods"],
    },
    EngineInfo {
        key: "modrinth",
        name: "Modrinth",
        category: CATEGORY_HYBRID,
        summary: "Modrinth modpacks for the selected Minecraft version",
        notes: &[
            "Lists popular modpacks compatible with each version",
            "Modpack setup uses the pack's own loader and mods",
        ],
        installable: true,
        content: &["mods", "resourcepacks", "datapacks"],
    },
    EngineInfo {
        key: "arclight",
        name: "Arclight",
        category: CATEGORY_HYBRID,
        summary: "Hybrid server: Bukkit plugins on Forge/NeoForge",
        notes: &[
            "Bukkit plugins (.jar) in /plugins",
            "Mods (.jar) in /mods",
        ],
        installable: true,
        content: &["plugins", "mods"],
    },
];

/// Catalog entry for `key`, falling back to Paper for unknown/legacy values.
pub fn info(key: &str) -> &'static EngineInfo {
    ENGINES
        .iter()
        .find(|e| e.key.eq_ignore_ascii_case(key.trim()))
        .unwrap_or(&ENGINES[2])
}

pub fn is_known(key: &str) -> bool {
    ENGINES.iter().any(|e| e.key.eq_ignore_ascii_case(key.trim()))
}

/// Normalized engine key; unknown keys become `paper`.
pub fn normalize(key: &str) -> String {
    info(key).key.to_string()
}

/// Display name for an engine key.
pub fn label(key: &str) -> &'static str {
    info(key).name
}

/// Java major an engine needs for `mc`.
pub fn required_java(engine: &str, mc: &str) -> u32 {
    let base = crate::java::required_java(mc);
    match normalize(engine).as_str() {
        // NeoForge 1.20.2+ requires Java 17; 1.20.5+ requires 21 (already
        // covered by the shared MC mapping). Forge 1.21+ requires Java 21.
        "neoforge" | "forge" => base.max(17),
        _ => base,
    }
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .user_agent("MC-Supervisor (+local)")
        .build()
        .context("failed to build HTTP client")
}

fn http_client(client: &reqwest::Client, url: &str) -> reqwest::RequestBuilder {
    client.get(url).header("Accept", "application/json")
}

async fn get_text(client: &reqwest::Client, url: &str) -> Result<String> {
    let resp = http_client(client, url)
        .send()
        .await
        .with_context(|| format!("request failed: {url}"))?;
    if !resp.status().is_success() {
        bail!("request returned {} for {url}", resp.status());
    }
    resp.text().await.context("could not read response body")
}

async fn get_json(client: &reqwest::Client, url: &str) -> Result<serde_json::Value> {
    let resp = http_client(client, url)
        .send()
        .await
        .with_context(|| format!("request failed: {url}"))?;
    if !resp.status().is_success() {
        bail!("request returned {} for {url}", resp.status());
    }
    resp.json().await.context("invalid JSON response")
}

/// Multi-engine build source. `engine` is a catalog key.
pub struct EngineSource {
    client: reqwest::Client,
    engine: &'static EngineInfo,
}

impl EngineSource {
    pub fn new(engine: &str) -> Result<Self> {
        Ok(Self {
            client: client()?,
            engine: info(engine),
        })
    }

    fn key(&self) -> &'static str {
        self.engine.key
    }

    async fn paper_versions(&self) -> Result<Vec<VersionGroup>> {
        let url = format!("https://fill.papermc.io/v3/projects/{}", self.key());
        crate::versions::parse_versions(&get_json(&self.client, &url).await?)
    }

    async fn paper_builds(&self, mc: &str) -> Result<Vec<Build>> {
        let url = format!(
            "https://fill.papermc.io/v3/projects/{}/versions/{mc}/builds",
            self.key()
        );
        crate::versions::parse_builds(&get_json(&self.client, &url).await?)
    }

    async fn purpur_versions(&self) -> Result<Vec<VersionGroup>> {
        let json = get_json(&self.client, "https://api.purpurmc.org/v2/purpur").await?;
        let mut versions: Vec<String> = json
            .get("versions")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        versions.sort_by(|a, b| version_key(b).cmp(&version_key(a)));
        Ok(group_versions(versions))
    }

    async fn purpur_builds(&self, mc: &str) -> Result<Vec<Build>> {
        let url = format!("https://api.purpurmc.org/v2/purpur/{mc}");
        let json = get_json(&self.client, &url).await?;
        let all = json
            .get("builds")
            .and_then(|b| b.get("all"))
            .and_then(|a| a.as_array())
            .cloned()
            .unwrap_or_default();
        let mut builds: Vec<Build> = all
            .iter()
            .filter_map(|v| {
                let raw = v.as_str()?;
                let id = raw.parse::<u64>().ok()?;
                Some(Build {
                    id,
                    channel: Channel::Stable,
                    published: String::new(),
                    sha256: String::new(),
                    size: 0,
                    url: format!("https://api.purpurmc.org/v2/purpur/{mc}/{id}/download"),
                    version: id.to_string(),
                })
            })
            .collect();
        builds.sort_by_key(|b| std::cmp::Reverse(b.id));
        Ok(builds)
    }

    async fn mojang_manifest(&self) -> Result<serde_json::Value> {
        get_json(
            &self.client,
            "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        )
        .await
    }

    async fn mojang_versions(&self, snapshot: bool) -> Result<Vec<VersionGroup>> {
        let json = self.mojang_manifest().await?;
        let wanted = if snapshot { "snapshot" } else { "release" };
        let mut versions: Vec<String> = json
            .get("versions")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter(|v| v.get("type").and_then(|t| t.as_str()) == Some(wanted))
                    .filter_map(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if versions.is_empty() {
            bail!("Mojang version manifest had no {wanted} versions");
        }
        versions.truncate(120);
        Ok(group_versions(versions))
    }

    async fn mojang_builds(&self, mc: &str, snapshot: bool) -> Result<Vec<Build>> {
        let manifest = self.mojang_manifest().await?;
        let wanted = if snapshot { "snapshot" } else { "release" };
        let entry = manifest
            .get("versions")
            .and_then(|v| v.as_array())
            .and_then(|a| {
                a.iter()
                    .find(|v| v.get("id").and_then(|i| i.as_str()) == Some(mc))
            })
            .context("version not found in the Mojang manifest")?;
        let kind = entry.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if !wanted.is_empty() && kind != wanted {
            // The manifest is authoritative: a release id is not a snapshot.
            if snapshot && kind != "snapshot" {
                bail!("{mc} is not a snapshot version");
            }
            if !snapshot && kind != "release" {
                bail!("{mc} is a snapshot, not a release version");
            }
        }
        let meta_url = entry
            .get("url")
            .and_then(|u| u.as_str())
            .context("manifest entry has no metadata url")?;
        let published = entry
            .get("releaseTime")
            .and_then(|t| t.as_str())
            .unwrap_or_default()
            .to_string();
        let meta = get_json(&self.client, meta_url).await?;
        let server = meta
            .get("downloads")
            .and_then(|d| d.get("server"))
            .context("this version has no server download")?;
        let url = server
            .get("url")
            .and_then(|u| u.as_str())
            .context("server download has no url")?;
        Ok(vec![Build {
            id: 1,
            channel: Channel::Stable,
            published,
            sha256: String::new(),
            size: server.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
            url: url.to_string(),
            version: mc.to_string(),
        }])
    }

    async fn spigot_versions(&self) -> Result<Vec<VersionGroup>> {
        self.mojang_versions(false).await
    }

    async fn spigot_builds(&self, mc: &str) -> Result<Vec<Build>> {
        Ok(vec![Build {
            id: 1,
            channel: Channel::Stable,
            published: String::new(),
            sha256: String::new(),
            size: 0,
            url: format!("https://download.getbukkit.org/spigot/spigot-{mc}.jar"),
            version: mc.to_string(),
        }])
    }

    async fn fabric_versions(&self) -> Result<Vec<VersionGroup>> {
        let json =
            get_json(&self.client, "https://meta.fabricmc.net/v2/versions/game").await?;
        let versions: Vec<String> = json
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|v| v.get("stable").and_then(|s| s.as_bool()).unwrap_or(true))
                    .filter_map(|v| v.get("version").and_then(|s| s.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Ok(group_versions(versions))
    }

    async fn fabric_builds(&self, mc: &str) -> Result<Vec<Build>> {
        let url = format!("https://meta.fabricmc.net/v2/versions/loader/{mc}");
        let json = get_json(&self.client, &url).await?;
        let mut builds = Vec::new();
        if let Some(arr) = json.as_array() {
            for entry in arr {
                let Some(loader) = entry.get("loader") else {
                    continue;
                };
                let Some(ver) = loader.get("version").and_then(|v| v.as_str()) else {
                    continue;
                };
                let stable = loader
                    .get("stable")
                    .and_then(|s| s.as_bool())
                    .unwrap_or(false);
                builds.push(Build {
                    id: version_hash(ver),
                    channel: if stable { Channel::Stable } else { Channel::Beta },
                    published: String::new(),
                    sha256: String::new(),
                    size: 0,
                    url: format!(
                        "https://meta.fabricmc.net/v2/versions/loader/{mc}/{ver}/1.0.1/server/jar"
                    ),
                    version: ver.to_string(),
                });
            }
        }
        Ok(builds)
    }

    async fn quilt_versions(&self) -> Result<Vec<VersionGroup>> {
        let json =
            get_json(&self.client, "https://meta.quiltmc.org/v3/versions/game").await?;
        let versions: Vec<String> = json
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|v| v.get("stable").and_then(|s| s.as_bool()).unwrap_or(true))
                    .filter_map(|v| v.get("version").and_then(|s| s.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Ok(group_versions(versions))
    }

    async fn quilt_builds(&self, mc: &str) -> Result<Vec<Build>> {
        let url = format!("https://meta.quiltmc.org/v3/versions/loader/{mc}");
        let json = get_json(&self.client, &url).await?;
        let mut builds = Vec::new();
        if let Some(arr) = json.as_array() {
            for entry in arr {
                let Some(loader) = entry.get("loader") else {
                    continue;
                };
                let Some(ver) = loader.get("version").and_then(|v| v.as_str()) else {
                    continue;
                };
                let stable = !ver.contains("beta") && !ver.contains("rc");
                builds.push(Build {
                    id: version_hash(ver),
                    channel: if stable { Channel::Stable } else { Channel::Beta },
                    published: String::new(),
                    sha256: String::new(),
                    size: 0,
                    url: String::new(),
                    version: ver.to_string(),
                });
            }
        }
        Ok(builds)
    }

    async fn neoforge_versions(&self) -> Result<Vec<VersionGroup>> {
        let json = get_json(
            &self.client,
            "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge",
        )
        .await?;
        let mut mcs: Vec<String> = json
            .get("versions")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .filter_map(neoforge_mc)
                    .collect()
            })
            .unwrap_or_default();
        mcs.sort_by(|a, b| version_key(b).cmp(&version_key(a)));
        mcs.dedup();
        Ok(group_versions(mcs))
    }

    async fn neoforge_builds(&self, mc: &str) -> Result<Vec<Build>> {
        let json = get_json(
            &self.client,
            "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge",
        )
        .await?;
        let mut builds = Vec::new();
        if let Some(arr) = json.get("versions").and_then(|v| v.as_array()) {
            for raw in arr.iter().filter_map(|v| v.as_str()) {
                if neoforge_mc(raw).as_deref() != Some(mc) {
                    continue;
                }
                builds.push(Build {
                    id: version_hash(raw),
                    channel: if raw.contains("beta") {
                        Channel::Beta
                    } else {
                        Channel::Stable
                    },
                    published: String::new(),
                    sha256: String::new(),
                    size: 0,
                    url: String::new(),
                    version: raw.to_string(),
                });
            }
        }
        builds.reverse();
        Ok(builds)
    }

    async fn forge_metadata(&self) -> Result<Vec<String>> {
        let xml = get_text(
            &self.client,
            "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
        )
        .await?;
        Ok(xml_versions(&xml))
    }

    async fn forge_versions(&self) -> Result<Vec<VersionGroup>> {
        let mut mcs: Vec<String> = self
            .forge_metadata()
            .await?
            .iter()
            .filter_map(|v| forge_mc(v))
            .collect();
        mcs.sort_by(|a, b| version_key(b).cmp(&version_key(a)));
        mcs.dedup();
        Ok(group_versions(mcs))
    }

    async fn forge_builds(&self, mc: &str) -> Result<Vec<Build>> {
        let mut builds: Vec<Build> = self
            .forge_metadata()
            .await?
            .iter()
            .filter(|raw| forge_mc(raw).as_deref() == Some(mc))
            .map(|raw| Build {
                id: version_hash(raw),
                channel: Channel::Stable,
                published: String::new(),
                sha256: String::new(),
                size: 0,
                url: String::new(),
                version: raw.clone(),
            })
            .collect();
        builds.reverse();
        Ok(builds)
    }

    async fn arclight_releases(&self) -> Result<Vec<ArclightAsset>> {
        let json = get_json(
            &self.client,
            "https://api.github.com/repos/IzzelAliz/Arclight/releases?per_page=100",
        )
        .await?;
        let mut out = Vec::new();
        if let Some(releases) = json.as_array() {
            for rel in releases {
                let published = rel
                    .get("published_at")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let Some(assets) = rel.get("assets").and_then(|a| a.as_array()) else {
                    continue;
                };
                for asset in assets {
                    let Some(name) = asset.get("name").and_then(|n| n.as_str()) else {
                        continue;
                    };
                    let Some((mc, _loader)) = arclight_name(name) else {
                        continue;
                    };
                    let Some(url) = asset.get("browser_download_url").and_then(|u| u.as_str())
                    else {
                        continue;
                    };
                    let sha256 = asset
                        .get("digest")
                        .and_then(|d| d.as_str())
                        .and_then(|d| d.strip_prefix("sha256:"))
                        .unwrap_or_default()
                        .to_string();
                    out.push(ArclightAsset {
                        mc,
                        name: name.to_string(),
                        url: url.to_string(),
                        published: published.clone(),
                        sha256,
                        size: asset.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
                    });
                }
            }
        }
        Ok(out)
    }

    async fn arclight_versions(&self) -> Result<Vec<VersionGroup>> {
        let mut mcs: Vec<String> = self
            .arclight_releases()
            .await?
            .into_iter()
            .map(|a| a.mc)
            .collect();
        mcs.sort_by(|a, b| version_key(b).cmp(&version_key(a)));
        mcs.dedup();
        if mcs.is_empty() {
            bail!("no Arclight releases were found");
        }
        Ok(group_versions(mcs))
    }

    async fn arclight_builds(&self, mc: &str) -> Result<Vec<Build>> {
        Ok(self
            .arclight_releases()
            .await?
            .into_iter()
            .filter(|a| a.mc == mc)
            .map(|a| Build {
                id: version_hash(&a.name),
                channel: Channel::Stable,
                published: a.published,
                sha256: a.sha256,
                size: a.size,
                url: a.url,
                version: a.name,
            })
            .collect())
    }

    async fn modrinth_versions(&self) -> Result<Vec<VersionGroup>> {
        self.mojang_versions(false).await
    }

    async fn modrinth_builds(&self, mc: &str) -> Result<Vec<Build>> {
        let facets = format!(r#"[["project_type:modpack"],["versions:{mc}"]]"#);
        let query = format!(
            "https://api.modrinth.com/v2/search?facets={}&limit=12&index=downloads",
            urlencode(&facets)
        );
        let json = get_json(&self.client, &query).await?;
        let mut builds = Vec::new();
        let Some(hits) = json.get("hits").and_then(|h| h.as_array()) else {
            return Ok(builds);
        };
        for hit in hits {
            let Some(project_id) = hit.get("project_id").and_then(|v| v.as_str()) else {
                continue;
            };
            // The search hit's `latest_version` may target another Minecraft
            // version; resolve the project's version list and pick the newest
            // release that actually supports `mc`.
            let versions_url =
                format!("https://api.modrinth.com/v2/project/{project_id}/version");
            let Ok(versions) = get_json(&self.client, &versions_url).await else {
                continue;
            };
            let Some(entry) = modrinth_match(&versions, mc) else {
                continue;
            };
            let published = entry
                .get("date_published")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let version_type = entry
                .get("version_type")
                .and_then(|v| v.as_str())
                .unwrap_or("release");
            let Some(version_id) = entry.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let files = entry
                .get("files")
                .and_then(|f| f.as_array())
                .cloned()
                .unwrap_or_default();
            let Some(file) = modrinth_primary_file(&files) else {
                continue;
            };
            let Some(url) = file.get("url").and_then(|v| v.as_str()) else {
                continue;
            };
            let filename = file
                .get("filename")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if !filename.ends_with(".mrpack") {
                continue;
            }
            let sha256 = file
                .get("hashes")
                .and_then(|h| h.get("sha256"))
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let size = file.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
            builds.push(Build {
                id: version_hash(&format!("{project_id}:{version_id}")),
                channel: if version_type == "beta" {
                    Channel::Beta
                } else if version_type == "alpha" {
                    Channel::Alpha
                } else {
                    Channel::Stable
                },
                published,
                sha256,
                size,
                url: url.to_string(),
                version: version_id.to_string(),
            });
        }
        Ok(builds)
    }

    pub async fn modrinth_version_file(&self, version_id: &str) -> Result<(String, String)> {
        let json = get_json(
            &self.client,
            &format!("https://api.modrinth.com/v2/version/{version_id}"),
        )
        .await?;
        let files = json
            .get("files")
            .and_then(|f| f.as_array())
            .cloned()
            .unwrap_or_default();
        let file = modrinth_primary_file(&files).context("Modrinth version has no files")?;
        let url = file
            .get("url")
            .and_then(|v| v.as_str())
            .context("Modrinth file has no url")?
            .to_string();
        let sha256 = file
            .get("hashes")
            .and_then(|h| h.get("sha256"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        Ok((url, sha256))
    }
}

/// Newest Modrinth version entry that lists `mc` in `game_versions`,
/// preferring a release over beta/alpha entries.
fn modrinth_match<'a>(versions: &'a serde_json::Value, mc: &str) -> Option<&'a serde_json::Value> {
    let arr = versions.as_array()?;
    let matches = |v: &&serde_json::Value| {
        v.get("game_versions")
            .and_then(|g| g.as_array())
            .is_some_and(|gs| gs.iter().any(|g| g.as_str() == Some(mc)))
    };
    let candidates: Vec<&'a serde_json::Value> = arr.iter().filter(matches).collect();
    candidates
        .iter()
        .find(|v| {
            v.get("version_type").and_then(|t| t.as_str()) == Some("release")
        })
        .copied()
        .or_else(|| candidates.first().copied())
}

fn modrinth_primary_file<'a>(
    files: &'a [serde_json::Value],
) -> Option<&'a serde_json::Value> {
    files
        .iter()
        .find(|f| f.get("primary").and_then(|p| p.as_bool()) == Some(true))
        .or_else(|| {
            files.iter().find(|f| {
                f.get("filename")
                    .and_then(|n| n.as_str())
                    .is_some_and(|n| n.ends_with(".mrpack"))
            })
        })
        .or_else(|| files.first())

}

struct ArclightAsset {
    mc: String,
    name: String,
    url: String,
    published: String,
    sha256: String,
    size: u64,
}

impl BuildSource for EngineSource {
    async fn versions(&self) -> Result<Vec<VersionGroup>> {
        match self.key() {
            "vanilla" => self.mojang_versions(false).await,
            "snapshot" => self.mojang_versions(true).await,
            "paper" => self.paper_versions().await,
            "purpur" => self.purpur_versions().await,
            "spigot" => self.spigot_versions().await,
            "fabric" => self.fabric_versions().await,
            "quilt" => self.quilt_versions().await,
            "neoforge" => self.neoforge_versions().await,
            "forge" => self.forge_versions().await,
            "arclight" => self.arclight_versions().await,
            _ => self.modrinth_versions().await,
        }
    }

    async fn builds(&self, mc: &str) -> Result<Vec<Build>> {
        match self.key() {
            "vanilla" => self.mojang_builds(mc, false).await,
            "snapshot" => self.mojang_builds(mc, true).await,
            "paper" => self.paper_builds(mc).await,
            "purpur" => self.purpur_builds(mc).await,
            "spigot" => self.spigot_builds(mc).await,
            "fabric" => self.fabric_builds(mc).await,
            "quilt" => self.quilt_builds(mc).await,
            "neoforge" => self.neoforge_builds(mc).await,
            "forge" => self.forge_builds(mc).await,
            "arclight" => self.arclight_builds(mc).await,
            _ => self.modrinth_builds(mc).await,
        }
    }
}

/// Group version ids into Paper-style major buckets, newest first.
fn group_versions(versions: Vec<String>) -> Vec<VersionGroup> {
    let mut groups: Vec<VersionGroup> = Vec::new();
    for version in versions {
        let major = major_of(&version);
        match groups.iter_mut().find(|g| g.major == major) {
            Some(group) => group.versions.push(version),
            None => groups.push(VersionGroup {
                major,
                versions: vec![version],
            }),
        }
    }
    groups.sort_by(|a, b| version_key(&b.major).cmp(&version_key(&a.major)));
    groups
}

fn major_of(version: &str) -> String {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() >= 2 && parts[1].chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("{}.{}", parts[0], parts[1])
    } else {
        parts.first().copied().unwrap_or(version).to_string()
    }
}

fn version_key(version: &str) -> Vec<u64> {
    version
        .split(['.', '-', '_'])
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        })
        .collect()
}

/// Stable 63-bit hash used as a numeric build id for non-numeric schemes.
pub fn version_hash(value: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let id = hash & 0x7fff_ffff_ffff_ffff;
    if id == 0 {
        1
    } else {
        id
    }
}

fn neoforge_mc(version: &str) -> Option<String> {
    let core = version.split('-').next()?;
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    let first: u32 = parts[0].parse().ok()?;
    if first >= 26 {
        // 26.1.2.x → MC 26.1.2; 26.4.x → MC 26.4
        if parts.len() >= 3 && parts[2].chars().all(|c| c.is_ascii_digit()) {
            Some(format!("{}.{}.{}", parts[0], parts[1], parts[2]))
        } else {
            Some(format!("{}.{}", parts[0], parts[1]))
        }
    } else {
        // 20.4.237 → 1.20.4, 21.1.219 → 1.21.1, 21.11.1 → 1.21.11
        Some(format!("1.{}.{}", parts[0], parts[1]))
    }
}

fn forge_mc(version: &str) -> Option<String> {
    let (mc, rest) = version.split_once('-')?;
    if mc.is_empty() || rest.is_empty() || !mc.chars().next()?.is_ascii_digit() {
        return None;
    }
    Some(mc.to_string())
}

fn xml_versions(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<version>") {
        rest = &rest[start + "<version>".len()..];
        if let Some(end) = rest.find("</version>") {
            out.push(rest[..end].trim().to_string());
            rest = &rest[end + "</version>".len()..];
        } else {
            break;
        }
    }
    out
}

/// `arclight-<loader>-<mc>-<rest>.jar` → `(mc, loader)`.
fn arclight_name(name: &str) -> Option<(String, String)> {
    let stem = name.strip_prefix("arclight-")?.strip_suffix(".jar")?;
    let mut parts = stem.split('-');
    let loader = parts.next()?;
    let mc = parts.next()?;
    if !mc.starts_with(|c: char| c.is_ascii_digit()) || !mc.contains('.') {
        return None;
    }
    Some((mc.to_string(), loader.to_string()))
}

fn urlencode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_the_full_lineup_and_paper_fallback() {
        for key in [
            "vanilla", "snapshot", "paper", "spigot", "purpur", "fabric", "quilt", "neoforge",
            "forge", "modrinth", "arclight",
        ] {
            assert!(is_known(key), "{key} must be in the catalog");
        }
        assert_eq!(info("mystery").key, "paper");
    }

    #[test]
    fn arclight_asset_names_map_to_minecraft_versions() {
        assert_eq!(
            arclight_name("arclight-fabric-1.21.11-1.0.0-SNAPSHOT-8a57510.jar"),
            Some(("1.21.11".into(), "fabric".into()))
        );
        assert_eq!(arclight_name("not-a-jar.txt"), None);
    }

    #[test]
    fn neoforge_versions_map_to_minecraft_versions() {
        assert_eq!(neoforge_mc("20.4.237").as_deref(), Some("1.20.4"));
        assert_eq!(neoforge_mc("21.1.219").as_deref(), Some("1.21.1"));
        assert_eq!(neoforge_mc("26.4.1.3-beta").as_deref(), Some("26.4.1"));
    }

    #[test]
    fn forge_maven_entries_split_into_mc_and_build() {
        assert_eq!(forge_mc("1.21-51.0.33").as_deref(), Some("1.21"));
        assert_eq!(forge_mc("built-by-maven"), None);
    }

    #[test]
    fn version_hash_is_stable_and_nonzero() {
        assert_eq!(version_hash("1.2.3"), version_hash("1.2.3"));
        assert_ne!(version_hash("a"), 0);
        assert_ne!(version_hash("a"), version_hash("b"));
    }

    #[test]
    fn groups_versions_newest_first_by_major() {
        let groups = group_versions(vec![
            "1.21.4".into(),
            "26.1".into(),
            "1.21.11".into(),
        ]);
        assert_eq!(groups[0].major, "26.1");
        assert_eq!(groups[1].major, "1.21");
        assert_eq!(groups[1].versions, vec!["1.21.4", "1.21.11"]);
    }
}
