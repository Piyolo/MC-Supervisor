//! Which Java major a Minecraft version needs, and which installed JDK
//! can serve it.
//!
//! Selection is automatic in the GUI only: the CLI keeps `supervisor.toml`'s
//! `java_bin` byte-stable. Unparsable versions fall back to 21 — the safest
//! common denominator for modern Paper.

use crate::config::Config;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

/// How long a `java -version` probe may take before it counts as missing.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// The Adoptium "latest GA Temurin JDK" assets endpoint for one major
/// (portable zip, hotspot, x64, Windows — verified live 2026-12-09).
pub fn temurin_latest_url(major: u32) -> String {
    format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot\
         ?os=windows&architecture=x64&image_type=jdk&vendor=eclipse"
    )
}

/// `(link, sha256)` of the portable `.zip` in an Adoptium assets response.
/// The array's first element's `binary.package` — `installer` (an .exe) is
/// deliberately ignored. Wrong shape → Err.
pub fn temurin_zip(json: &serde_json::Value) -> Result<(String, String)> {
    let pkg = json
        .get(0)
        .and_then(|a| a.get("binary"))
        .and_then(|b| b.get("package"))
        .ok_or_else(|| anyhow::anyhow!("Adoptium response has no binary.package"))?;
    let link = pkg
        .get("link")
        .and_then(|l| l.as_str())
        .ok_or_else(|| anyhow::anyhow!("binary.package has no link"))?
        .to_string();
    let checksum = pkg
        .get("checksum")
        .and_then(|c| c.as_str())
        .ok_or_else(|| anyhow::anyhow!("binary.package has no checksum"))?
        .to_string();
    Ok((link, checksum))
}

/// Resolve the latest Temurin JDK for `major`, download it to `dest_zip`
/// with progress, and verify it against the API's SHA-256. Returns the
/// zip's path (caller extracts, then may delete it). Setting `cancelled`
/// aborts the stream at the next chunk; the caller removes the partial zip.
pub async fn download_jdk(
    major: u32,
    dest_zip: &Path,
    cancelled: &std::sync::atomic::AtomicBool,
    progress: impl Fn(u64, Option<u64>),
) -> Result<PathBuf> {
    let api = temurin_latest_url(major);
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(1800))
        .user_agent("MC-Supervisor (+local)")
        .build()
        .context("failed to build HTTP client")?;

    let resp = client
        .get(&api)
        .send()
        .await
        .with_context(|| format!("download failed: {api}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("Temurin lookup failed with status {}", resp.status());
    }
    let text = resp
        .text()
        .await
        .context("failed to read Temurin response")?;
    let json: serde_json::Value =
        serde_json::from_str(&text).context("Temurin response is not JSON")?;
    let (link, expected) = temurin_zip(&json)?;

    if let Some(parent) = dest_zip.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let mut resp = client
        .get(&link)
        .send()
        .await
        .with_context(|| format!("download failed: {link}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("JDK download failed with status {}", resp.status());
    }
    let total = resp.content_length();

    let mut file = std::io::BufWriter::new(
        std::fs::File::create(dest_zip)
            .with_context(|| format!("cannot create {}", dest_zip.display()))?,
    );
    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    while let Some(chunk) = resp.chunk().await.context("failed to read download body")? {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            anyhow::bail!("JDK download cancelled");
        }
        hasher.update(&chunk);
        std::io::Write::write_all(&mut file, &chunk).context("failed to write download")?;
        downloaded += chunk.len() as u64;
        progress(downloaded, total);
    }
    std::io::Write::flush(&mut file).context("failed to flush download")?;
    drop(file);

    let actual = crate::versions::hex(hasher.finalize());
    if !actual.eq_ignore_ascii_case(&expected) {
        let _ = std::fs::remove_file(dest_zip);
        anyhow::bail!(
            "JDK SHA-256 mismatch — expected {expected}, got {actual}. Download discarded."
        );
    }
    Ok(dest_zip.to_path_buf())
}

