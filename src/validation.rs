//! Preflight validation of a server folder.
//!
//! Nine checks — folder, jar, EULA, Java, `server.properties`, port, heap,
//! writability — each with a blocking (`Verdict::Fail`) or advisory
//! (`Verdict::Warn`) verdict. This is the engine half of the GUI's onboarding
//! screen: it knows nothing about UI, which is what keeps it unit-testable.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use sysinfo::System;

/// Fallback required Java major when the server's Minecraft version is unknown.
const DEFAULT_REQUIRED_JAVA: u32 = 21;
/// `java -version` is instant; a hang counts as a broken install.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Sentinel file used to prove the folder is writable; always cleaned up.
const WRITE_TEST_FILE: &str = ".mc-supervisor-write-test";
/// Minecraft's default port, used when `server.properties` is absent.
const DEFAULT_PORT: u16 = 25565;

/// Outcome of a single check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Warn,
    Fail,
    Skipped,
}

/// The nine checks, in report order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckId {
    FolderExists,
    JarFound,
    EulaAccepted,
    JavaPresent,
    JavaVersion,
    ServerPropertiesExists,
    PortFree,
    RamHeadroom,
    FolderWritable,
}

impl CheckId {
    /// Short human sentence — the UI renders it as the row text.
    fn label(self) -> &'static str {
        match self {
            CheckId::FolderExists => "Server folder exists",
            CheckId::JarFound => "Server jar found",
            CheckId::EulaAccepted => "EULA accepted",
            CheckId::JavaPresent => "Java runtime available",
            CheckId::JavaVersion => "Java version supported",
            CheckId::ServerPropertiesExists => "server.properties present",
            CheckId::PortFree => "Server port free",
            CheckId::RamHeadroom => "Memory headroom",
            CheckId::FolderWritable => "Server folder writable",
        }
    }
}

/// One row of the report.
#[derive(Debug)]
pub struct Check {
    pub id: CheckId,
    pub label: &'static str,
    pub verdict: Verdict,
    pub detail: String,
}

/// Everything `validate` learned about a server folder.
#[derive(Debug)]
pub struct Report {
    pub server_dir: PathBuf,
    pub checks: Vec<Check>,
    pub jar: Option<String>,
    pub jar_candidates: Vec<String>,
    pub java_version: Option<u32>,
    pub port: u16,
    pub xmx_mb: Option<u64>,
}

impl Report {
    /// True when a blocking check failed — onboarding must not proceed.
    pub fn has_blocking_failures(&self) -> bool {
        self.checks
            .iter()
            .any(|c| c.verdict == Verdict::Fail && is_blocking(c.id))
    }

    /// Number of failed checks, for the UI's "Fix N issue(s)" summary.
    pub fn failure_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.verdict == Verdict::Fail)
            .count()
    }
}

/// A failure here blocks start-up; the other checks only ever warn.
fn is_blocking(id: CheckId) -> bool {
    matches!(
        id,
        CheckId::FolderExists
            | CheckId::JarFound
            | CheckId::EulaAccepted
            | CheckId::JavaPresent
            | CheckId::JavaVersion
    )
}

/// Result of running `java -version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JavaProbe {
    Missing,
    Unknown,
    Version(u32),
}

/// Validate `server_dir` for onboarding: probe the real Java runtime, then
/// report on the folder. UI-free by design — the GUI renders the [`Report`].
pub fn validate(server_dir: &Path, java_bin: &str, java_args: &[String]) -> Report {
    validate_with_required(server_dir, java_args, DEFAULT_REQUIRED_JAVA, || {
        probe_java(java_bin)
    })
}

/// [`validate`] with the required Java major and the probe injected, so the
/// worker can validate with the same resolved JDK the server will launch
/// with (including Java newer than the required major) and tests never spawn
/// `java`.
pub(crate) fn validate_with_required<F: FnOnce() -> JavaProbe>(
    server_dir: &Path,
    java_args: &[String],
    required_java: u32,
    probe: F,
) -> Report {
    validate_with_java(server_dir, java_args, probe, required_java)
}

/// Test/legacy helper: probe injected, default Java requirement.
#[cfg(test)]
fn validate_with<F: FnOnce() -> JavaProbe>(
    server_dir: &Path,
    java_args: &[String],
    probe: F,
) -> Report {
    validate_with_java(server_dir, java_args, probe, DEFAULT_REQUIRED_JAVA)
}

