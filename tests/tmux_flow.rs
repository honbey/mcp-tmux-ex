//! End-to-end tests through a real tmux server on a private socket.
//! Skipped silently when tmux is not installed.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mcp_tmux_ex::audit::AuditLog;
use mcp_tmux_ex::config::Config;
use mcp_tmux_ex::exec::{App, Runtime};
use mcp_tmux_ex::tmux::Tmux;

fn tmux_available() -> bool {
    let ok = Path::new("/usr/bin/tmux").is_file();
    if !ok {
        eprintln!("skipping: /usr/bin/tmux not found");
    }
    ok
}

fn setup() -> Option<(tempfile::TempDir, Arc<App>, String)> {
    setup_opts(false).map(|(dir, app, socket, _)| (dir, app, socket))
}

fn setup_opts(
    with_audit: bool,
) -> Option<(
    tempfile::TempDir,
    Arc<App>,
    String,
    Option<std::path::PathBuf>,
)> {
    if !tmux_available() {
        return None;
    }
    let dir = tempfile::tempdir().ok()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    let socket = format!("mcp-test-{suffix}");
    let session = format!("mcp-test-{suffix}");
    let body = format!(
        r#"version: 1
server:
  name: test
  transport: stdio
tmux:
  path: /usr/bin/tmux
  socket: {socket}
  session: {session}
execution:
  timeout_seconds: 10
  max_output_chars: 4000
  capture_lines: 50
raw:
  enabled: true
  timeout_seconds: 5
  window: raw-win
groups:
  containers:
    - {{name: app-one, tag: 2.0.0}}
commands:
  - name: say
    program: /bin/echo
    args: ["hello", "${{who}}"]
    params:
      who: {{type: string, max_len: 32}}
    timeout_seconds: 5
  - name: sleepy
    program: /bin/sleep
    args: ["${{secs}}"]
    params:
      secs: {{type: integer, min: 1, max: 30}}
    timeout_seconds: 1
  - name: quiet_ok
    program: /bin/true
    args: []
    timeout_seconds: 5
  - name: quiet_fail
    program: /bin/false
    args: []
    timeout_seconds: 5
  - name: interactive_bash
    program: /bin/bash
    args: []
    timeout_seconds: 1
  - name: noisy
    program: /bin/seq
    args: ["1", "400"]
    timeout_seconds: 5
  - name: sleepy_long
    program: /bin/sleep
    args: ["5"]
    timeout_seconds: 30
  - name: pull_versioned
    program: /bin/echo
    args: ["${{name}}:${{tag}}"]
    params:
      name: {{group: containers}}
      tag:
        type: string
        validators: [tag_increasing]
    timeout_seconds: 5
"#
    );
    let path = dir.path().join("config.yml");
    let mut f = std::fs::File::create(&path).ok()?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
        .ok()?;
    f.write_all(body.as_bytes()).ok()?;
    let cfg = Config::load(&path).ok()?;
    let runtime = Runtime {
        tmux: Tmux::new(cfg.tmux.clone()),
        config: cfg,
        binary_dir: dir.path().to_path_buf(),
    };
    let audit_path = with_audit.then(|| dir.path().join("audit.jsonl"));
    let audit = match &audit_path {
        Some(path) => AuditLog::new(Some(path.clone())),
        None => AuditLog::disabled(),
    };
    let app = App::new(runtime, audit);
    Some((dir, app, socket, audit_path))
}

fn cleanup(socket: &str) {
    let _ = std::process::Command::new("/usr/bin/tmux")
        .args(["-L", socket, "kill-server"])
        .output();
}

fn params(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_a_command_and_returns_its_output() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    let result = app
        .clone()
        .run_command("say", params(&[("who", "world")]), true, None, "test")
        .await;
    cleanup(&socket);
    assert_eq!(result.status, "ok", "{result:?}");
    assert_eq!(result.exit_code, Some(0));
    let output = result.output.unwrap_or_default();
    assert!(output.contains("hello world"), "output was {output:?}");
    assert_eq!(result.window.as_deref(), Some("cmd-say"));
}

