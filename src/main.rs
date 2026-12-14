//! MC-Supervisor — a server-agnostic Minecraft server control plane.
//!
//! Interactive terminal REPL that manages an existing Minecraft server folder:
//! lifecycle (start/stop/restart/pause/resume/drain-restart), live console
//! streaming with event parsing, status telemetry, moderation pass-through,
//! and safe staged updates. All server-specific behaviour comes from
//! `supervisor.toml` — the binary itself is fully server-agnostic.

use mc_supervisor::commands::{Flow, HELP};
use mc_supervisor::config::Config;
use mc_supervisor::process::Supervisor;

use anyhow::{Context, Result};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

const USAGE: &str = "usage: MC-Supervisor [--config <path>]  (add --help for commands)";

fn parse_args() -> Result<Option<PathBuf>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path: Option<PathBuf> = None;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--config" | "-c" => {
                i += 1;
                let p = args
                    .get(i)
                    .context(format!("missing value for --config\n{USAGE}"))?;
                config_path = Some(PathBuf::from(p));
            }
            "--help" | "-h" => {
                println!("MC-Supervisor — server-agnostic Minecraft server control plane\n");
                println!("{USAGE}\n");
                println!("{HELP}");
                std::process::exit(0);
            }
            other => anyhow::bail!("unknown argument: '{other}'\n{USAGE}"),
        }
        i += 1;
    }
    Ok(config_path)
}

/// Blocking stdin read, offloaded so the async runtime keeps serving log output.
async fn read_line() -> Result<String> {
    tokio::task::spawn_blocking(|| -> std::io::Result<String> {
        let mut s = String::new();
        std::io::stdin().read_line(&mut s)?;
        Ok(s)
    })
    .await
    .context("stdin reader task panicked")?
    .context("failed to read from stdin")
}

async fn print_prompt(sup: &Supervisor) {
    let state = sup.state();
    print!("{} [{state}]> ", sup.config().server_name);
    let _ = std::io::stdout().flush();
}

#[tokio::main]
async fn main() -> Result<()> {
    let config_path = parse_args()?;

    let cfg = Config::load(config_path.as_deref())?;
    cfg.validate()?;

    println!("MC-Supervisor v{}", env!("CARGO_PKG_VERSION"));
    println!("server   : {}", cfg.server_name);
    println!("path     : {}", cfg.server_dir.display());
    println!(
        "jar      : {}  |  java: {} {:?}",
        cfg.jar_name, cfg.java_bin, cfg.java_args
    );
    println!("config   : {}", cfg.config_dir.display());
    println!("type 'help' for commands, 'start' to boot, 'status' for details\n");

    let sup = Supervisor::new(cfg);

    // Live console: stream server stdout/stderr lines as they arrive.
    {
        let log_sup = Arc::clone(&sup);
        tokio::spawn(async move {
            let mut rx = log_sup.subscribe_logs();
            loop {
                match rx.recv().await {
                    Ok(line) => {
                        if line.from_stderr {
                            println!("! {}", line.text);
                        } else {
                            println!("| {}", line.text);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        println!("| … {n} log lines dropped (buffer overflow)");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    // Interactive command loop.
    loop {
        print_prompt(&sup).await;
        let input = match read_line().await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("! {e}");
                break;
            }
        };
        if input.trim().is_empty() {
            continue;
        }
        match mc_supervisor::commands::dispatch(&sup, &input).await {
            Ok(Flow::Quit) => break,
            Ok(Flow::Continue) => {}
            Err(e) => eprintln!("! error: {e:#}"),
        }
    }

    Ok(())
}
