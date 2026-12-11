//! Pure UI state logic for the dashboard: the button-enable matrix, a capped
//! console log buffer, and shell-style command history.
//!
//! Deliberately window-free — only `std` and `crate::process` types, no
//! egui/eframe — so all of it is unit-testable without opening a window.

use crate::process::{LogLine, ServerState};
use std::collections::VecDeque;

// ---------------------------------------------------------------------------
// Button-enable matrix
// ---------------------------------------------------------------------------

/// Which dashboard controls are enabled for a given [`ServerState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Controls {
    pub start: bool,
    pub stop: bool,
    pub restart: bool,
    pub pause: bool,
    pub resume: bool,
    pub drain: bool,
    pub moderation: bool,
}

/// Enable matrix for the lifecycle/moderation buttons:
///
/// | State     | start | stop/restart/drain | pause | resume | moderation |
/// |-----------|-------|--------------------|-------|--------|------------|
/// | Offline   | ✓     | —                  | —     | —      | —          |
/// | Starting  | —     | ✓                  | —     | —      | —          |
/// | Online    | —     | ✓                  | ✓     | —      | ✓          |
/// | Paused    | —     | ✓                  | —     | ✓      | ✓          |
/// | Draining  | —     | —                  | —     | —      | —          |
///
/// Stop stays usable during a stuck boot (Starting), and Draining disables
/// every control — the drain-restart is already in flight.
pub fn controls_for(state: ServerState) -> Controls {
    match state {
        ServerState::Offline => Controls {
            start: true,
            stop: false,
            restart: false,
            pause: false,
            resume: false,
            drain: false,
            moderation: false,
        },
        ServerState::Starting => Controls {
            start: false,
            stop: true,
            restart: true,
            pause: false,
            resume: false,
            drain: true,
            moderation: false,
        },
        ServerState::Online => Controls {
            start: false,
            stop: true,
            restart: true,
            pause: true,
            resume: false,
            drain: true,
            moderation: true,
        },
        ServerState::Paused => Controls {
            start: false,
            stop: true,
            restart: true,
            pause: false,
            resume: true,
            drain: true,
            moderation: true,
        },
        ServerState::Draining => Controls {
            start: false,
            stop: false,
            restart: false,
            pause: false,
            resume: false,
            drain: false,
            moderation: false,
        },
    }
}

// ---------------------------------------------------------------------------
// Capped console log
// ---------------------------------------------------------------------------

/// Console log capped at `cap` lines: pushing past the cap drops the **oldest**
/// line, never the newest. `iter()` yields insertion order (oldest first).
pub struct LogBuffer {
    lines: VecDeque<LogLine>,
    cap: usize,
}

impl LogBuffer {
    /// Buffer that keeps at most `cap` lines (`cap = 0` keeps nothing).
    pub fn new(cap: usize) -> Self {
        LogBuffer {
            lines: VecDeque::new(),
            cap,
        }
    }

    /// Append a line, dropping the oldest first when over capacity.
    pub fn push(&mut self, line: LogLine) {
        self.lines.push_back(line);
        while self.lines.len() > self.cap {
            self.lines.pop_front();
        }
    }

    /// Remove every buffered line.
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// Number of buffered lines (never above `cap`).
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// True when nothing is buffered.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Lines in insertion order, oldest first.
    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, LogLine> {
        self.lines.iter()
    }
}

// ---------------------------------------------------------------------------
// Command history
// ---------------------------------------------------------------------------

/// Maximum number of retained commands (oldest dropped first).
const HISTORY_CAP: usize = 100;

