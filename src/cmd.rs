//! Child-process helpers shared by the engine and the GUI: spawn console
//! children without flashing a Windows terminal over the app.

/// Build a `Command` for `program` whose child never opens its own console
/// window on Windows (`CREATE_NO_WINDOW`). The GUI is a windows-subsystem
/// binary, so without this every console child — java version probes, the
/// playit agent, the server itself, a file-manager launch — pops a floating
/// terminal over the app, and closing that window kills the child. Output
/// still reaches us through the piped stdio.
pub fn hidden_command<S: AsRef<std::ffi::OsStr>>(program: S) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    hide_std_console_window(&mut cmd);
    cmd
}

/// Windows: attach `CREATE_NO_WINDOW` to a **tokio** command. The
/// supervisor's async spawns need tokio's `Child` (async readers, the
/// reaper), so those sites build a `tokio::process::Command` and call this
/// instead of [`hidden_command`]. No-op elsewhere.
#[cfg(windows)]
pub fn hide_console_window(cmd: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn hide_console_window(_cmd: &mut tokio::process::Command) {}

/// Windows: attach `CREATE_NO_WINDOW` so the child gets no console of its
/// own. No-op elsewhere — there is no console window to suppress.
#[cfg(windows)]
fn hide_std_console_window(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_std_console_window(_cmd: &mut std::process::Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The helper builds a real, working child: stdio is piped so the
    /// probe's output reaches us, and the process runs to completion.
    /// (`creation_flags` has no getter, so the flag itself is asserted by
    /// construction — this proves the command it produces is usable.)
    #[test]
    fn hidden_command_runs_and_captures_output() {
        let out = if cfg!(windows) {
            hidden_command("cmd")
                .args(["/C", "echo", "hidden-ok"])
                .output()
        } else {
            hidden_command("sh").args(["-c", "echo hidden-ok"]).output()
        }
        .expect("spawn hidden child");
        assert!(out.status.success(), "child must exit successfully");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hidden-ok");
        assert!(out.stderr.is_empty(), "no console noise leaks into stderr");
    }
}
