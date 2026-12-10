//! Interactive command dispatch: parses a typed line and routes it to the
//! supervisor, the updater, or straight through to the server console.
//!
//! Moderation commands (`whitelist`, `ban`, `unban`, `kick`, `op`, `deop`, `cmd`)
//! are pure pass-through — they are written directly to the server's stdin,
//! so any valid server/plugin command works without new Rust code.

use crate::process::Supervisor;
use crate::updater;

use anyhow::{bail, Result};
use std::sync::Arc;

/// What the REPL should do after handling a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Quit,
}

pub const HELP: &str = "\
Commands:
  start                     boot the server
  stop                      save-all + clean shutdown
  restart                   stop, apply staged updates, boot again
  pause                     maintenance mode: whitelist on, kick non-whitelisted, save-all
  resume                    turn the maintenance whitelist off
  drain-restart             optional broadcast + drain command, wait for marker,
                            save, stop, apply staged updates, boot
  status                    state, PID, uptime, CPU/RAM, online players
  players                   list currently online players
  stage-plugin <path.jar>   copy a plugin jar into the update staging area
  update-paper              fetch latest paper build (Fill API), verify SHA-256, stage it

  whitelist <add|remove|on|off|list> [player]
  ban <player> [reason]     unban <player>     kick <player> [reason]
  op <player>                deop <player>
  cmd <raw command>          pass any raw command to the server console

  help                      show this help
  quit                      stop the server, then exit the supervisor
  force-quit                exit the supervisor, leaving the server running";

fn require_args<'a>(rest: &'a str, usage: &str) -> Result<&'a str> {
    let r = rest.trim();
    if r.is_empty() {
        bail!("usage: {usage}");
    }
    Ok(r)
}

/// Moderation / raw pass-through: write the line straight to the console.
async fn passthrough(sup: &Arc<Supervisor>, line: &str, usage: &str) -> Result<()> {
    require_args(line, usage)?;
    sup.send_command(line).await
}

/// Dispatch one input line. Returns `Flow::Quit` when the REPL should exit.
pub async fn dispatch(sup: &Arc<Supervisor>, input: &str) -> Result<Flow> {
    let line = input.trim();
    if line.is_empty() {
        return Ok(Flow::Continue);
    }

    let (verb, rest) = match line.find(char::is_whitespace) {
        Some(i) => (&line[..i], line[i..].trim()),
        None => (line, ""),
    };
    let verb = verb.to_ascii_lowercase();

    match verb.as_str() {
        "help" | "?" => println!("{HELP}"),

        "status" => print!("{}", sup.status_text().await),

        "players" => {
            let players = sup.players().await;
            if players.is_empty() {
                println!("0 players online");
            } else {
                println!("{} online: {}", players.len(), players.join(", "));
            }
        }

        "start" => sup.clone().start().await?,
        "stop" => sup.clone().stop().await?,
        "restart" => sup.clone().restart().await?,
        "pause" => sup.clone().pause().await?,
        "resume" => sup.clone().resume().await?,
        "drain-restart" | "drain" => sup.clone().drain_restart().await?,

        "stage-plugin" => {
            let path = require_args(rest, "stage-plugin <path_to_jar>")?;
            println!("> {}", updater::stage_plugin(sup.config(), path)?);
        }

        "update-paper" => {
            println!("> {}", updater::update_paper(sup.config()).await?);
        }

        // --- moderation pass-through -------------------------------------
        "whitelist" => {
            // aliases so both `whitelist` and `wl` styles work
            let rest = require_args(rest, "whitelist <add|remove|on|off|list> [player]")?;
            passthrough(
                sup,
                &format!("whitelist {rest}"),
                "whitelist <add|remove|on|off|list> [player]",
            )
            .await?
        }
        "wl" => {
            let rest = require_args(rest, "wl <add|remove|on|off|list> [player]")?;
            passthrough(
                sup,
                &format!("whitelist {rest}"),
                "wl <add|remove|on|off|list> [player]",
            )
            .await?
        }
        "ban" => {
            let rest = require_args(rest, "ban <player> [reason]")?;
            passthrough(sup, &format!("ban {rest}"), "ban <player> [reason]").await?
        }
        "unban" => {
            let player = require_args(rest, "unban <player>")?;
            // vanilla console command for un-banning is `pardon`
            passthrough(sup, &format!("pardon {player}"), "unban <player>").await?
        }
        "kick" => {
            let rest = require_args(rest, "kick <player> [reason]")?;
            passthrough(sup, &format!("kick {rest}"), "kick <player> [reason]").await?
        }
        "op" => {
            let player = require_args(rest, "op <player>")?;
            passthrough(sup, &format!("op {player}"), "op <player>").await?
        }
        "deop" => {
            let player = require_args(rest, "deop <player>")?;
            passthrough(sup, &format!("deop {player}"), "deop <player>").await?
        }
        "cmd" => {
            let raw = require_args(rest, "cmd <raw minecraft command>")?;
            sup.send_command(raw).await?
        }

        "quit" => {
            if sup.is_running().await {
                println!("> stopping server before exit…");
                if let Err(e) = sup.clone().stop().await {
                    eprintln!("! stop failed: {e}");
                }
            }
            return Ok(Flow::Quit);
        }
        "force-quit" | "fq" => {
            println!("> exiting — server (if running) is left untouched");
            return Ok(Flow::Quit);
        }

        other => println!("unknown command: '{other}' — type 'help' for the list"),
    }

    Ok(Flow::Continue)
}
