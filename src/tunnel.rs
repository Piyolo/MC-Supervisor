//! Tunnel-agent (`playit.gg`) console parsing.
//!
//! The engine tags every agent line with `[playit]`; this module turns those
//! lines into a small status record the dashboard and the hub both read.

use std::path::PathBuf;
use std::time::Duration;

/// Tunnel-agent lines are tagged `[playit]` by the engine.
pub fn is_playit(text: &str) -> bool {
    text.starts_with("[playit]")
}

/// The message part of a `[playit]` line (the tag itself when absent).
pub fn playit_body(text: &str) -> &str {
    text.strip_prefix("[playit]")
        .map(str::trim_start)
        .unwrap_or(text)
}

/// Live view of the playit agent, rebuilt from its console lines. `configured`
/// is set by the shell from `Config::resolved_playit_command`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayitInfo {
    pub configured: bool,
    pub running: bool,
    /// True once the agent reported the tunnel up: a `playit connected` line
    /// or a `tunnel_count=N` summary with N ≥ 1. Latched like `address` —
    /// the tunnel exists on the playit.gg account across agent stops.
    pub connected: bool,
    /// Public tunnel hostname (or, rarely, a bare endpoint) the agent printed.
    pub address: Option<String>,
    /// Raw `ip:port` connect endpoint, kept separately as the Join Address
    /// fallback when no hostname was ever printed.
    pub connect_addr: Option<String>,
    /// Agent account-claim URL (`https://playit.gg/claim/…`) an unclaimed
    /// agent prints. Latched like `address` — once seen, the claim link stays
    /// available until the account is linked.
    pub claim_url: Option<String>,
    pub error: Option<String>,
}

impl PlayitInfo {
    /// Fold one console line into the status. Non-playit lines are ignored.
    pub fn observe(&mut self, text: &str) {
        if !is_playit(text) {
            return;
        }
        let body = playit_body(text);
        if body.starts_with("agent started") {
            self.running = true;
            self.error = None;
        } else if body.starts_with("agent stopped") {
            self.running = false;
        } else if body.starts_with("could not start") {
            self.running = false;
            self.error = Some(body.to_string());
        }
        let lower = body.to_ascii_lowercase();
        if lower.contains("playit connected") || tunnel_count_ge_one(&lower) {
            self.connected = true;
        }
        if let Some(addr) = extract_playit_address(body) {
            self.address = Some(addr);
        }
        if let Some(addr) = extract_connect_addr(body) {
            self.connect_addr = Some(addr);
        }
        if let Some(url) = extract_claim_url(body) {
            self.claim_url = Some(url);
        }
    }

    /// Best public endpoint for the Join Address badge: a tunnel hostname
    /// always wins, then the raw connect endpoint, then whatever the status
    /// chip already shows.
    pub fn best_address(&self) -> Option<&str> {
        if let Some(addr) = &self.address {
            if is_tunnel_hostname(addr) {
                return Some(addr);
            }
        }
        self.connect_addr.as_deref().or(self.address.as_deref())
    }

    /// Record the tunnel hostname resolved through the Playit API. Returns
    /// `true` when the displayed address changed.
    pub fn set_resolved_address(&mut self, address: &str) -> bool {
        let address = tidy(address.trim());
        if address.is_empty() || is_api_playit_host(&address) {
            return false;
        }
        if self.address.as_deref() == Some(address.as_str()) {
            return false;
        }
        self.address = Some(address);
        true
    }

    pub fn has_tunnel_hostname(&self) -> bool {
        self.address.as_deref().is_some_and(is_tunnel_hostname)
    }
}

/// Split a playit line into the tokens the parsers look at.
fn split_tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | '"' | '\'' | '(' | ')' | '[' | ']')
    })
    .map(|raw| raw.trim_matches(|c: char| !c.is_ascii_graphic()))
}