fn validate_with_java<F: FnOnce() -> JavaProbe>(
    server_dir: &Path,
    java_args: &[String],
    probe: F,
    required_java: u32,
) -> Report {
    let mut report = Report {
        server_dir: server_dir.to_path_buf(),
        checks: Vec::with_capacity(9),
        jar: None,
        jar_candidates: Vec::new(),
        java_version: None,
        port: DEFAULT_PORT,
        xmx_mb: xmx_mb(java_args),
    };

    // Without a folder there is nothing to check: one clear failure, and the
    // remaining rows skipped so the UI can show why each one is inactive.
    if !server_dir.is_dir() {
        report.checks.push(check(
            CheckId::FolderExists,
            Verdict::Fail,
            format!("Not found: {}", server_dir.display()),
        ));
        for id in [
            CheckId::JarFound,
            CheckId::EulaAccepted,
            CheckId::JavaPresent,
            CheckId::JavaVersion,
            CheckId::ServerPropertiesExists,
            CheckId::PortFree,
            CheckId::RamHeadroom,
            CheckId::FolderWritable,
        ] {
            report.checks.push(check(id, Verdict::Skipped, ""));
        }
        return report;
    }
    report
        .checks
        .push(check(CheckId::FolderExists, Verdict::Pass, ""));

    // Server jar — `server.jar` wins, otherwise the first candidate sorted.
    // Modern Forge/NeoForge installs ship no top-level jar: their generated
    // launcher (run.bat/run.sh/args file) counts as the launch artifact.
    let (jar, jar_candidates) = pick_jar(server_dir);
    let generated = if jar.is_none() {
        crate::installer::launch_marker(server_dir)
    } else {
        None
    };
    let effective = jar.clone().or_else(|| generated.clone());
    report.checks.push(match &effective {
        Some(name) if jar_candidates.len() > 1 => check(
            CheckId::JarFound,
            Verdict::Pass,
            format!("Using {name} of {} jars", jar_candidates.len()),
        ),
        Some(name) if jar.is_none() => check(
            CheckId::JarFound,
            Verdict::Pass,
            format!("Using generated launcher {name}"),
        ),
        Some(_) => check(CheckId::JarFound, Verdict::Pass, ""),
        None => check(
            CheckId::JarFound,
            Verdict::Fail,
            "No .jar file or generated loader launcher in the server folder",
        ),
    });
    report.jar = effective;
    report.jar_candidates = jar_candidates;

    // EULA — `eula.txt` must exist and say `eula=true`.
    report
        .checks
        .push(match fs::read_to_string(server_dir.join("eula.txt")) {
            Ok(text) if eula_accepted(&text) => check(CheckId::EulaAccepted, Verdict::Pass, ""),
            Ok(_) => check(
                CheckId::EulaAccepted,
                Verdict::Fail,
                "Set eula=true in eula.txt",
            ),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                check(CheckId::EulaAccepted, Verdict::Fail, "eula.txt not found")
            }
            Err(err) => check(
                CheckId::EulaAccepted,
                Verdict::Fail,
                format!("Cannot read eula.txt: {err}"),
            ),
        });

    // Java — presence and version, from the single injected probe.
    let probe = probe();
    let (java_present, java_version_check, java_version) = match probe {
        JavaProbe::Missing => (
            check(
                CheckId::JavaPresent,
                Verdict::Fail,
                format!(
                    "No compatible Java found — install Java {required_java} on this computer \
                     or download it in the Java Runtimes tab"
                ),
            ),
            check(CheckId::JavaVersion, Verdict::Skipped, ""),
            None,
        ),
        JavaProbe::Unknown => (
            check(CheckId::JavaPresent, Verdict::Pass, ""),
            check(
                CheckId::JavaVersion,
                Verdict::Warn,
                "Could not parse the `java -version` output",
            ),
            None,
        ),
        JavaProbe::Version(v) => (
            check(CheckId::JavaPresent, Verdict::Pass, ""),
            if v < required_java {
                check(
                    CheckId::JavaVersion,
                    Verdict::Fail,
                    format!("Java {v} is older than the required Java {required_java}"),
                )
            } else {
                check(CheckId::JavaVersion, Verdict::Pass, format!("Java {v}"))
            },
            Some(v),
        ),
    };
    report.java_version = java_version;
    report.checks.push(java_present);
    report.checks.push(java_version_check);

    // server.properties — missing or unreadable only warns; the port falls
    // back to Minecraft's default either way.
    match fs::read_to_string(server_dir.join("server.properties")) {
        Ok(text) => {
            report.port = server_port(&text);
            report
                .checks
                .push(check(CheckId::ServerPropertiesExists, Verdict::Pass, ""));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            report.checks.push(check(
                CheckId::ServerPropertiesExists,
                Verdict::Warn,
                format!("server.properties not found; default port {DEFAULT_PORT}"),
            ));
        }
        Err(err) => {
            report.checks.push(check(
                CheckId::ServerPropertiesExists,
                Verdict::Warn,
                format!("Cannot read server.properties: {err}"),
            ));
        }
    }

    // Port — binding loopback succeeds only when nothing else holds it.
    report
        .checks
        .push(if TcpListener::bind(("127.0.0.1", report.port)).is_ok() {
            check(CheckId::PortFree, Verdict::Pass, "")
        } else {
            check(
                CheckId::PortFree,
                Verdict::Warn,
                format!("Port {} is already in use", report.port),
            )
        });

    // Heap headroom — an `-Xmx` that swallows the machine only warns.
    report.checks.push(match report.xmx_mb {
        None => check(CheckId::RamHeadroom, Verdict::Skipped, "No -Xmx set"),
        Some(xmx) => {
            let total = system_total_mb();
            if total > 0 && xmx >= total {
                check(
                    CheckId::RamHeadroom,
                    Verdict::Warn,
                    format!("-Xmx{xmx} MB leaves no headroom on this {total} MB machine"),
                )
            } else {
                check(CheckId::RamHeadroom, Verdict::Pass, "")
            }
        }
    });

    // Writability — create and remove a marker; never leave it behind, even
    // when the check itself fails.
    let marker = server_dir.join(WRITE_TEST_FILE);
    let writable = match fs::File::create(&marker) {
        Ok(_) => {
            let _ = fs::remove_file(&marker);
            true
        }
        Err(_) => false,
    };
    report.checks.push(if writable {
        check(CheckId::FolderWritable, Verdict::Pass, "")
    } else {
        check(
            CheckId::FolderWritable,
            Verdict::Warn,
            "The server folder is not writable",
        )
    });

    report
}

