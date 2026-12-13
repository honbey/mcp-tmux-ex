//! The only place that talks to tmux.
//!
//! A private socket (`-L`) with `-f /dev/null` keeps the user's server, key
//! bindings and `default-shell` out; clients run with a sanitized environment,
//! so panes never inherit `BASH_ENV`, `LD_PRELOAD` or the caller's `PATH`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::process::Command;

use crate::config::TmuxConfig;

const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a freshly created pane may take to exec its shell before it is
/// called busy.
const IDLE_SETTLE: Duration = Duration::from_millis(500);
const IDLE_STEP: Duration = Duration::from_millis(20);

#[derive(Debug, Clone)]
pub struct Tmux {
    cfg: Arc<TmuxConfig>,
}

impl Tmux {
    pub fn new(cfg: TmuxConfig) -> Self {
        Self { cfg: Arc::new(cfg) }
    }

    pub fn session(&self) -> &str {
        &self.cfg.session
    }

    fn target(&self, window: &str) -> String {
        format!("{}:{}", self.cfg.session, window)
    }

    fn client(&self) -> Command {
        let mut cmd = Command::new(&self.cfg.path);
        cmd.arg("-L")
            .arg(&self.cfg.socket)
            .arg("-f")
            .arg(&self.cfg.server_config);
        cmd.env_clear();
        let mut env: BTreeMap<String, String> = BTreeMap::new();
        env.insert("PATH".into(), self.cfg.env_path.clone());
        // tmux needs a terminal type even for detached commands.
        env.insert("TERM".into(), "xterm-256color".into());
        // tmux reads $SHELL when it initialises `default-shell`; pinning it to
        // bash means the first window never goes through the user's zsh (and
        // therefore never sources .zshenv).
        env.insert("SHELL".into(), self.cfg.shell.clone());
        for key in &self.cfg.env_passthrough {
            if let Ok(value) = std::env::var(key) {
                env.insert(key.clone(), value);
            }
        }
        cmd.envs(env);
        cmd
    }

    async fn run(&self, args: &[&str]) -> Result<(String, String, bool), String> {
        let mut cmd = self.client();
        cmd.args(args);
        cmd.stdin(std::process::Stdio::null());
        let output = tokio::time::timeout(CLIENT_TIMEOUT, cmd.output())
            .await
            .map_err(|_| format!("tmux {} timed out", args.first().unwrap_or(&"")))?
            .map_err(|e| format!("failed to run tmux: {e}"))?;
        Ok((
            String::from_utf8_lossy(&output.stdout).to_string(),
            String::from_utf8_lossy(&output.stderr).to_string(),
            output.status.success(),
        ))
    }