/// Drop a leading `key=` / `key:` field name so `connect_addr=1.2.3.4:25565`
/// is parsed as the endpoint itself. A `key:` prefix is only stripped when the
/// value is itself an endpoint (or the field is `connect_addr`), so
/// `localhost:25565` and ISO timestamps stay intact.
fn strip_key(token: &str) -> &str {
    if let Some((key, value)) = token.split_once('=') {
        if !value.is_empty()
            && !key.is_empty()
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return value;
        }
        return token;
    }
    if let Some((key, value)) = token.split_once(':') {
        if !value.is_empty()
            && !key.is_empty()
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && (looks_like_endpoint(value) || key.eq_ignore_ascii_case("connect_addr"))
        {
            return value;
        }
    }
    token
}

/// The host half of a `host` or `host:port` token (timestamps and other
/// non-endpoints fall through to the whole token).
fn host_of(token: &str) -> &str {
    let trimmed = token.trim_end_matches(['.', ',', ';', ':']);
    match trimmed.rsplit_once(':') {
        Some((host, port))
            if !port.is_empty() && port.len() <= 5 && port.chars().all(|c| c.is_ascii_digit()) =>
        {
            host
        }
        _ => trimmed,
    }
}

/// A token as it should be shown in the Join Address badge: no trailing
/// punctuation left over from the sentence it was cut out of.
fn tidy(token: &str) -> String {
    token.trim_end_matches(['.', ',', ';', ':']).to_string()
}

/// True for the playit.gg **API** host — `api.playit.gg` or any
/// `*.api.playit.gg` subdomain, with or without a `:port`. The agent prints
/// it in control-plane URLs; it is never a player tunnel endpoint, so the
/// Join Address must ignore it (it used to be captured and auto-saved as
/// the tunnel hostname because it ends in `.playit.gg`).
pub fn is_api_playit_host(host_or_addr: &str) -> bool {
    let host = host_of(host_or_addr);
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "api.playit.gg" || host.ends_with(".api.playit.gg")
}

/// True for the host half of a playit-hosted tunnel hostname: the joinmc.link
/// vanity domains, `*.playit.gg`, and the `*.ply.gg` family (which includes
/// `*.at.ply.gg` and `*.tun.ply.gg`). The playit.gg API host is excluded.
fn is_tunnel_domain(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if is_api_playit_host(&host) {
        return false;
    }
    const SUFFIXES: [&str; 3] = [".joinmc.link", ".playit.gg", ".ply.gg"];
    SUFFIXES.iter().any(|suffix| host.ends_with(suffix))
        || host == "joinmc.link"
        || host == "playit.gg"
        || host == "ply.gg"
}

/// True for an address token that is a playit-hosted hostname rather than a
/// bare `ip:port` endpoint. The Join Address badge prefers these.
pub fn is_tunnel_hostname(addr: &str) -> bool {
    is_tunnel_domain(host_of(addr))
}

/// True for a dotted-quad `ip:port` (the shape of a raw connect endpoint).
fn is_ipv4_endpoint(token: &str) -> bool {
    let host = host_of(token);
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets
            .iter()
            .all(|o| !o.is_empty() && o.len() <= 3 && o.chars().all(|c| c.is_ascii_digit()))
}

/// True for a raw IPv4 join address (`144.x.x.x` or `144.x.x.x:port`), the
/// shape older builds auto-saved as a fallback. A real tunnel hostname should
/// always supersede it.
pub fn is_raw_ip_address(addr: &str) -> bool {
    is_ipv4_endpoint(addr.trim())
}

/// Pick the Join Address to display: an operator hostname wins, except that
/// a raw IPv4 fallback yields to a resolved tunnel hostname.
pub fn preferred_join_address(saved: Option<&str>, resolved: Option<&str>) -> Option<String> {
    let saved = saved.map(str::trim).filter(|s| !s.is_empty());
    let resolved = resolved.map(str::trim).filter(|s| !s.is_empty());
    match (saved, resolved) {
        (Some(s), Some(r)) if is_raw_ip_address(s) && !is_raw_ip_address(r) => Some(r.to_string()),
        (Some(s), _) => Some(s.to_string()),
        (None, Some(r)) => Some(r.to_string()),
        (None, None) => None,
    }
}