/// Assemble one row, pulling the label from the check id.
fn check(id: CheckId, verdict: Verdict, detail: impl Into<String>) -> Check {
    Check {
        id,
        label: id.label(),
        verdict,
        detail: detail.into(),
    }
}

/// Run `java -version`: java prints its version on stderr. A missing binary
/// or a hang both map to `JavaProbe::Missing`.
pub(crate) fn probe_java(java_bin: &str) -> JavaProbe {
    let child = crate::cmd::hidden_command(java_bin)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let child = match child {
        Ok(child) => child,
        Err(_) => return JavaProbe::Missing,
    };

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(PROBE_TIMEOUT) {
        Ok(Ok(out)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            );
            match parse_java_version(&text) {
                Some(v) => JavaProbe::Version(v),
                None => JavaProbe::Unknown,
            }
        }
        Ok(Err(_)) | Err(_) => JavaProbe::Missing,
    }
}

/// Pull the major version out of `java -version` output: the first quoted
/// string, where `1.8.0` means 8 and `21.0.4` means 21.
pub(crate) fn parse_java_version(output: &str) -> Option<u32> {
    let quoted = output.split('"').nth(1)?;
    let mut parts = quoted.trim().split('.');
    let first = parts.next()?.trim();
    if first == "1" {
        parts.next()?.trim().parse().ok()
    } else {
        first.parse().ok()
    }
}

/// `eula.txt` counts as accepted only for an uncommented `eula=true`.
fn eula_accepted(text: &str) -> bool {
    let mut accepted = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "eula" {
            accepted = value.trim().eq_ignore_ascii_case("true");
        }
    }
    accepted
}

/// `server-port` from `server.properties`, or Minecraft's default 25565.
fn server_port(properties: &str) -> u16 {
    for line in properties.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "server-port" {
            continue;
        }
        if let Ok(port) = value.trim().parse::<u16>() {
            return port;
        }
    }
    DEFAULT_PORT
}

