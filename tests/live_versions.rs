//! Live Fill v3 checks. Never touches a real server directory.
//! Run with: cargo test --test live_versions -- --ignored

use mc_supervisor::config::Config;
use mc_supervisor::versions::{self, BuildSource, PaperSource};

#[tokio::test]
#[ignore = "live network: hits fill.papermc.io and downloads ~55 MB"]
async fn lists_paper_versions_and_stages_latest_stable() {
    let src = PaperSource::new("paper").unwrap();
    let groups = src.versions().await.unwrap();
    assert!(groups
        .iter()
        .any(|g| g.versions.iter().any(|v| v == "1.21.11")));

    let builds = src.builds("1.21.11").await.unwrap();
    let build = versions::latest_stable(&builds).expect("a stable build");
    let target = versions::Target {
        project: "paper".into(),
        mc: "1.21.11".into(),
        build: build.id,
        channel: build.channel,
        sha256: build.sha256.clone(),
    };

    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = Config::with_defaults(tmp.path().join("server"), "server.jar".into());
    cfg.updates_dir = tmp.path().join("updates");
    let mut progress = |_, _| {};
    let staged = versions::stage(&cfg, &src, &target, true, &mut progress)
        .await
        .unwrap();
    assert!(std::fs::metadata(&staged.path).unwrap().len() > 1_000_000);
    assert!(versions::read_staged(&cfg).is_some());
}
