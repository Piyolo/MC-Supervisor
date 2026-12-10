//! Which Java major a Minecraft version needs, and which installed JDK
//! can serve it.
//!
//! Selection is automatic in the GUI only: the CLI keeps `supervisor.toml`'s
//! `java_bin` byte-stable. Unparsable versions fall back to 21 — the safest
//! common denominator for modern Paper.

use crate::config::Config;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// How long a `java -version` probe may take before it counts as missing.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Spec mapping. Unparsable → 21 (documented fallback).
///
/// ```text
/// major >= 26            → 25   ("26.1+" covers all future year-versions)
/// major == 1:
///   minor >= 21          → 21
///   minor == 20          → patch >= 5 ? 21 : 17
///   minor >= 18          → 17
///   else                 → 8
/// any other major        → 21
/// ```
pub fn required_java(mc: &str) -> u32 {
    let mut parts = mc.split('.');
    let major: u32 = match parts.next().and_then(|p| p.parse().ok()) {
        Some(m) => m,
        None => return 21,
    };
    if major >= 26 {
        return 25;
    }
    if major != 1 {
        // 2..=25 are nonexistent today → conservative default.
        return 21;
    }
    let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    if minor >= 21 {
        21
    } else if minor == 20 {
        if patch >= 5 {
            21
        } else {
            17
        }
    } else if minor >= 18 {
        17
    } else {
        8
    }
}

/// One usable JDK found on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runtime {
    pub java_exe: PathBuf,
    pub major: u32,
}

/// Every plausible `java.exe` on this machine, in probe order:
/// JAVA_HOME, PATH dirs, vendor roots, the managed runtimes dir.
/// Existing files only, order preserved, deduped by path.
pub fn candidates(
    java_home: Option<&str>,
    path_dirs: &[PathBuf],
    vendor_roots: &[PathBuf],
    runtimes_dir: &Path,
) -> Vec<PathBuf> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf, seen: &mut Vec<PathBuf>, out: &mut Vec<PathBuf>| {
        if !p.is_file() {
            return;
        }
        let dup = seen.iter().any(|s| same_path(s, &p));
        if !dup {
            seen.push(p.clone());
            out.push(p);
        }
    };

    if let Some(home) = java_home {
        push(
            Path::new(home).join("bin").join(java_exe_name()),
            &mut seen,
            &mut out,
        );
    }
    for dir in path_dirs {
        push(dir.join(java_exe_name()), &mut seen, &mut out);
    }
    for root in vendor_roots {
        let Ok(read) = std::fs::read_dir(root) else {
            continue;
        };
        let mut nested: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path().join("bin").join(java_exe_name()))
            .filter(|p| p.is_file())
            .collect();
        nested.sort();
        for p in nested {
            push(p, &mut seen, &mut out);
        }
    }
    if let Ok(read) = std::fs::read_dir(runtimes_dir) {
        let mut nested: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path().join("bin").join(java_exe_name()))
            .filter(|p| p.is_file())
            .collect();
        nested.sort();
        for p in nested {
            push(p, &mut seen, &mut out);
        }
    }
    out
}

/// Platform binary name.
fn java_exe_name() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

/// Path equality that ignores case on Windows (PATH and JAVA_HOME routinely
/// differ in case from the real location).
fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

/// `java -version` → its major, or None (missing/hang/unparsable).
/// Mirrors `validation.rs::probe_java`'s pattern: java prints on stderr,
/// and a hang counts as missing.
pub fn probe_major(java_exe: &Path) -> Option<u32> {
    let child = Command::new(java_exe)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(PROBE_TIMEOUT) {
        Ok(Ok(out)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            );
            crate::validation::parse_java_version(&text)
        }
        _ => None,
    }
}

/// Probe the real environment (JAVA_HOME, PATH, vendor roots, runtimes dir)
/// and keep only the JDKs that answer with a parseable version.
pub fn scan(runtimes_dir: &Path) -> Vec<Runtime> {
    let java_home = std::env::var("JAVA_HOME").ok();
    let path_dirs: Vec<PathBuf> = std::env::var("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let vendor_roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .flat_map(|base| {
            [
                Path::new(&base).join("Eclipse Adoptium"),
                Path::new(&base).join("Java"),
                Path::new(&base).join("Microsoft"),
            ]
        })
        .collect();

    candidates(
        java_home.as_deref(),
        &path_dirs,
        &vendor_roots,
        runtimes_dir,
    )
    .into_iter()
    .filter_map(|java_exe| {
        let major = probe_major(&java_exe)?;
        Some(Runtime { java_exe, major })
    })
    .collect()
}

/// The best runtime for `required`: exact major (highest if several), else
/// the lowest major above it, else None.
pub fn pick(required: u32, runtimes: &[Runtime]) -> Option<PathBuf> {
    let exact = runtimes
        .iter()
        .filter(|r| r.major == required)
        .max_by_key(|r| r.java_exe.clone());
    if let Some(r) = exact {
        return Some(r.java_exe.clone());
    }
    runtimes
        .iter()
        .filter(|r| r.major > required)
        .min_by_key(|r| r.major)
        .map(|r| r.java_exe.clone())
}

