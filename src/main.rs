use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;

use mcp_tmux_ex::audit::AuditLog;
use mcp_tmux_ex::config::Config;
use mcp_tmux_ex::exec::{App, Runtime};
use mcp_tmux_ex::state::StateStore;
use mcp_tmux_ex::tmux::Tmux;

#[derive(Parser, Debug)]
#[command(
    name = "mcp-tmux-ex",
    version,
    about = "MCP server for config-declared commands executed in tmux"
)]
struct Cli {
    /// Path to config.yml (default: next to the binary).
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// Load, validate and print a summary, then exit.
    #[arg(long)]
    check_config: bool,
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let path = match resolve_config_path(cli.config) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let cfg = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };

    // The state file is mutable and written by the server, so a corrupt one
    // must not be mistaken for an empty store: fail before serving.
    let state = match StateStore::load(state_path(&cfg)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };

    if cli.check_config {
        print_summary(&cfg, &path, &state);
        return std::process::ExitCode::SUCCESS;
    }

    if let Err(e) = mcp_tmux_ex::security::ensure_not_root() {
        eprintln!("error: {e}");
        return std::process::ExitCode::FAILURE;
    }

    let binary_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));

    let audit = if cfg.audit.enabled {
        AuditLog::new(Some(audit_path(&cfg)))
    } else {
        AuditLog::disabled()
    };

    print_summary(&cfg, &path, &state);
    let runtime = Runtime {
        tmux: Tmux::new(cfg.tmux.clone()),
        config: cfg,
        binary_dir,
    };
    let app = App::new(runtime, audit);
    app.set_state(state);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build tokio runtime");

    let result = rt.block_on(async {
        spawn_reload(app.clone(), path.clone());
        mcp_tmux_ex::mcp::serve(app).await
    });

    if let Err(e) = result {
        eprintln!("error: {e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn resolve_config_path(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        return Ok(p);
    }
    if let Ok(p) = std::env::var("MCP_TMUX_EX_CONFIG")
        && !p.trim().is_empty()
    {
        return Ok(PathBuf::from(p));
    }
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate binary: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "cannot determine binary directory".to_string())?;
    let default = dir.join("config.yml");
    if default.is_file() {
        Ok(default)
    } else {
        Err(format!(
            "config.yml not found at {}; pass -c/--config or set MCP_TMUX_EX_CONFIG",
            default.display()
        ))
    }
}

fn audit_path(cfg: &Config) -> PathBuf {
    if let Some(p) = &cfg.audit.path {
        return PathBuf::from(expand_home(p));
    }
    let base = std::env::var("XDG_STATE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".local/state"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("mcp-tmux-ex").join("audit.jsonl")
}

fn expand_home(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return format!("{home}/{rest}");
    }
    p.to_string()
}

/// `state.path` may be relative; it is then resolved against the config file's
/// directory so `config.yml` and `state.yml` can sit side by side. The result is
/// always absolute, which is what the store requires.
fn state_path(cfg: &Config) -> Option<PathBuf> {
    let path = PathBuf::from(expand_home(cfg.state.path.as_deref()?));
    if path.is_absolute() {
        return Some(path);
    }
    let parent = cfg
        .source_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty());
    let joined = match parent {
        Some(parent) => parent.join(path),
        None => path,
    };
    if joined.is_absolute() {
        Some(joined)
    } else {
        std::env::current_dir().ok().map(|cwd| cwd.join(joined))
    }
}

fn print_summary(cfg: &Config, path: &Path, state: &StateStore) {
    let enabled = cfg.commands.iter().filter(|c| c.enabled).count();
    eprintln!("mcp-tmux-ex {}", env!("CARGO_PKG_VERSION"));
    eprintln!("config: {} ({})", path.display(), cfg.digest);
    eprintln!(
        "commands: {enabled} enabled, groups: {}, raw: {}",
        cfg.groups.len(),
        if cfg.raw.enabled { "on" } else { "off" }
    );
    if let Some(spath) = &state.path {
        eprintln!("state: {} ({} keys)", spath.display(), state.values.len());
    }
    for cmd in cfg.commands.iter().filter(|c| c.enabled) {
        eprintln!(
            "  - {:<20} -> tmux window cmd-{} ({}s)",
            cmd.name,
            cmd.name,
            cmd.timeout(cfg)
        );
    }
}

fn spawn_reload(app: Arc<App>, path: PathBuf) {
    tokio::spawn(async move {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let _watcher = match mcp_tmux_ex::watch::watch_config(&path, tx) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("warning: config watcher disabled: {e}");
                None
            }
        };
        let mut sig = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();
        let mut last_attempt: Option<String> = None;

        loop {
            tokio::select! {
                Some(()) = rx.recv() => {
                    // Debounce bursts of filesystem events.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    while rx.try_recv().is_ok() {}
                    reload(&app, &path, &mut last_attempt);
                }
                _ = async {
                    match sig.as_mut() {
                        Some(s) => { s.recv().await; }
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    reload(&app, &path, &mut last_attempt);
                }
            }
        }
    });
}

