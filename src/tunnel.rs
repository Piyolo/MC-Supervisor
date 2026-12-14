//! Tunnel-agent (`playit.gg`) console parsing.
//!
//! The engine tags every agent line with `[playit]`; this module turns those
//! lines into a small status record the dashboard and the hub both read.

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
}
