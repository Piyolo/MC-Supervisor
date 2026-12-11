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
    pub address: Option<String>,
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
        if let Some(addr) = extract_playit_address(body) {
            self.address = Some(addr);
        }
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

/// Best-effort tunnel address from a playit output line: a `*.playit.gg`
/// token when present, else the endpoint after an "address"/"tunnel" word.
pub fn extract_playit_address(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let wants_endpoint = lower.contains("address") || lower.contains("tunnel");
    let mut fallback = None;

    for raw in text.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | '"' | '\'' | '(' | ')' | '[' | ']')
    }) {
        let token = raw.trim_matches(|c: char| !c.is_ascii_graphic());
        if token.contains("playit.gg") {
            let trimmed = token.trim_end_matches(['.', ',', ';', ':']);
            if trimmed.len() > "playit.gg".len() {
                return Some(trimmed.to_string());
            }
        }
        if wants_endpoint && fallback.is_none() && looks_like_endpoint(token) {
            fallback = Some(token.trim_end_matches(['.', ',', ';']).to_string());
        }
    }
    fallback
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
}
