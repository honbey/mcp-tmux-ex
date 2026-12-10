//! Regression test for hot reload: the watcher must follow the file given via
//! `-c`, not a hardcoded `config.yml`.

use std::time::Duration;

#[tokio::test]
async fn only_the_configured_file_triggers_a_reload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = dir.path().join("custom.yml");
    std::fs::write(&config, "version: 1\n").expect("write config");

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let _watcher = mcp_tmux_ex::watch::watch_config(&config, tx).expect("watcher starts");
    tokio::time::sleep(Duration::from_millis(300)).await;

    std::fs::write(dir.path().join("unrelated.yml"), "version: 1\n").expect("write sibling");
    let missed = tokio::time::timeout(Duration::from_millis(700), rx.recv()).await;
    assert!(missed.is_err(), "a sibling file must not trigger a reload");

    std::fs::write(&config, "version: 2\n").expect("touch config");
    let hit = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
    assert!(
        matches!(hit, Ok(Some(()))),
        "the configured file must trigger a reload"
    );
}