/// A `host:port` endpoint (hostname/IPv4 + numeric port). Rejects ISO
/// timestamps such as `2026-12-08T12:26:57.87Z`, which also contain `:` and
/// digits and appear on every playit `--stdout` log line.
fn looks_like_endpoint(token: &str) -> bool {
    let Some((host, port)) = token.rsplit_once(':') else {
        return false;
    };
    if host.is_empty() || host.contains(':') {
        return false;
    }
    if port.is_empty() || port.len() > 5 || !port.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    // Dates/timestamps start with a digit and carry `-` separators.
    !(host.starts_with(|c: char| c.is_ascii_digit()) && host.contains('-'))
}

/// True for a token that is the agent's account-claim URL
/// (`https://playit.gg/claim/…`). The claim page lives on the bare
/// `playit.gg` host, so without this gate a claim line would latch the claim
/// link as the tunnel hostname.
fn is_claim_token(token: &str) -> bool {
    token.to_ascii_lowercase().contains("playit.gg/claim/")
}

/// The agent's account-claim URL (`https://playit.gg/claim/…`) from an output
/// line — the one-click link an unclaimed agent prints. Trailing sentence
/// punctuation is trimmed; the scheme is required (the agent prints a full
/// URL).
pub fn extract_claim_url(text: &str) -> Option<String> {
    let is_break =
        |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>');
    for raw in text.split(is_break) {
        let token = raw.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let lower = token.to_ascii_lowercase();
        if lower.starts_with("https://playit.gg/claim/")
            || lower.starts_with("http://playit.gg/claim/")
        {
            return Some(token.to_string());
        }
    }
    None
}

/// Best-effort tunnel address from a playit output line: a playit-hosted
/// hostname (`*.joinmc.link`, `*.playit.gg`, `*.ply.gg`) when present — no
/// keyword gate, a vanity domain is always the answer — else the endpoint
/// after an "address"/"tunnel" word. The `api.playit.gg` control-plane host
/// is never an answer.
pub fn extract_playit_address(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let wants_endpoint = lower.contains("address") || lower.contains("tunnel");
    let mut fallback = None;

    for token in split_tokens(text) {
        if is_claim_token(token) {
            continue;
        }
        let value = strip_key(strip_scheme_path(token));
        if is_api_playit_host(value) {
            continue;
        }
        if is_tunnel_domain(host_of(value)) {
            return Some(tidy(value));
        }
        if wants_endpoint && fallback.is_none() && looks_like_endpoint(value) {
            fallback = Some(tidy(value));
        }
    }
    fallback
}

/// Raw `ip:port` connect endpoint from a playit output line: an explicit
/// `connect_addr=` / `connect_addr:` field when the agent prints one, else a
/// dotted-quad endpoint next to an "address"/"tunnel" word. Kept apart from
/// [`extract_playit_address`] so a Join Address can prefer the hostname.
pub fn extract_connect_addr(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let wants_endpoint = lower.contains("address") || lower.contains("tunnel");
    let mut fallback = None;

    for token in split_tokens(text) {
        if is_claim_token(token) {
            continue;
        }
        let value = strip_key(strip_scheme_path(token));
        if is_api_playit_host(value) {
            continue;
        }
        if is_connect_field(token) && looks_like_endpoint(value) {
            return Some(tidy(value));
        }
        if wants_endpoint && fallback.is_none() && is_ipv4_endpoint(value) {
            fallback = Some(tidy(value));
        }
    }
    fallback
}

/// Drop a `scheme://` prefix and any path, so `https://host:25565/` reduces to
/// `host:25565` before the field and endpoint parsers see it.
fn strip_scheme_path(token: &str) -> &str {
    let after_scheme = match token.find("://") {
        Some(idx) => &token[idx + 3..],
        None => token,
    };
    match after_scheme.find('/') {
        Some(idx) => &after_scheme[..idx],
        None => after_scheme,
    }
}