#[tokio::test(flavor = "multi_thread")]
async fn same_command_is_serial() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    let first = app
        .clone()
        .run_command("sleepy", params(&[("secs", "3")]), false, None, "test")
        .await;
    assert_eq!(first.status, "running", "{first:?}");

    let second = app
        .clone()
        .run_command("sleepy", params(&[("secs", "1")]), false, None, "test")
        .await;
    assert_eq!(second.status, "busy", "{second:?}");

    let id = first.invocation_id.expect("invocation id");
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut final_status = String::new();
    let mut final_reason = None;
    while Instant::now() < deadline {
        let polled = app.poll(&id, None).await;
        final_status = polled.status.clone();
        if final_status != "running" {
            final_reason = polled.reason.clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cleanup(&socket);
    // timeout_seconds is 1, so the 3s sleep must be interrupted.
    assert_eq!(final_status, "timeout");
    assert!(
        final_reason.unwrap_or_default().contains("timed out"),
        "timeout must explain itself"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_bash_is_not_idle() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    // The inner bash keeps running after Ctrl-C. The idle probe must not
    // mistake its process name for the pane shell and type the next command
    // into it.
    let first = app
        .clone()
        .run_command("interactive_bash", BTreeMap::new(), true, None, "test")
        .await;
    assert_eq!(first.status, "timeout", "{first:?}");

    let second = app
        .clone()
        .run_command("interactive_bash", BTreeMap::new(), true, None, "test")
        .await;
    cleanup(&socket);
    assert_eq!(second.status, "busy", "{second:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rejects_unknown_and_out_of_group_values() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    let unknown = app
        .clone()
        .run_command("nope", BTreeMap::new(), true, None, "test")
        .await;
    assert_eq!(unknown.status, "rejected");

    let bad = app
        .clone()
        .run_command("say", params(&[("who", "x\ny")]), true, None, "test")
        .await;
    assert_eq!(bad.status, "rejected");
    cleanup(&socket);
}

#[tokio::test(flavor = "multi_thread")]
async fn raw_mode_rejects_denied_programs() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    let denied = app
        .clone()
        .run_raw("echo ok; reboot", true, None, "test")
        .await;
    assert_eq!(denied.status, "rejected", "{denied:?}");

    let ok = app
        .clone()
        .run_raw("echo raw-hello", true, None, "test")
        .await;
    cleanup(&socket);
    assert_eq!(ok.status, "ok", "{ok:?}");
    assert!(ok.output.unwrap_or_default().contains("raw-hello"));
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_output_does_not_reuse_previous_scrollback() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    let first = app
        .clone()
        .run_raw("echo OLD-OUTPUT", true, None, "test")
        .await;
    assert_eq!(first.status, "ok", "{first:?}");
    assert!(first.output.unwrap_or_default().contains("OLD-OUTPUT"));

    // Longer than one poll interval and silent: without a completion-aware
    // fallback this returns the previous run's scrollback.
    let second = app.clone().run_raw("sleep 0.5", true, None, "test").await;
    cleanup(&socket);
    assert_eq!(second.status, "ok", "{second:?}");
    assert_eq!(second.output.as_deref(), Some(""), "{second:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_code_is_reported_even_without_output() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    let ok = app
        .clone()
        .run_command("quiet_ok", BTreeMap::new(), true, None, "test")
        .await;
    let fail = app
        .clone()
        .run_command("quiet_fail", BTreeMap::new(), true, None, "test")
        .await;
    cleanup(&socket);
    assert_eq!(ok.status, "ok", "{ok:?}");
    assert_eq!(ok.exit_code, Some(0), "{ok:?}");
    assert_eq!(ok.output.as_deref(), Some(""), "{ok:?}");
    assert_eq!(fail.status, "failed", "{fail:?}");
    assert_eq!(fail.exit_code, Some(1), "{fail:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn noisy_command_still_reports_exit_code() {
    // 400 lines > capture_lines (50), so the start marker scrolls out of view.
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    let result = app
        .clone()
        .run_command("noisy", BTreeMap::new(), true, None, "test")
        .await;
    cleanup(&socket);
    assert_eq!(result.status, "ok", "{result:?}");
    assert_eq!(result.exit_code, Some(0), "{result:?}");
    assert!(result.output.unwrap_or_default().contains("400"));
}

#[tokio::test(flavor = "multi_thread")]
async fn tag_increasing_is_enforced_at_call_time() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    let mut older = BTreeMap::new();
    older.insert("name".to_string(), "app-one".to_string());
    older.insert("tag".to_string(), "1.9.9".to_string());
    let rejected = app
        .clone()
        .run_command("pull_versioned", older, true, None, "test")
        .await;
    assert_eq!(rejected.status, "rejected", "{rejected:?}");
    assert!(
        rejected.reason.unwrap_or_default().contains("older"),
        "older tag must be explained"
    );

    let mut newer = BTreeMap::new();
    newer.insert("name".to_string(), "app-one".to_string());
    newer.insert("tag".to_string(), "2.1.0".to_string());
    let accepted = app
        .clone()
        .run_command("pull_versioned", newer, true, None, "test")
        .await;
    cleanup(&socket);
    assert_eq!(accepted.status, "ok", "{accepted:?}");
    assert!(
        accepted
            .output
            .unwrap_or_default()
            .contains("app-one:2.1.0")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_raw_command_is_rejected() {
    let Some((_dir, app, socket)) = setup() else {
        return;
    };
    // An empty command would compose to `( cd … &&  )`, a syntax error that
    // never reaches the completion marker.
    let result = app.clone().run_raw("   ", true, None, "test").await;
    cleanup(&socket);
    assert_eq!(result.status, "rejected", "{result:?}");
    assert!(
        result.reason.unwrap_or_default().contains("empty"),
        "empty raw command must explain itself"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn every_outcome_writes_one_audit_line() {
    let Some((_dir, app, socket, Some(audit))) = setup_opts(true) else {
        return;
    };

    let mut who = BTreeMap::new();
    who.insert("who".to_string(), "audit".to_string());
    let ok = app
        .clone()
        .run_command("say", who, true, None, "test")
        .await;
    assert_eq!(ok.status, "ok", "{ok:?}");

    // Missing required parameter: rejected before tmux.
    let rejected = app
        .clone()
        .run_command("say", BTreeMap::new(), true, None, "test")
        .await;
    assert_eq!(rejected.status, "rejected", "{rejected:?}");

    // Second call while the first still runs: busy, and audited.
    let first = app
        .clone()
        .run_command("sleepy_long", BTreeMap::new(), false, None, "test")
        .await;
    assert_eq!(first.status, "running", "{first:?}");
    let busy = app
        .clone()
        .run_command("sleepy_long", BTreeMap::new(), true, None, "test")
        .await;
    assert_eq!(busy.status, "busy", "{busy:?}");

    let id = first.invocation_id.expect("invocation id");
    let cancelled = app.cancel(&id, "test").await;
    assert_eq!(cancelled.status, "running", "{cancelled:?}");

    cleanup(&socket);
    tokio::time::sleep(Duration::from_millis(400)).await;

    let text = std::fs::read_to_string(&audit).expect("audit written");
    for expected in [
        "\"result\":\"ok\"",
        "\"result\":\"rejected\"",
        "\"result\":\"busy\"",
        "\"result\":\"cancelled\"",
    ] {
        assert!(text.contains(expected), "missing {expected} in:\n{text}");
    }
    // Refusals name the window they were aimed at, so the log can be tied to
    // a tmux target.
    let busy_line = text
        .lines()
        .find(|l| l.contains("\"result\":\"busy\""))
        .expect("busy record");
    assert!(
        busy_line.contains("\"window\":\"cmd-sleepy_long\""),
        "{busy_line}"
    );
    let rejected_line = text
        .lines()
        .find(|l| l.contains("\"result\":\"rejected\""))
        .expect("rejected record");
    assert!(
        rejected_line.contains("\"window\":\"cmd-say\""),
        "{rejected_line}"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&audit)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(
        mode & 0o077,
        0,
        "audit log must not be world readable: {mode:o}"
    );
}