/// The `-Xmx` heap cap in megabytes (`-Xmx3G` → 3072), if one was given.
pub(crate) fn xmx_mb(java_args: &[String]) -> Option<u64> {
    let raw = java_args.iter().find(|arg| arg.starts_with("-Xmx"))?;
    let value = raw.strip_prefix("-Xmx")?;
    let last = value.chars().last()?;
    let (digits, unit) = if last.is_ascii_alphabetic() {
        (
            &value[..value.len() - last.len_utf8()],
            last.to_ascii_uppercase(),
        )
    } else {
        (value, 'B')
    };
    let count: u64 = digits.parse().ok()?;
    let bytes_per_unit = match unit {
        'G' => 1024 * 1024 * 1024,
        'M' => 1024 * 1024,
        'K' => 1024,
        _ => 1,
    };
    count
        .checked_mul(bytes_per_unit)
        .map(|bytes| bytes / (1024 * 1024))
}

/// The preferred jar (`server.jar` if present, else the first candidate in
/// alphabetical order) plus every `.jar` in the folder, sorted.
fn pick_jar(root: &Path) -> (Option<String>, Vec<String>) {
    let mut candidates: Vec<String> = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return (None, candidates);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jar"))
        {
            continue;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            candidates.push(name.to_string());
        }
    }
    candidates.sort();
    let preferred = if candidates.iter().any(|c| c == "server.jar") {
        Some("server.jar".to_string())
    } else {
        candidates.first().cloned()
    };
    (preferred, candidates)
}