/// True for an explicit `connect_addr=…` / `connect_addr:…` field.
fn is_connect_field(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    lower.starts_with("connect_addr=") || lower.starts_with("connect_addr:")
}

/// True when the agent's `tunnel_count=N` summary reports at least one
/// loaded tunnel — the signal that a public endpoint exists to join on.
fn tunnel_count_ge_one(lower: &str) -> bool {
    let Some(idx) = lower.find("tunnel_count=") else {
        return false;
    };
    lower[idx + "tunnel_count=".len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse::<u32>()
        .is_ok_and(|n| n >= 1)
}

// ---------------------------------------------------------------------------
// Playit API lookup
// ---------------------------------------------------------------------------
//
// The agent's `--stdout` logs report `playit connected; tunnels loaded` but
// never print the public hostname. The local agent config carries an agent
// key that can query the tunnels list; keep that key in memory only and send
// it solely to Playit's fixed API endpoint.

const PLAYIT_RUNDATA_URL: &str = "https://api.playit.gg/v1/agents/rundata";

/// Where the Playit agent stores its `playit.toml` per platform.
fn agent_secret_candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("playit_gg"));
    }
    if let Some(roaming) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(roaming).join("playit_gg"));
    }
    if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
        dirs.push(PathBuf::from(program_data).join("playit_gg"));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        dirs.push(PathBuf::from(xdg).join("playit_gg"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(
            PathBuf::from(&home)
                .join("Library")
                .join("Application Support")
                .join("playit_gg"),
        );
        dirs.push(PathBuf::from(home).join(".config").join("playit_gg"));
    }
    dirs.into_iter().map(|d| d.join("playit.toml")).collect()
}

/// Extract `secret_key` from a Playit agent `playit.toml` string.
pub fn parse_agent_secret(text: &str) -> Option<String> {
    let value: toml::Value = toml::from_str(text).ok()?;
    let key = value.get("secret_key")?.as_str()?.trim();
    (!key.is_empty()).then(|| key.to_string())
}

fn load_agent_secret() -> Option<String> {
    for path in agent_secret_candidates() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Some(secret) = parse_agent_secret(&text) {
                return Some(secret);
            }
        }
    }
    None
}

fn json_u16(value: &serde_json::Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .or_else(|| value.as_str()?.trim().parse::<u16>().ok())
}

fn tunnel_local_port(tunnel: &serde_json::Value) -> Option<u16> {
    if let Some(config) = tunnel.get("agent_config") {
        if let Some(fields) = config.get("fields") {
            if let Some(list) = fields.as_array() {
                for field in list {
                    let name = field
                        .get("name")
                        .or_else(|| field.get("key"))
                        .and_then(|v| v.as_str());
                    if name == Some("local_port") {
                        if let Some(port) = field.get("value").and_then(json_u16) {
                            return Some(port);
                        }
                    }
                }
            } else if let Some(obj) = fields.as_object() {
                if let Some(port) = obj.get("local_port").and_then(json_u16) {
                    return Some(port);
                }
            }
        }
        if let Some(port) = config.get("local_port").and_then(json_u16) {
            return Some(port);
        }
    }
    tunnel.get("local_port").and_then(json_u16)
}