/// Shell-style command history with an Up/Down recall cursor.
///
/// Cursor semantics: `cursor` is the index of the entry currently displayed,
/// or `entries.len()` while sitting at the prompt (nothing recalled).
/// `prev()` moves one entry toward the oldest and returns the entry it lands
/// on — `None` when already at the oldest. `next()` moves toward the newest
/// and returns the entry it lands on — `None` once it passes the newest,
/// i.e. back at the prompt (caller should clear the input field).
/// `push()` appends the command (skipping an exact duplicate of the newest
/// entry), trims to [`HISTORY_CAP`] dropping the oldest, and always resets
/// the cursor to the prompt — normal shell behavior after submitting.
pub struct CommandHistory {
    entries: Vec<String>,
    cursor: usize,
}

impl CommandHistory {
    /// Empty history, cursor at the prompt.
    pub fn new() -> Self {
        CommandHistory {
            entries: Vec::new(),
            cursor: 0,
        }
    }

    /// Record a command: dedup consecutive, cap at [`HISTORY_CAP`], reset
    /// cursor to the prompt.
    pub fn push(&mut self, cmd: String) {
        if self.entries.last() != Some(&cmd) {
            self.entries.push(cmd);
            if self.entries.len() > HISTORY_CAP {
                self.entries.remove(0);
            }
        }
        self.cursor = self.entries.len();
    }

    /// Recall the previous (older) command; `None` past the oldest.
    pub fn prev(&mut self) -> Option<&str> {
        if self.cursor == 0 {
            return None;
        }
        self.cursor -= 1;
        Some(self.entries[self.cursor].as_str())
    }

    /// Move toward the newest command; `None` once back at the prompt.
    // Brief-mandated shell-history API: `next` is recall navigation over a
    // mutable cursor, deliberately NOT `Iterator::next` (which would consume
    // the history and can't pair with `prev`).
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<&str> {
        if self.cursor >= self.entries.len() {
            return None;
        }
        self.cursor += 1;
        if self.cursor == self.entries.len() {
            None // passed the newest — back at the prompt
        } else {
            Some(self.entries[self.cursor].as_str())
        }
    }
}

impl Default for CommandHistory {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Console classification, filters, and playit status
// ---------------------------------------------------------------------------

/// Severity of one cleaned log line, used for colour and the Errors pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Other,
}

/// Classify a server log line by its level token. Plain lines (no level) are
/// [`LogLevel::Other`] and render muted.
pub fn log_level(text: &str) -> LogLevel {
    if text.contains("ERROR") || text.contains("SEVERE") || text.contains("FATAL") {
        LogLevel::Error
    } else if text.contains("WARN") {
        LogLevel::Warn
    } else if text.contains("INFO") {
        LogLevel::Info
    } else {
        LogLevel::Other
    }
}

/// Console filter pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogFilter {
    #[default]
    All,
    Server,
    Playit,
    Errors,
}

impl LogFilter {
    pub const ALL: [LogFilter; 4] = [
        LogFilter::All,
        LogFilter::Server,
        LogFilter::Playit,
        LogFilter::Errors,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LogFilter::All => "All",
            LogFilter::Server => "Server",
            LogFilter::Playit => "Playit",
            LogFilter::Errors => "Errors",
        }
    }

    /// Does this line belong under the selected pill?
    pub fn matches(self, line: &LogLine) -> bool {
        let playit = is_playit(&line.text);
        match self {
            LogFilter::All => true,
            LogFilter::Server => !playit,
            LogFilter::Playit => playit,
            LogFilter::Errors => log_level(&line.text) == LogLevel::Error,
        }
    }
}

/// Live view of the playit agent, rebuilt from its console lines. Kept in the
/// GUI (the engine already owns the process); `configured` is set by the shell
/// from `Config::resolved_playit_command`.
pub use crate::tunnel::{extract_playit_address, is_playit, playit_body, PlayitInfo};

#[cfg(test)]
mod tests {
    use super::{
        controls_for, log_level, CommandHistory, Controls, LogBuffer, LogFilter, LogLevel,
    };
    use crate::process::{LogLine, ServerState};

    fn line(text: &str) -> LogLine {
        LogLine {
            from_stderr: false,
            text: text.to_string(),
        }
    }