/// Unpack `zip_path` into `runtimes_dir/jdk-{major}` and verify it.
///
/// The archive stages into `runtimes_dir/.jdk-{major}.tmp`, carries exactly
/// one top-level directory (`jdk-21.0.13.1+2/…`), which is renamed into
/// place; every entry goes through `enclosed_name()` so a `../` member can
/// never escape. `probe` (production: [`probe_major`], tests: a fake) must
/// report `major` from the installed `bin/java.exe`, otherwise the whole
/// directory is removed and the call fails.
pub fn extract_jdk(
    zip_path: &Path,
    runtimes_dir: &Path,
    major: u32,
    probe: impl Fn(&Path) -> Option<u32>,
) -> Result<PathBuf> {
    let staging = runtimes_dir.join(format!(".jdk-{major}.tmp"));
    let target = runtimes_dir.join(format!("jdk-{major}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .with_context(|| format!("cannot create {}", staging.display()))?;

    // Any failure below must leave no staging dir and no target dir.
    let outcome = unpack_into(zip_path, &staging, &target, major, &probe);
    let _ = std::fs::remove_dir_all(&staging);
    if outcome.is_err() {
        let _ = std::fs::remove_dir_all(&target);
    }
    outcome
}

fn unpack_into(
    zip_path: &Path,
    staging: &Path,
    target: &Path,
    major: u32,
    probe: &impl Fn(&Path) -> Option<u32>,
) -> Result<PathBuf> {
    let file = std::fs::File::open(zip_path)
        .with_context(|| format!("cannot open {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("not a readable zip")?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).context("zip entry unreadable")?;
        let who = entry.name().map(|n| n.to_string()).unwrap_or_default();
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| anyhow::anyhow!("unsafe path in JDK archive: {who}"))?;
        let dest = staging.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&dest)
                .with_context(|| format!("cannot create {}", dest.display()))?;
        } else {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("cannot create {}", parent.display()))?;
            }
            let mut out = std::fs::File::create(&dest)
                .with_context(|| format!("cannot create {}", dest.display()))?;
            std::io::copy(&mut entry, &mut out)
                .with_context(|| format!("failed to extract {who}"))?;
        }
    }

    // ONE top-level dir → rename it to jdk-{major}.
    let mut roots: Vec<PathBuf> = std::fs::read_dir(staging)
        .with_context(|| format!("cannot read {}", staging.display()))?
        .flatten()
        .map(|e| e.path())
        .collect();
    roots.sort();
    let root = match roots.as_slice() {
        [only] if only.is_dir() => only.clone(),
        _ => anyhow::bail!(
            "JDK archive must contain exactly one top-level directory (found {})",
            roots.len()
        ),
    };

    if target.exists() {
        std::fs::remove_dir_all(target)
            .with_context(|| format!("cannot replace {}", target.display()))?;
    }
    std::fs::rename(&root, target)
        .with_context(|| format!("cannot move {} into place", root.display()))?;

    let java_exe = target.join("bin").join(java_exe_name());
    if probe(&java_exe) != Some(major) {
        anyhow::bail!("extracted JDK does not report Java {major}");
    }
    Ok(target.to_path_buf())
}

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
    let push = |p: PathBuf, seen: &mut Vec<PathBuf>, out: &mut Vec<PathBuf>| {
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
    let child = crate::cmd::hidden_command(java_exe)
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
            std::slice::from_ref(&path_dir),
            std::slice::from_ref(&vendor),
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
        // `default_updates_dir()` is relative; point it into the tempdir so a
        // real app's `updates/installed.json` can never steer the auto pick.
        cfg.updates_dir = tmp.path().join("updates");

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

    // -- Task 7: Temurin download + extract --------------------------------

    /// Trimmed real shape of `GET /v3/assets/latest/{major}/hotspot?...`,
    /// including `installer` alongside `package` — only `.package` may win
    /// (the installer is an .exe, never the portable zip we extract).
    fn live_assets_json() -> serde_json::Value {
        serde_json::from_str(
            r#"[{
                "binary": {
                    "architecture": "x64",
                    "image_type": "jdk",
                    "jvm_impl": "hotspot",
                    "os": "windows",
                    "package": {
                        "checksum": "aa11bb22cc33dd44ee55ff667788990011223344556677889900aabbccddeeff",
                        "link": "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13%2B9/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.zip",
                        "name": "OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.zip",
                        "size": 198268411
                    },
                    "installer": {
                        "checksum": "ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100",
                        "link": "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13%2B9/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.exe",
                        "name": "OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.exe",
                        "size": 205000000
                    }
                },
                "release_name": "jdk-21.0.13+9"
            }]"#,
        )
        .unwrap()
    }

    #[test]
    fn temurin_zip_parses_the_live_response_shape() {
        let (link, checksum) = temurin_zip(&live_assets_json()).expect("live shape parses");
        assert!(
            link.ends_with(".zip"),
            "portable zip, not the installer: {link}"
        );
        assert!(
            link.contains("OpenJDK21U-jdk_x64_windows_hotspot"),
            "{link}"
        );
        assert_eq!(
            checksum, "aa11bb22cc33dd44ee55ff667788990011223344556677889900aabbccddeeff",
            "package checksum, not the installer's"
        );

        assert!(temurin_zip(&serde_json::json!([])).is_err(), "empty array");
        assert!(
            temurin_zip(&serde_json::json!([{"binary": {}}])).is_err(),
            "missing package"
        );
        assert!(
            temurin_zip(&serde_json::json!({"binary": {}})).is_err(),
            "not an array"
        );
    }

    /// Write `entries` (stored, no compression) into a zip on disk.
    fn build_zip(path: &Path, entries: &[&str]) {
        use std::io::Write as _;
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for name in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn extract_jdk_strips_the_top_level_dir_and_verifies() {
        let tmp = tempfile::tempdir().unwrap();
        let runtimes = tmp.path().join("runtimes");
        std::fs::create_dir_all(&runtimes).unwrap();
        let zip_path = tmp.path().join("jdk.zip");
        build_zip(&zip_path, &["jdk-9.9.9/bin/java.exe"]);

        // Probe says Java 9 → accepted, archive root renamed to jdk-9.
        let out = extract_jdk(&zip_path, &runtimes, 9, |_| Some(9)).expect("extract");
        assert_eq!(out, runtimes.join("jdk-9"));
        assert!(out.join("bin/java.exe").is_file(), "layout preserved");
        assert!(
            !runtimes.join(".jdk-9.tmp").exists(),
            "staging dir cleaned up"
        );

        // Probe refuses → Err and the installed dir is removed.
        let err = extract_jdk(&zip_path, &runtimes, 9, |_| None)
            .expect_err("probe mismatch must fail")
            .to_string();
        assert!(err.contains("does not report Java 9"), "{err}");
        assert!(
            !runtimes.join("jdk-9").exists(),
            "bad JDK must not be left behind"
        );
    }

    #[test]
    fn extract_rejects_path_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let runtimes = tmp.path().join("runtimes");
        std::fs::create_dir_all(&runtimes).unwrap();
        let zip_path = tmp.path().join("evil.zip");
        build_zip(&zip_path, &["jdk-9.9.9/bin/java.exe", "../evil"]);

        let err = extract_jdk(&zip_path, &runtimes, 9, |_| Some(9))
            .expect_err("traversal entry must fail")
            .to_string();
        assert!(err.contains("unsafe path"), "{err}");
        assert!(!tmp.path().join("evil").exists(), "nothing written outside");
        assert!(!runtimes.join(".jdk-9.tmp").exists(), "staging cleaned");
    }
}