    /// Start the server (if needed) and apply our global options.
    ///
    /// The session must be created in the same invocation that starts the
    /// server: with no sessions tmux exits immediately (`exit-empty`).
    pub async fn ensure_ready(&self) -> Result<(), String> {
        if !self.session_alive().await {
            let command = std::iter::once(self.cfg.shell.clone())
                .chain(self.cfg.shell_args.iter().cloned())
                .collect::<Vec<_>>()
                .join(" ");
            let (_, stderr, ok) = self
                .run(&[
                    "new-session",
                    "-d",
                    "-s",
                    &self.cfg.session,
                    "-n",
                    "idle",
                    "--",
                    &command,
                ])
                .await?;
            if !ok && !stderr.contains("duplicate session") {
                return Err(format!("tmux new-session failed: {stderr}"));
            }
        }
        let default_command = std::iter::once(self.cfg.shell.clone())
            .chain(self.cfg.shell_args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        let options: [(&str, String); 3] = [
            ("default-shell", self.cfg.shell.clone()),
            ("default-command", default_command),
            ("history-limit", self.cfg.history_limit.to_string()),
        ];
        for (key, value) in options {
            let (_, stderr, ok) = self.run(&["set-option", "-g", key, &value]).await?;
            if !ok {
                return Err(format!("tmux set-option {key} failed: {stderr}"));
            }
        }
        Ok(())
    }

    pub async fn session_alive(&self) -> bool {
        let target = format!("={}", self.cfg.session);
        matches!(
            self.run(&["has-session", "-t", &target]).await,
            Ok((_, _, true))
        )
    }

    pub async fn list_windows(&self) -> Vec<String> {
        let target = format!("={}", self.cfg.session);
        match self
            .run(&["list-windows", "-t", &target, "-F", "#{window_name}"])
            .await
        {
            Ok((stdout, _, true)) => stdout
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Creates the window if it does not exist. `cwd` must already be validated.
    pub async fn ensure_window(&self, window: &str, cwd: &Path) -> Result<(), String> {
        if self.list_windows().await.iter().any(|w| w == window) {
            return Ok(());
        }
        let target = format!("{}:", self.cfg.session);
        let cwd = cwd.to_string_lossy().to_string();
        let (_, stderr, ok) = self
            .run(&["new-window", "-d", "-t", &target, "-n", window, "-c", &cwd])
            .await?;
        if !ok {
            // A concurrent caller may have created it first.
            if self.list_windows().await.iter().any(|w| w == window) {
                return Ok(());
            }
            return Err(format!("tmux new-window '{window}' failed: {stderr}"));
        }
        Ok(())
    }

    /// PID of the pane's own process. `None` when the window is gone. The
    /// idle probe never types into the pane.
    async fn pane_pid(&self, window: &str) -> Option<u32> {
        let target = self.target(window);
        let (stdout, _, ok) = self
            .run(&["display-message", "-p", "-t", &target, "#{pane_pid}"])
            .await
            .ok()?;
        if !ok {
            return None;
        }
        stdout.trim().parse().ok()
    }

    /// Probes until the pane is idle, up to `IDLE_SETTLE`. A window that was
    /// just created forks its shell before exec, so one immediate probe can
    /// still see the server's image: the pane is not busy, the shell is not
    /// there yet. A genuinely busy window just costs the settle time once.
    pub async fn wait_idle(&self, window: &str) -> bool {
        let deadline = std::time::Instant::now() + IDLE_SETTLE;
        loop {
            if self.is_idle(window).await {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(IDLE_STEP).await;
        }
    }

    pub async fn is_idle(&self, window: &str) -> bool {
        let Some(pid) = self.pane_pid(window).await else {
            return false;
        };
        let shell = Path::new(&self.cfg.shell)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "bash".into());
        // `#{pane_current_command}` is not used: tmux 3.6 reports "tmux" for a
        // fresh pane. The process name comes from /proc instead. A child shell
        // cannot pass the second half: its process group becomes the
        // terminal's foreground group, so tpgid no longer equals the pane
        // shell's own group.
        let probe = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| stat_comm_pgrp_tpgid(&stat));
        probe
            .as_ref()
            .is_some_and(|(comm, pgrp, tpgid)| *comm == shell && tpgid == pgrp)
    }

    /// Sends one line literally and presses Enter. `-l` stops tmux from
    /// interpreting words like `Enter` as key names.
    pub async fn send_line(&self, window: &str, line: &str) -> Result<(), String> {
        let target = self.target(window);
        let (_, stderr, ok) = self
            .run(&["send-keys", "-t", &target, "-l", "--", line])
            .await?;
        if !ok {
            return Err(format!("tmux send-keys failed: {stderr}"));
        }
        let (_, stderr, ok) = self.run(&["send-keys", "-t", &target, "Enter"]).await?;
        if !ok {
            return Err(format!("tmux send-keys Enter failed: {stderr}"));
        }
        Ok(())
    }

    pub async fn capture(&self, window: &str, lines: usize) -> Result<String, String> {
        let target = self.target(window);
        let start = format!("-{lines}");
        let (stdout, stderr, ok) = self
            .run(&["capture-pane", "-p", "-J", "-t", &target, "-S", &start])
            .await?;
        if !ok {
            return Err(format!("tmux capture-pane failed: {stderr}"));
        }
        Ok(stdout)
    }

    pub async fn interrupt(&self, window: &str) -> Result<(), String> {
        let target = self.target(window);
        let (_, stderr, ok) = self.run(&["send-keys", "-t", &target, "C-c"]).await?;
        if !ok {
            return Err(format!("tmux interrupt failed: {stderr}"));
        }
        Ok(())
    }

    pub async fn kill_window(&self, window: &str) {
        let target = self.target(window);
        let _ = self.run(&["kill-window", "-t", &target]).await;
    }
}

/// `/proc/<pid>/stat`: `comm`, `pgrp` and `tpgid`. The comm is parenthesised
/// and may itself contain spaces and parentheses, so it is read between the
/// first `(` and the last `)`.
fn stat_comm_pgrp_tpgid(stat: &str) -> Option<(String, i32, i32)> {
    let (head, rest) = stat.rsplit_once(')')?;
    let comm = head.get(head.find('(')? + 1..)?.to_string();
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    let _ppid = fields.next()?;
    let pgrp = fields.next()?.parse().ok()?;
    let _session = fields.next()?;
    let _tty_nr = fields.next()?;
    let tpgid = fields.next()?.parse().ok()?;
    Some((comm, pgrp, tpgid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comm_pgrp_and_tpgid_around_a_comm_with_spaces() {
        let stat = "123 (bash (x)) S 1 123 123 34816 456 0 0";
        assert_eq!(
            stat_comm_pgrp_tpgid(stat),
            Some(("bash (x)".into(), 123, 456))
        );
        let stat = "123 (bash) S 1 123 123 34816 123 0 0";
        assert_eq!(stat_comm_pgrp_tpgid(stat), Some(("bash".into(), 123, 123)));
    }
}