    /// Asserts the full 7-button matrix for one state, naming the field that
    /// differs on failure. Field order: start, stop, restart, pause, resume,
    /// drain, moderation.
    fn assert_controls(state: ServerState, expected: [bool; 7]) {
        let c: Controls = controls_for(state);
        let actual = [
            c.start,
            c.stop,
            c.restart,
            c.pause,
            c.resume,
            c.drain,
            c.moderation,
        ];
        let names = [
            "start",
            "stop",
            "restart",
            "pause",
            "resume",
            "drain",
            "moderation",
        ];
        for ((name, got), want) in names.iter().zip(actual).zip(expected) {
            assert_eq!(got, want, "controls_for({state}).{name}");
        }
    }

    // -- controls_for: the 5-state enable matrix --------------------------

    #[test]
    fn offline_enables_start_only() {
        assert_controls(
            ServerState::Offline,
            [true, false, false, false, false, false, false],
        );
    }

    #[test]
    fn starting_keeps_stop_usable_but_no_start_or_pause() {
        // Review Focus 1: Stop stays usable during a stuck boot.
        assert_controls(
            ServerState::Starting,
            [false, true, true, false, false, true, false],
        );
    }

    #[test]
    fn online_enables_pause_and_moderation() {
        assert_controls(
            ServerState::Online,
            [false, true, true, true, false, true, true],
        );
    }

    #[test]
    fn paused_enables_resume_and_moderation() {
        assert_controls(
            ServerState::Paused,
            [false, true, true, false, true, true, true],
        );
    }

    #[test]
    fn draining_disables_every_control() {
        assert_controls(
            ServerState::Draining,
            [false, false, false, false, false, false, false],
        );
    }

    // -- LogBuffer ---------------------------------------------------------

    #[test]
    fn log_buffer_5000_into_2000_keeps_newest_first_survivor_is_3000() {
        // Review Focus 2: overflow must drop the OLDEST lines, never the newest.
        // Lines are numbered #0..#4999, so dropping the 3000 oldest leaves
        // #3000..#4999 — the first surviving line is #3000.
        let mut buf = LogBuffer::new(2000);
        for i in 0..5000 {
            buf.push(line(&format!("#{i}")));
        }
        assert_eq!(buf.len(), 2000);
        let texts: Vec<&str> = buf.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(
            texts.first().copied(),
            Some("#3000"),
            "first surviving line must be #3000"
        );
        assert_eq!(
            texts.last().copied(),
            Some("#4999"),
            "newest line must be kept"
        );
    }