/// Pick the public Minecraft Java tunnel hostname from a Playit
/// `/agents/rundata` response for `local_port`.
pub fn tunnel_address_from_rundata(json: &serde_json::Value, local_port: u16) -> Option<String> {
    if json.get("status").and_then(|v| v.as_str()) != Some("success") {
        return None;
    }
    let tunnels = json.get("data")?.get("tunnels")?.as_array()?;
    let mut best: Option<(i32, String)> = None;

    for tunnel in tunnels {
        let Some(raw_address) = tunnel.get("display_address").and_then(|v| v.as_str()) else {
            continue;
        };
        let address = tidy(raw_address.trim());
        if address.is_empty()
            || is_api_playit_host(&address)
            || address.chars().any(char::is_whitespace)
        {
            continue;
        }
        match tunnel.get("disabled_reason") {
            None | Some(serde_json::Value::Null) => {}
            Some(serde_json::Value::String(s)) if s.trim().is_empty() => {}
            Some(_) => continue,
        }
        let tunnel_type = tunnel
            .get("tunnel_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let port_type = tunnel
            .get("port_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if tunnel_type.contains("bedrock") || port_type == "udp" {
            continue;
        }
        let local = tunnel_local_port(tunnel);
        if let Some(port) = local {
            if port != local_port {
                continue;
            }
        }

        let mut score = 0;
        if local == Some(local_port) {
            score += 100;
        }
        if tunnel_type == "minecraft-java" || tunnel_type.contains("minecraft-java") {
            score += 20;
        } else if tunnel_type.contains("minecraft") {
            score += 10;
        }
        if port_type == "tcp" {
            score += 5;
        }
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, address));
        }
    }
    best.map(|(_, address)| address)
}