/// The Java binary to launch with: a manual override wins outright, else
/// the auto pick for the installed MC version. None → keep `cfg.java_bin`.
pub fn resolve_launch(
    cfg: &Config,
    override_major: Option<u32>,
    runtimes: &[Runtime],
) -> Option<PathBuf> {
    if let Some(m) = override_major {
        if let Some(exact) = runtimes.iter().find(|r| r.major == m) {
            return Some(exact.java_exe.clone());
        }
        // Manual choice but that major isn't installed → fall through to auto.
    }
    let required = match crate::versions::installed_version(cfg) {
        Some(v) => required_java(&v.mc),
        None => 21,
    };
    pick(required, runtimes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_java_cases() {
        // Exactly the spec rows.
        for (mc, want) in [
            ("26.1", 25),
            ("26.4", 25),
            ("1.21.11", 21),
            ("1.20.5", 21),
            ("1.20.4", 17),
            ("1.18", 17),
            ("1.17.1", 8),
            ("1.16.5", 8),
            ("garbage", 21),
            ("1.21", 21),
        ] {
            assert_eq!(required_java(mc), want, "mc {mc}");
        }
    }

    #[test]
    fn candidates_scan_order_and_dedupe() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // Fake JAVA_HOME: <home>/bin/java.exe
        let home = root.join("jdk-home");
        std::fs::create_dir_all(home.join("bin")).unwrap();
        std::fs::write(home.join("bin/java.exe"), b"j").unwrap();

        // PATH dir with its own java.
        let path_dir = root.join("pathdir");
        std::fs::create_dir_all(&path_dir).unwrap();
        std::fs::write(path_dir.join("java.exe"), b"j").unwrap();

        // Vendor root with two nested JDKs.
        let vendor = root.join("vendor");
        for jdk in ["jdk-a", "jdk-b"] {
            std::fs::create_dir_all(vendor.join(jdk).join("bin")).unwrap();
            std::fs::write(vendor.join(jdk).join("bin/java.exe"), b"j").unwrap();
        }
        // A vendor dir without bin/java.exe must be skipped.
        std::fs::create_dir_all(vendor.join("not-a-jdk")).unwrap();

        // Managed runtimes dir.
        let runtimes = root.join("runtimes");
        std::fs::create_dir_all(runtimes.join("temurin-21").join("bin")).unwrap();
        std::fs::write(runtimes.join("temurin-21").join("bin/java.exe"), b"j").unwrap();

        let got = candidates(
            Some(home.to_str().unwrap()),
            &[path_dir.clone()],
            &[vendor.clone()],
            &runtimes,
        );
        let want: Vec<PathBuf> = vec![
            home.join("bin/java.exe"),
            path_dir.join("java.exe"),
            vendor.join("jdk-a/bin/java.exe"),
            vendor.join("jdk-b/bin/java.exe"),
            runtimes.join("temurin-21/bin/java.exe"),
        ];
        assert_eq!(got, want, "order: home, path, vendor roots, runtimes");

        // The same file listed twice (home also on PATH) appears once.
        let dup = candidates(
            Some(home.to_str().unwrap()),
            &[home.join("bin")],
            &[],
            &runtimes,
        );
        assert_eq!(dup.len(), 2, "deduped by path: {dup:?}");
        assert_eq!(dup[0], home.join("bin/java.exe"));
        assert_eq!(dup[1], runtimes.join("temurin-21/bin/java.exe"));
    }

    #[test]
    fn pick_prefers_exact_then_lowest_above() {
        let rts = vec![
            Runtime {
                java_exe: "a".into(),
                major: 17,
            },
            Runtime {
                java_exe: "b".into(),
                major: 21,
            },
            Runtime {
                java_exe: "c".into(),
                major: 25,
            },
        ];
        assert_eq!(pick(21, &rts), Some("b".into()), "exact");
        assert_eq!(pick(18, &rts), Some("b".into()), "lowest above");
        assert_eq!(pick(26, &rts), None, "nothing high enough");
        assert_eq!(pick(21, &[]), None, "empty");
    }

    #[test]
    fn resolve_launch_override_wins_and_falls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::with_defaults(tmp.path().join("server"), "server.jar".into());
        cfg.java_bin = "configured-java".into();

        let present17 = vec![Runtime {
            java_exe: "j17".into(),
            major: 17,
        }];
        let auto21 = vec![Runtime {
            java_exe: "j21".into(),
            major: 21,
        }];

        assert_eq!(
            resolve_launch(&cfg, Some(17), &present17),
            Some("j17".into()),
            "override wins even when it differs from the required major"
        );
        assert_eq!(
            resolve_launch(&cfg, Some(17), &auto21),
            Some("j21".into()),
            "override absent → auto pick"
        );
        assert_eq!(
            resolve_launch(&cfg, None, &[]),
            None,
            "no runtimes → caller keeps cfg.java_bin"
        );
    }
}