    #[test]
    fn log_buffer_iterates_in_insertion_order_oldest_first() {
        let mut buf = LogBuffer::new(3);
        buf.push(line("a"));
        buf.push(line("b"));
        buf.push(line("c"));
        let texts: Vec<&str> = buf.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["a", "b", "c"]);
    }

    #[test]
    fn log_buffer_small_cap_drops_oldest() {
        let mut buf = LogBuffer::new(3);
        for i in 1..=5 {
            buf.push(line(&format!("{i}")));
        }
        assert_eq!(buf.len(), 3);
        assert_eq!(buf.iter().next().map(|l| l.text.as_str()), Some("3"));
    }

    #[test]
    fn log_buffer_clear_empties_it() {
        let mut buf = LogBuffer::new(2000);
        buf.push(line("hello"));
        buf.clear();
        assert_eq!(buf.len(), 0);
        assert_eq!(buf.iter().count(), 0);
    }

    // -- CommandHistory ----------------------------------------------------

    #[test]
    fn history_prev_walks_oldest_direction_then_none() {
        let mut h = CommandHistory::new();
        h.push("say hi".to_string());
        h.push("list".to_string());
        assert_eq!(h.prev(), Some("list"));
        assert_eq!(h.prev(), Some("say hi"));
        assert_eq!(h.prev(), None, "past the oldest entry");
    }

    #[test]
    fn history_next_walks_toward_newest_then_none() {
        let mut h = CommandHistory::new();
        h.push("say hi".to_string());
        h.push("list".to_string());
        assert_eq!(h.prev(), Some("list"));
        assert_eq!(h.prev(), Some("say hi"));
        assert_eq!(h.next(), Some("list"), "next returns toward newest");
        assert_eq!(h.next(), None, "past the newest entry — back at prompt");
    }

    #[test]
    fn history_push_dedups_duplicate_of_newest() {
        let mut h = CommandHistory::new();
        h.push("say hi".to_string());
        h.push("list".to_string());
        h.push("list".to_string()); // identical to newest — not added again
        assert_eq!(h.prev(), Some("list"));
        assert_eq!(h.prev(), Some("say hi"));
        assert_eq!(h.prev(), None, "duplicate must not create a second entry");
    }

    #[test]
    fn history_push_while_mid_history_resets_cursor_to_newest() {
        let mut h = CommandHistory::new();
        h.push("one".to_string());
        h.push("two".to_string());
        assert_eq!(h.prev(), Some("two"));
        assert_eq!(h.prev(), Some("one"));
        h.push("three".to_string()); // cursor was mid-history → back to prompt
        assert_eq!(h.prev(), Some("three"));
        assert_eq!(h.prev(), Some("two"));
    }

    #[test]
    fn history_caps_at_100_dropping_oldest() {
        let mut h = CommandHistory::new();
        for i in 0..150 {
            h.push(format!("cmd {i}"));
        }
        // The 100 newest survive: cmd 50 ..= cmd 149, oldest dropped first.
        let mut walked: Vec<String> = Vec::new();
        while let Some(cmd) = h.prev() {
            walked.push(cmd.to_string());
        }
        assert_eq!(walked.len(), 100, "history must cap at 100 entries");
        assert_eq!(
            walked.first().map(String::as_str),
            Some("cmd 149"),
            "newest kept"
        );
        assert_eq!(
            walked.last().map(String::as_str),
            Some("cmd 50"),
            "oldest dropped first"
        );
    }

    #[test]
    fn history_empty_prev_next_return_none() {
        let mut h = CommandHistory::new();
        assert_eq!(h.prev(), None);
        assert_eq!(h.next(), None);
    }

    // -- Console classification / filters ----------------------------------

    #[test]
    fn log_level_reads_the_level_token() {
        assert_eq!(log_level("[19:41:09 INFO]: hello"), LogLevel::Info);
        assert_eq!(log_level("[19:41:09 WARN]: careful"), LogLevel::Warn);
        assert_eq!(log_level("[19:41:09 ERROR]: boom"), LogLevel::Error);
        assert_eq!(log_level("plain output"), LogLevel::Other);
    }

    #[test]
    fn filters_split_server_playit_and_errors() {
        let server_info = line("[19:41:09 INFO]: hello");
        let server_warn = line("[19:41:09 WARN]: careful");
        let server_error = line("[19:41:09 ERROR]: boom");
        let playit = line("[playit] tunnel running");

        assert!(LogFilter::All.matches(&server_info));
        assert!(LogFilter::All.matches(&playit));
        assert!(LogFilter::Server.matches(&server_warn));
        assert!(!LogFilter::Server.matches(&playit));
        assert!(LogFilter::Playit.matches(&playit));
        assert!(!LogFilter::Playit.matches(&server_error));
        assert!(LogFilter::Errors.matches(&server_error));
        assert!(!LogFilter::Errors.matches(&server_warn));
        assert!(!LogFilter::Errors.matches(&server_info));
        assert!(
            !LogFilter::Errors.matches(&playit),
            "playit noise is not an error"
        );
    }

    #[test]
    fn playit_log_lines_are_not_server_lines() {
        let playit = line("[playit] tunnel ready");
        assert!(LogFilter::Playit.matches(&playit));
        assert!(!LogFilter::Server.matches(&playit));
    }
}