/// Total system RAM in megabytes; 0 when the query fails.
fn system_total_mb() -> u64 {
    let Ok(mut sys) = System::new() else {
        return 0;
    };
    sys.refresh_memory();
    sys.total_memory() / (1024 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::net::TcpListener;
    use std::path::Path;
    use tempfile::TempDir;

    /// Build a folder that passes every check (given a healthy Java probe).
    fn valid_fixture(dir: &Path) {
        fs::write(dir.join("server.jar"), "").unwrap();
        fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    }

    /// The UI row for a check, so assertions read like the screen.
    fn row(report: &Report, id: CheckId) -> &Check {
        report
            .checks
            .iter()
            .find(|c| c.id == id)
            .expect("every report carries all nine checks")
    }

    fn java_21() -> JavaProbe {
        JavaProbe::Version(21)
    }

    #[test]
    fn parse_java_version_extracts_major() {
        assert_eq!(
            parse_java_version("openjdk version \"21.0.4\" 2025-07-15"),
            Some(21)
        );
        assert_eq!(parse_java_version("java version \"1.8.0_412\""), Some(8));
        assert_eq!(parse_java_version("garbage"), None);
    }

    #[test]
    fn eula_follows_properties_rules() {
        assert!(eula_accepted("eula=true"));
        assert!(!eula_accepted("eula=false"));
        assert!(!eula_accepted("# eula=true"));
        assert!(!eula_accepted("other=true"));
    }

    #[test]
    fn server_port_parses_or_defaults() {
        assert_eq!(server_port("server-port=25577\n"), 25577);
        assert_eq!(server_port(""), 25565);
    }

    #[test]
    fn xmx_mb_reads_the_heap_flag() {
        assert_eq!(xmx_mb(&["-Xms1G".into(), "-Xmx3G".into()]), Some(3072));
        assert_eq!(xmx_mb(&["-Xms1G".into()]), None);
    }

    #[test]
    fn pick_jar_prefers_server_jar() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("server.jar"), "").unwrap();
        fs::write(tmp.path().join("paper-1.21.11.jar"), "").unwrap();

        let (jar, candidates) = pick_jar(tmp.path());

        assert_eq!(jar.as_deref(), Some("server.jar"));
        assert_eq!(candidates, vec!["paper-1.21.11.jar", "server.jar"]);
    }

    #[test]
    fn pick_jar_uses_the_sole_jar() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("custom.jar"), "").unwrap();

        assert_eq!(
            pick_jar(tmp.path()),
            (
                Some("custom.jar".to_string()),
                vec!["custom.jar".to_string()]
            )
        );
    }

    #[test]
    fn pick_jar_on_empty_dir_is_none() {
        let tmp = TempDir::new().unwrap();

        assert_eq!(pick_jar(tmp.path()), (None, Vec::new()));
    }

    #[test]
    fn valid_fixture_in_spaced_path_has_no_blocking_failures() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("my server dir");
        fs::create_dir(&dir).unwrap();
        valid_fixture(&dir);

        let report = validate_with(&dir, &["-Xms1G".into(), "-Xmx3G".into()], java_21);

        assert!(
            !report.has_blocking_failures(),
            "unexpected blocking failures: {report:?}"
        );
        assert_eq!(report.jar.as_deref(), Some("server.jar"));
        assert_eq!(report.port, 25565);
    }

    #[test]
    fn missing_folder_reports_a_single_failure() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("does not exist");

        let report = validate_with(&dir, &[], java_21);

        let failures: Vec<&Check> = report
            .checks
            .iter()
            .filter(|c| c.verdict == Verdict::Fail)
            .collect();
        assert_eq!(failures.len(), 1, "report: {report:?}");
        assert_eq!(failures[0].id, CheckId::FolderExists);
        assert!(report.has_blocking_failures());
    }

    #[test]
    fn eula_false_fails_the_eula_check() {
        let tmp = TempDir::new().unwrap();
        valid_fixture(tmp.path());
        fs::write(tmp.path().join("eula.txt"), "eula=false\n").unwrap();

        let report = validate_with(tmp.path(), &[], java_21);

        assert_eq!(row(&report, CheckId::EulaAccepted).verdict, Verdict::Fail);
        assert_eq!(report.failure_count(), 1, "report: {report:?}");
    }

    #[test]
    fn missing_java_fails_presence_and_skips_version() {
        let tmp = TempDir::new().unwrap();
        valid_fixture(tmp.path());

        let report = validate_with(tmp.path(), &[], || JavaProbe::Missing);

        assert_eq!(row(&report, CheckId::JavaPresent).verdict, Verdict::Fail);
        assert_eq!(row(&report, CheckId::JavaVersion).verdict, Verdict::Skipped);
    }

    #[test]
    fn java_version_verdict_tracks_the_probe() {
        let tmp = TempDir::new().unwrap();
        valid_fixture(tmp.path());

        let old = validate_with(tmp.path(), &[], || JavaProbe::Version(8));
        assert_eq!(row(&old, CheckId::JavaVersion).verdict, Verdict::Fail);

        let ok = validate_with(tmp.path(), &[], java_21);
        assert_eq!(row(&ok, CheckId::JavaVersion).verdict, Verdict::Pass);
        assert_eq!(ok.java_version, Some(21));
    }

    #[test]
    fn newer_java_passes_and_required_major_is_honored() {
        let tmp = TempDir::new().unwrap();
        valid_fixture(tmp.path());

        // Java 25 satisfies a server that needs Java 21.
        let newer = validate_with_required(tmp.path(), &[], 21, || JavaProbe::Version(25));
        assert_eq!(row(&newer, CheckId::JavaVersion).verdict, Verdict::Pass);
        assert_eq!(newer.java_version, Some(25));

        // An older Java names both the found and the required major.
        let older = validate_with_required(tmp.path(), &[], 21, || JavaProbe::Version(17));
        let check = row(&older, CheckId::JavaVersion);
        assert_eq!(check.verdict, Verdict::Fail);
        assert!(check.detail.contains("Java 17") && check.detail.contains("Java 21"));
    }

    #[test]
    fn occupied_port_warns() {
        let tmp = TempDir::new().unwrap();
        valid_fixture(tmp.path());
        fs::write(tmp.path().join("server.properties"), "server-port=25566\n").unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 25566)).expect("test port 25566 free");

        let report = validate_with(tmp.path(), &[], java_21);

        assert_eq!(row(&report, CheckId::PortFree).verdict, Verdict::Warn);
        assert_eq!(report.port, 25566);
        drop(listener);
    }

    #[test]
    fn script_only_loader_folder_passes_with_generated_launcher_marker() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("eula.txt"), "eula=true
").unwrap();
        fs::write(dir.join("run.bat"), "@echo off
").unwrap();
        fs::write(dir.join("user_jvm_args.txt"), "# -Xmx2G
").unwrap();
        let report = validate_with(dir, &[], java_21);
        let jar_check = report
            .checks
            .iter()
            .find(|c| c.id == CheckId::JarFound)
            .expect("jar check present");
        assert_eq!(jar_check.verdict, Verdict::Pass, "{jar_check:?}");
        assert_eq!(report.jar.as_deref(), Some("run.bat"));
        assert!(
            !report.has_blocking_failures(),
            "generated launcher must not block onboarding: {report:?}"
        );
    }
}