fn reload(app: &Arc<App>, path: &Path, last_attempt: &mut Option<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let digest = mcp_tmux_ex::config::digest_of_text(&text);
    let current = app.snapshot();
    if last_attempt.as_deref() == Some(digest.as_str()) || current.config.digest == digest {
        // The config text is unchanged, but the token source may have rotated;
        // SIGHUP must still pick it up.
        rotate_token(app, &current.config);
        if current.config.digest == digest {
            // A failed attempt may have set a warning; reverting the file to
            // the running config must clear it.
            let app = app.clone();
            tokio::spawn(async move {
                *app.warning.write().await = None;
            });
        }
        return;
    }
    *last_attempt = Some(digest);
    match Config::load(path) {
        Ok(cfg) => {
            if let Some(field) = restart_required(&current.config, &cfg) {
                let warning = format!(
                    "{field} changed; restart the server to apply it (the previous config is still active)"
                );
                eprintln!("config reload rejected: {warning}");
                let app = app.clone();
                tokio::spawn(async move {
                    *app.warning.write().await = Some(warning);
                });
                return;
            }
            let digest = cfg.digest.clone();
            let audit = if cfg.audit.enabled {
                AuditLog::new(Some(audit_path(&cfg)))
            } else {
                AuditLog::disabled()
            };
            // Same rule as startup: a broken state file keeps the previous
            // runtime instead of silently emptying the store.
            let state = match StateStore::load(state_path(&cfg)) {
                Ok(v) => v,
                Err(e) => {
                    let warning = format!("state file reload rejected: {e}");
                    eprintln!("config reload rejected: {warning}");
                    let app = app.clone();
                    tokio::spawn(async move {
                        *app.warning.write().await = Some(warning);
                    });
                    return;
                }
            };
            let tmux = Tmux::new(cfg.tmux.clone());
            let binary_dir = current.binary_dir.clone();
            let old_tmux = current.tmux.clone();
            let removed = app.install(Runtime {
                config: cfg,
                tmux,
                binary_dir,
            });
            app.set_audit(audit);
            app.set_state(state);
            tokio::spawn({
                let app = app.clone();
                let old_tmux = old_tmux.clone();
                async move {
                    *app.warning.write().await = None;
                    for window in removed {
                        let app = app.clone();
                        let old_tmux = old_tmux.clone();
                        tokio::spawn(async move {
                            // A removed template must not kill an in-flight
                            // command: wait for the window to go idle (up to
                            // ten minutes) and only then close it.
                            for _ in 0..600 {
                                if !app.window_busy(&window) {
                                    break;
                                }
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                            if app.window_busy(&window) {
                                eprintln!(
                                    "mcp-tmux-ex: window '{window}' is still running; leaving it open"
                                );
                                return;
                            }
                            old_tmux.kill_window(&window).await;
                        });
                    }
                }
            });
            // Rotate the bearer token without a restart, using the config that
            // is now installed.
            rotate_token(app, &app.snapshot().config);
            eprintln!("config reloaded ({digest})");
        }
        Err(e) => {
            eprintln!("config reload rejected, keeping the previous one: {e}");
            let app = app.clone();
            tokio::spawn(async move {
                *app.warning.write().await = Some(e);
            });
        }
    }
}

fn rotate_token(app: &Arc<App>, cfg: &Config) {
    match mcp_tmux_ex::mcp::load_token(cfg) {
        Ok(token) => app.auth_token.store(token.map(Arc::new)),
        Err(e) => eprintln!("mcp-tmux-ex: keeping the previous bearer token: {e}"),
    }
}

/// Fields baked into the running transport. A reload cannot apply them, so it
/// is rejected instead of reporting success while the listener stays put.
fn restart_required(current: &Config, next: &Config) -> Option<&'static str> {
    fn same_set(a: &[String], b: &[String]) -> bool {
        let mut a = a.to_vec();
        let mut b = b.to_vec();
        a.sort();
        b.sort();
        a == b
    }
    if current.server.transport != next.server.transport {
        return Some("server.transport");
    }
    if current.server.host != next.server.host {
        return Some("server.host");
    }
    if current.server.port != next.server.port {
        return Some("server.port");
    }
    if !same_set(&current.server.allowed_hosts, &next.server.allowed_hosts) {
        return Some("server.allowed_hosts");
    }
    if !same_set(
        &current.server.allowed_origins,
        &next.server.allowed_origins,
    ) {
        return Some("server.allowed_origins");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcp_tmux_ex::audit::AuditRecord;
    use mcp_tmux_ex::config::Transport;
    use std::os::unix::fs::PermissionsExt;

    fn write_config(path: &Path, body: &str) {
        std::fs::write(path, body).expect("write config");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    }

    fn test_app(dir: &Path, path: &Path) -> Arc<App> {
        let cfg = Config::load(path).expect("config loads");
        App::new(
            Runtime {
                tmux: Tmux::new(cfg.tmux.clone()),
                config: cfg,
                binary_dir: dir.to_path_buf(),
            },
            AuditLog::disabled(),
        )
    }

    #[test]
    fn a_relative_state_path_follows_the_config_directory() {
        let mut cfg: Config = serde_yaml_ng::from_str(
            "version: 1\nserver: {name: t, transport: stdio}\nstate: {path: state.yml}\n",
        )
        .expect("config parses");
        cfg.source_path = PathBuf::from("/etc/mcp/config.yml");
        assert_eq!(state_path(&cfg), Some(PathBuf::from("/etc/mcp/state.yml")));

        cfg.state.path = Some("/var/lib/state.yml".into());
        assert_eq!(state_path(&cfg), Some(PathBuf::from("/var/lib/state.yml")));
    }

    #[test]
    fn rotates_the_bearer_token_from_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let token_path = dir.path().join("token");
        std::fs::write(&token_path, "one").expect("write token");
        let yaml = format!(
            "version: 1\nserver:\n  name: test\n  transport: stdio\n  auth:\n    bearer_token_file: {}\n",
            token_path.display()
        );
        let cfg: Config = serde_yaml_ng::from_str(&yaml).expect("config parses");
        let app = App::new(
            Runtime {
                tmux: Tmux::new(cfg.tmux.clone()),
                config: cfg,
                binary_dir: dir.path().to_path_buf(),
            },
            AuditLog::disabled(),
        );

        rotate_token(&app, &app.snapshot().config);
        assert_eq!(
            app.auth_token.load_full().map(|t| (*t).clone()).as_deref(),
            Some("one")
        );

        std::fs::write(&token_path, "two").expect("rewrite token");
        rotate_token(&app, &app.snapshot().config);
        assert_eq!(
            app.auth_token.load_full().map(|t| (*t).clone()).as_deref(),
            Some("two")
        );
    }

    #[tokio::test]
    async fn reload_rejects_a_transport_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.yml");
        write_config(
            &path,
            "version: 1\nserver:\n  name: t\n  transport: stdio\n",
        );
        let app = test_app(dir.path(), &path);

        write_config(
            &path,
            "version: 1\nserver:\n  name: t\n  transport: http\n  port: 8123\n",
        );
        let mut last = None;
        reload(&app, &path, &mut last);
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(app.snapshot().config.server.transport, Transport::Stdio);
        let warning = app.warning.read().await.clone().unwrap_or_default();
        assert!(warning.contains("server.transport"), "{warning}");
    }

    #[tokio::test]
    async fn reload_clears_a_stale_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.yml");
        let active = "version: 1\nserver:\n  name: t\n  transport: stdio\n";
        write_config(&path, active);
        let app = test_app(dir.path(), &path);

        write_config(&path, "version: 2\nserver:\n  name: t\n");
        let mut last = None;
        reload(&app, &path, &mut last);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(app.warning.read().await.is_some(), "broken config warns");

        write_config(&path, active);
        reload(&app, &path, &mut last);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            app.warning.read().await.is_none(),
            "reverting to the running config clears the warning"
        );
    }

    #[tokio::test]
    async fn reload_switches_the_audit_log() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.yml");
        write_config(
            &path,
            "version: 1\nserver:\n  name: t\n  transport: stdio\naudit:\n  enabled: false\n",
        );
        let app = test_app(dir.path(), &path);

        let audit_path = dir.path().join("audit.jsonl");
        write_config(
            &path,
            &format!(
                "version: 1\nserver:\n  name: t\n  transport: stdio\naudit:\n  enabled: true\n  path: {}\n",
                audit_path.display()
            ),
        );
        let mut last = None;
        reload(&app, &path, &mut last);

        app.audit.load_full().write_blocking(AuditRecord {
            ts: "2026-01-01T00:00:00Z".into(),
            id: "inv_test".into(),
            command: "x".into(),
            params: None,
            argv: vec!["x".into()],
            session: "s".into(),
            window: "cmd-x".into(),
            result: "ok".into(),
            exit: Some(0),
            reason: None,
            ms: 0,
            bytes: 0,
            config: "sha256:0".into(),
            peer: "stdio".into(),
        });

        let text = std::fs::read_to_string(&audit_path).expect("new audit log written");
        assert!(text.contains("\"result\":\"ok\""), "{text}");
    }
}