/// Ask Playit which public hostname belongs to this machine's Java tunnel for
/// `local_port`. Returns `None` on any missing config, network, or API error
/// so the dashboard can fall back to its existing pending/manual flow.
pub async fn fetch_tunnel_address(local_port: u16) -> Option<String> {
    let secret = load_agent_secret()?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(12))
        .user_agent("MC-Supervisor (+local)")
        .build()
        .ok()?;
    let response = client
        .post(PLAYIT_RUNDATA_URL)
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Agent-Key {secret}"),
        )
        .json(&serde_json::json!({}))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let json: serde_json::Value = response.json().await.ok()?;
    tunnel_address_from_rundata(&json, local_port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playit_body_strips_the_tag() {
        assert_eq!(playit_body("[playit] tunnel ready"), "tunnel ready");
        assert_eq!(playit_body("plain"), "plain");
    }

    #[test]
    fn playit_status_follows_agent_lifecycle_and_captures_the_address() {
        let mut info = PlayitInfo {
            configured: true,
            ..PlayitInfo::default()
        };
        info.observe("ordinary server line");
        assert!(!info.running, "non-playit lines are ignored");

        info.observe("[playit] agent started (/servers/playit.exe)");
        assert!(info.running);

        info.observe("[playit] Tunnel running on example.playit.gg:25565");
        assert_eq!(info.address.as_deref(), Some("example.playit.gg:25565"));

        info.observe("[playit] agent stopped");
        assert!(!info.running);
        assert_eq!(
            info.address.as_deref(),
            Some("example.playit.gg:25565"),
            "address survives a stop"
        );

        info.observe("[playit] could not start 'playit.exe': not found");
        assert!(!info.running);
        assert!(info.error.is_some());
    }

    #[test]
    fn connected_latches_from_the_agent_tunnel_report() {
        let mut info = PlayitInfo::default();
        info.observe("[playit] agent started (C:/tools/playit.exe)");
        assert!(!info.connected, "spawned is not connected");

        // The real `playit --stdout` line: ISO timestamp, both signals.
        info.observe(
            "[playit] 2026-12-08T12:26:57.877117821Z  INFO playitd::daemon: \
             playit connected; tunnels loaded tunnel_count=1",
        );
        assert!(info.connected);

        info.observe("[playit] agent stopped");
        assert!(info.connected, "like the address, survives a stop");

        let mut counted = PlayitInfo::default();
        counted.observe("[playit] tunnels loaded tunnel_count=2");
        assert!(counted.connected, "tunnel_count >= 1 is the live signal");

        let mut none = PlayitInfo::default();
        none.observe("[playit] tunnels loaded tunnel_count=0");
        assert!(!none.connected, "no tunnel, nothing to join on");
    }

    #[test]
    fn playit_address_extraction_handles_domains_and_endpoints() {
        assert_eq!(
            extract_playit_address("Your tunnel is at cool-name.playit.gg:25565."),
            Some("cool-name.playit.gg:25565".to_string())
        );
        assert_eq!(
            extract_playit_address("Tunnel address: 203.0.113.7:25565"),
            Some("203.0.113.7:25565".to_string())
        );
        assert_eq!(extract_playit_address("no address here"), None);
    }

    #[test]
    fn playit_stdout_log_lines_do_not_yield_timestamps_as_addresses() {
        // Every `playit --stdout` line starts with an ISO timestamp and the
        // tunnel summary contains the word "tunnel", which used to make the
        // parser report the timestamp as the tunnel address.
        let line = "2026-12-08T12:26:57.877117821Z  INFO playitd::daemon: playit connected; tunnels loaded tunnel_count=1";
        assert_eq!(extract_playit_address(line), None);
        assert_eq!(
            extract_playit_address("2026-12-08T12:26:57.8Z  INFO tunnels ready"),
            None
        );
    }

    #[test]
    fn vanity_join_domains_are_recognised_without_a_keyword() {
        // A `*.joinmc.link` / `*.at.ply.gg` hostname is the Join Address even
        // when the line never says "address" or "tunnel".
        assert_eq!(
            extract_playit_address("[playit] ready cool-name.joinmc.link:25565"),
            Some("cool-name.joinmc.link:25565".to_string())
        );
        assert_eq!(
            extract_playit_address("[playit] endpoint alpha.at.ply.gg:25565"),
            Some("alpha.at.ply.gg:25565".to_string())
        );
        assert_eq!(
            extract_playit_address("[playit] https://cool-name.joinmc.link:25565/"),
            Some("cool-name.joinmc.link:25565".to_string()),
            "a scheme/path prefix is stripped for display"
        );
        // A lookalike domain must not be mistaken for a tunnel hostname.
        assert_eq!(extract_playit_address("[playit] notplayit.gg:25565"), None);
    }

    #[test]
    fn api_playit_gg_is_never_a_join_address() {
        // The agent prints `api.playit.gg` in control-plane URLs and API
        // replies. It used to be captured as the tunnel hostname (it ends
        // in `.playit.gg`) and auto-saved as the Join Address.
        assert_eq!(
            extract_playit_address("Tunnel address: api.playit.gg:25565"),
            None
        );
        assert_eq!(
            extract_playit_address("[playit] GET https://api.playit.gg/tunnels"),
            None
        );
        assert_eq!(
            extract_playit_address("[playit] tunnel up via api.playit.gg:443"),
            None
        );
        assert_eq!(
            extract_playit_address("[playit] x.api.playit.gg tunnel ready"),
            None,
            "*.api.playit.gg subdomains are the same control plane"
        );
        assert!(!is_tunnel_hostname("api.playit.gg:25565"));
        assert!(!is_tunnel_hostname("foo.api.playit.gg"));
        assert!(is_api_playit_host("api.playit.gg"));
        assert!(is_api_playit_host("api.playit.gg:25565"));
        assert!(is_api_playit_host("EDGE.API.PLAYIT.GG"));
        assert!(!is_api_playit_host("cool-name.playit.gg"));
        // No connect endpoint either: the API host is not an `ip:port`.
        assert_eq!(extract_connect_addr("connect_addr=api.playit.gg:443"), None);
        // A real tunnel on the same line still wins.
        assert_eq!(
            extract_playit_address(
                "[playit] GET api.playit.gg/tunnels -> cool-name.joinmc.link:25565"
            ),
            Some("cool-name.joinmc.link:25565".to_string())
        );
    }

    #[test]
    fn connect_addr_is_captured_separately_from_the_hostname() {
        let mut info = PlayitInfo::default();
        info.observe("[playit] tunnel up connect_addr=203.0.113.7:25565");
        assert_eq!(info.connect_addr.as_deref(), Some("203.0.113.7:25565"));
        assert_eq!(info.best_address(), Some("203.0.113.7:25565"));

        info.observe("[playit] players join at cool-name.joinmc.link");
        assert_eq!(info.address.as_deref(), Some("cool-name.joinmc.link"));
        assert_eq!(
            info.best_address(),
            Some("cool-name.joinmc.link"),
            "the vanity hostname wins over the raw connect endpoint"
        );
    }

    #[test]
    fn best_address_falls_back_to_the_status_chip_address() {
        let info = PlayitInfo {
            address: Some("example.playit.gg:25565".into()),
            ..PlayitInfo::default()
        };
        assert_eq!(info.best_address(), Some("example.playit.gg:25565"));
        assert_eq!(PlayitInfo::default().best_address(), None);
    }

    #[test]
    fn connect_addr_parses_the_keyword_gated_ip_endpoint() {
        assert_eq!(
            extract_connect_addr("Tunnel address: 198.51.100.9:25565"),
            Some("198.51.100.9:25565".to_string())
        );
        assert_eq!(
            extract_connect_addr("2026-12-08T12:26:57.877Z INFO tunnels loaded"),
            None,
            "timestamps are never endpoints"
        );
        // A hostname endpoint is the public address, not a connect address.
        assert_eq!(
            extract_connect_addr("Tunnel address: my-host.net:25565"),
            None
        );
    }

    #[test]
    fn claim_urls_are_captured_but_never_a_join_address() {
        assert_eq!(
            extract_claim_url("visit https://playit.gg/claim/AbC123 to claim this agent"),
            Some("https://playit.gg/claim/AbC123".to_string())
        );
        assert_eq!(
            extract_claim_url("claim: (https://playit.gg/claim/xy9)."),
            Some("https://playit.gg/claim/xy9".to_string()),
            "sentence punctuation around the URL is trimmed"
        );
        assert_eq!(
            extract_claim_url("no url here"),
            None,
            "a line without a claim link yields nothing"
        );
        assert_eq!(
            extract_claim_url("playit.gg/claim/AbC123"),
            None,
            "the agent prints a full URL; bare hosts are not claim links"
        );

        // A claim line must not latch `playit.gg` as the tunnel hostname.
        assert_eq!(
            extract_playit_address("visit https://playit.gg/claim/AbC123 to claim"),
            None
        );
        assert_eq!(
            extract_playit_address("claim your tunnel at https://playit.gg/claim/AbC123"),
            None,
            "even a line that also says 'tunnel'"
        );
        assert_eq!(
            extract_connect_addr("claim https://playit.gg/claim/x"),
            None
        );

        let mut info = PlayitInfo::default();
        info.observe("[playit] visit https://playit.gg/claim/AbC123 to claim this agent");
        assert_eq!(
            info.claim_url.as_deref(),
            Some("https://playit.gg/claim/AbC123")
        );
        assert_eq!(info.address, None, "the claim link is not an address");
    }

    #[test]
    fn agent_secret_is_read_from_playit_toml() {
        assert_eq!(
            parse_agent_secret("secret_key = \"dummy-agent-key\"\n"),
            Some("dummy-agent-key".to_string())
        );
        assert_eq!(parse_agent_secret("secret_key = \"  \"\n"), None);
        assert_eq!(parse_agent_secret("other = 1\n"), None);
        assert_eq!(parse_agent_secret("not valid toml ["), None);
    }

    #[test]
    fn rundata_picks_the_matching_minecraft_java_tunnel() {
        let json = serde_json::json!({
            "status": "success",
            "data": {
                "tunnels": [
                    {
                        "name": "BEDROCK",
                        "display_address": "bedrock.tun.ply.gg",
                        "tunnel_type": "minecraft-bedrock",
                        "port_type": "udp",
                        "disabled_reason": null,
                        "agent_config": {"fields": [{"name": "local_port", "value": "25565"}]}
                    },
                    {
                        "name": "DISABLED",
                        "display_address": "off.tun.ply.gg",
                        "tunnel_type": "minecraft-java",
                        "port_type": "tcp",
                        "disabled_reason": "user_disabled",
                        "agent_config": {"fields": [{"name": "local_port", "value": "25565"}]}
                    },
                    {
                        "name": "OTHER_PORT",
                        "display_address": "other.tun.ply.gg",
                        "tunnel_type": "minecraft-java",
                        "port_type": "tcp",
                        "disabled_reason": null,
                        "agent_config": {"fields": [{"name": "local_port", "value": "25570"}]}
                    },
                    {
                        "name": "GENERIC",
                        "display_address": "generic.tun.ply.gg",
                        "tunnel_type": "custom-tcp",
                        "port_type": "tcp",
                        "disabled_reason": null,
                        "agent_config": {"fields": [{"name": "local_port", "value": "25565"}]}
                    },
                    {
                        "name": "TEST",
                        "display_address": "mcgraw-peru.tun.ply.gg",
                        "tunnel_type": "minecraft-java",
                        "port_type": "tcp",
                        "disabled_reason": null,
                        "agent_config": {
                            "fields": [
                                {"name": "local_ip", "value": "127.0.0.1"},
                                {"name": "local_port", "value": "25565"}
                            ]
                        }
                    }
                ]
            }
        });
        assert_eq!(
            tunnel_address_from_rundata(&json, 25565),
            Some("mcgraw-peru.tun.ply.gg".to_string()),
            "the enabled minecraft-java tunnel on the server port wins"
        );
        assert_eq!(
            tunnel_address_from_rundata(&json, 25570),
            Some("other.tun.ply.gg".to_string()),
            "another port selects its own tunnel"
        );
        assert_eq!(
            tunnel_address_from_rundata(&json, 19132),
            None,
            "bedrock/UDP tunnels are never a Java join address"
        );
    }

    #[test]
    fn rundata_rejects_failed_or_empty_responses() {
        assert_eq!(
            tunnel_address_from_rundata(
                &serde_json::json!({"status": "error", "data": {"tunnels": []}}),
                25565
            ),
            None
        );
        assert_eq!(
            tunnel_address_from_rundata(
                &serde_json::json!({"status": "success", "data": {"tunnels": []}}),
                25565
            ),
            None
        );
        let control_plane = serde_json::json!({
            "status": "success",
            "data": {"tunnels": [{
                "display_address": "api.playit.gg",
                "tunnel_type": "minecraft-java",
                "port_type": "tcp",
                "disabled_reason": null,
                "agent_config": {"fields": [{"name": "local_port", "value": "25565"}]}
            }]}
        });
        assert_eq!(tunnel_address_from_rundata(&control_plane, 25565), None);
    }

    #[test]
    fn resolved_hostname_supersedes_a_legacy_raw_ip() {
        assert!(is_raw_ip_address("144.185.221.217"));
        assert!(is_raw_ip_address("144.185.221.217:25565"));
        assert!(!is_raw_ip_address("mcgraw-peru.tun.ply.gg"));
        assert_eq!(
            preferred_join_address(
                Some("144.185.221.217:25565"),
                Some("mcgraw-peru.tun.ply.gg")
            ),
            Some("mcgraw-peru.tun.ply.gg".to_string())
        );
        assert_eq!(
            preferred_join_address(Some("mine.joinmc.link"), Some("mcgraw-peru.tun.ply.gg")),
            Some("mine.joinmc.link".to_string()),
            "an operator hostname still wins"
        );
        assert_eq!(
            preferred_join_address(Some("144.185.221.217:25565"), None),
            Some("144.185.221.217:25565".to_string()),
            "raw fallback stays until a hostname is known"
        );

        let mut info = PlayitInfo::default();
        info.observe("[playit] tunnel up connect_addr=144.185.221.217:25565");
        assert_eq!(info.best_address(), Some("144.185.221.217:25565"));
        assert!(info.set_resolved_address("mcgraw-peru.tun.ply.gg"));
        assert!(info.has_tunnel_hostname());
        assert_eq!(info.best_address(), Some("mcgraw-peru.tun.ply.gg"));
        assert!(!info.set_resolved_address("mcgraw-peru.tun.ply.gg"));
        assert!(!info.set_resolved_address("api.playit.gg"));
    }
}
