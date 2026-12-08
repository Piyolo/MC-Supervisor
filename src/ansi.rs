//! Strip terminal escape sequences from child process output.
//!
//! The Minecraft server prints plain lines, but tunnel agents (playit) are
//! interactive TUIs: they emit CSI cursor/colour codes (`ESC[?25l`,
//! `ESC[2;67H`, `ESC[38;5;15m`), OSC titles and carriage-return redraws.
//! Those bytes must never reach the GUI console.

const ESC: char = '\u{1b}';

/// Remove ANSI/VT escapes and non-printing controls from one console line.
/// Tabs survive; `\r` and every other C0 control do not.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if c == ESC {
            match chars.peek().copied() {
                Some('[') => {
                    // CSI: params/intermediates up to the final byte 0x40..=0x7E.
                    chars.next();
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    // OSC: terminated by BEL or ST (ESC \).
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{07}' {
                            break;
                        }
                        if c == ESC && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    // Other escape: optional intermediates, then one final.
                    while matches!(chars.peek(), Some(c) if ('\u{20}'..='\u{2f}').contains(c)) {
                        chars.next();
                    }
                    if matches!(chars.peek(), Some(c) if ('\u{30}'..='\u{7e}').contains(c)) {
                        chars.next();
                    }
                }
                None => {}
            }
            continue;
        }
        if c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::strip_ansi;

    #[test]
    fn strips_csi_cursor_colour_and_visibility_codes() {
        let raw = "\u{1b}[?25l\u{1b}[2;67H\u{1b}[38;5;15mTunnel ready\u{1b}[0m";
        assert_eq!(strip_ansi(raw), "Tunnel ready");
    }

    #[test]
    fn strips_osc_titles_with_bel_and_st_terminators() {
        assert_eq!(strip_ansi("\u{1b}]0;playit\u{07}hello"), "hello");
        assert_eq!(strip_ansi("\u{1b}]2;title\u{1b}\\world"), "world");
    }

    #[test]
    fn strips_two_byte_escapes_and_carriage_returns() {
        assert_eq!(strip_ansi("\u{1b}(Bplain\rtext"), "plaintext");
    }

    #[test]
    fn keeps_tabs_and_plain_text_untouched() {
        assert_eq!(strip_ansi("a\tb  c"), "a\tb  c");
        assert_eq!(strip_ansi("no escapes"), "no escapes");
    }

    #[test]
    fn drops_other_control_characters() {
        assert_eq!(strip_ansi("a\u{0}b\u{7f}c"), "abc");
    }
}
