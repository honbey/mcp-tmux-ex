//! Execution scheduling: one window per command, serial per window, with
//! bounded output and a JSONL audit record for every attempt.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use serde::Serialize;
use tokio::sync::{Mutex, OwnedMutexGuard, RwLock};

use crate::audit::{AuditLog, AuditRecord, rfc3339_now};
use crate::config::{CommandTemplate, Config};
use crate::render;
use crate::security;
use crate::state::StateStore;
use crate::tmux::Tmux;

pub const POLL_INTERVAL: Duration = Duration::from_millis(100);

pub struct Runtime {
    pub config: Config,
    pub tmux: Tmux,
    pub binary_dir: PathBuf,
}

impl Runtime {
    pub fn default_cwd(&self) -> PathBuf {
        self.binary_dir.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    Ok,
    Failed,
    Timeout,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Running => "running",
            Status::Ok => "ok",
            Status::Failed => "failed",
            Status::Timeout => "timeout",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Invocation {
    pub id: String,
    pub command: String,
    pub window: String,
    pub status: Status,
    pub output: String,
    pub exit_code: Option<i32>,
    /// Why it ended this way (timeout, send failure); `None` on a clean run.
    pub reason: Option<String>,
    pub started: Instant,
    pub finished: Option<Instant>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Truncation {
    pub chars: usize,
    pub kept: usize,
    pub lines_kept: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<Truncation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl RunResult {
    fn simple(status: &str, reason: impl Into<String>) -> Self {
        Self {
            invocation_id: None,
            status: status.into(),
            exit_code: None,
            window: None,
            output: None,
            truncated: None,
            reason: Some(reason.into()),
        }
    }
}

/// Finished invocations are kept for polling, but only this many at a time and
/// no longer than this.
const MAX_INVOCATIONS: usize = 200;
const INVOCATION_TTL: Duration = Duration::from_secs(3600);

pub struct App {
    pub runtime: ArcSwap<Runtime>,
    /// Bearer token, refreshed on config reload so rotation does not need a
    /// restart.
    pub auth_token: Arc<arc_swap::ArcSwapOption<String>>,
    pub invocations: RwLock<HashMap<String, Invocation>>,
    locks: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
    holders: StdMutex<HashMap<String, String>>,
    pub warning: RwLock<Option<String>>,
    /// Swapped on reload so `audit.*` changes apply without a restart.
    pub audit: ArcSwap<AuditLog>,
    /// The key-value store the `state_*` tools maintain.
    pub state: ArcSwap<StateStore>,
    state_lock: Mutex<()>,
}

struct Launch<'a> {
    command: &'a str,
    window: &'a str,
    /// Template program, re-validated right before sending. `None` for raw.
    program: Option<String>,
    line: String,
    argv: Vec<String>,
    params: Option<BTreeMap<String, String>>,
    cwd: PathBuf,
    timeout_seconds: u64,
}

impl App {
    pub fn new(runtime: Runtime, audit: AuditLog) -> Arc<Self> {
        Arc::new(Self {
            runtime: ArcSwap::from_pointee(runtime),
            auth_token: Arc::new(arc_swap::ArcSwapOption::empty()),
            invocations: RwLock::new(HashMap::new()),
            locks: StdMutex::new(HashMap::new()),
            holders: StdMutex::new(HashMap::new()),
            warning: RwLock::new(None),
            audit: ArcSwap::from_pointee(audit),
            state: ArcSwap::from_pointee(StateStore::disabled()),
            state_lock: Mutex::new(()),
        })
    }

    pub fn set_audit(&self, audit: AuditLog) {
        self.audit.store(Arc::new(audit));
    }

    pub fn set_state(&self, state: StateStore) {
        self.state.store(Arc::new(state));
    }

    pub fn state_snapshot(&self) -> Arc<StateStore> {
        self.state.load_full()
    }

    /// Writes one key, returning its previous value. Disk is written before
    /// the in-memory map changes, so a failed write leaves both agreeing on
    /// the old contents. A missing `state.path` is a rejection, not a no-op:
    /// the caller asked to persist something that cannot be persisted.
    pub async fn state_set(
        &self,
        key: &str,
        value: &str,
        peer: &str,
    ) -> Result<Option<String>, String> {
        let _guard = self.state_lock.lock().await;
        let base = self.state.load_full();
        if base.path.is_none() {
            let reason = "state.path is not configured in config.yml".to_string();
            self.audit_state(
                "state_set",
                key,
                value.len(),
                0,
                "rejected",
                Some(reason.clone()),
                peer,
            )
            .await;
            return Err(reason);
        }
        let mut next = (*base).clone();
        let previous = match next.set(key, value) {
            Ok(previous) => previous,
            Err(e) => {
                self.audit_state(
                    "state_set",
                    key,
                    value.len(),
                    0,
                    "rejected",
                    Some(e.clone()),
                    peer,
                )
                .await;
                return Err(e);
            }
        };
        let started = Instant::now();
        let saved = next.clone();
        let written = tokio::task::spawn_blocking(move || saved.save()).await;
        let ms = started.elapsed().as_millis();
        let (result, reason) = match written {
            Ok(Ok(())) => ("ok", None),
            Ok(Err(e)) => ("failed", Some(e)),
            Err(e) => ("failed", Some(format!("writer task failed: {e}"))),
        };
        self.audit_state(
            "state_set",
            key,
            value.len(),
            ms,
            result,
            reason.clone(),
            peer,
        )
        .await;
        if let Some(e) = reason {
            return Err(e);
        }
        self.state.store(Arc::new(next));
        Ok(previous)
    }

    /// Deletes one key, returning the value it held. Deleting a missing key is
    /// a no-op and does not touch the file.
    pub async fn state_delete(&self, key: &str, peer: &str) -> Result<Option<String>, String> {
        let _guard = self.state_lock.lock().await;
        let base = self.state.load_full();
        if base.path.is_none() {
            let reason = "state.path is not configured in config.yml".to_string();
            self.audit_state(
                "state_delete",
                key,
                0,
                0,
                "rejected",
                Some(reason.clone()),
                peer,
            )
            .await;
            return Err(reason);
        }
        let mut next = (*base).clone();
        let Some(previous) = next.remove(key) else {
            return Ok(None);
        };
        let started = Instant::now();
        let saved = next.clone();
        let written = tokio::task::spawn_blocking(move || saved.save()).await;
        let ms = started.elapsed().as_millis();
        let (result, reason) = match written {
            Ok(Ok(())) => ("ok", None),
            Ok(Err(e)) => ("failed", Some(e)),
            Err(e) => ("failed", Some(format!("writer task failed: {e}"))),
        };
        self.audit_state(
            "state_delete",
            key,
            previous.len(),
            ms,
            result,
            reason.clone(),
            peer,
        )
        .await;
        if let Some(e) = reason {
            return Err(e);
        }
        self.state.store(Arc::new(next));
        Ok(Some(previous))
    }

    /// State writes do not go through tmux, so they get their own audit line.
    /// The value itself is never logged, only its size.
    #[allow(clippy::too_many_arguments)]
    async fn audit_state(
        &self,
        command: &str,
        key: &str,
        bytes: usize,
        ms: u128,
        result: &str,
        reason: Option<String>,
        peer: &str,
    ) {
        let rt = self.snapshot();
        let mut params = BTreeMap::new();
        params.insert("key".to_string(), key.to_string());
        self.audit
            .load_full()
            .write(AuditRecord {
                ts: rfc3339_now(),
                id: format!("state_{}", uuid::Uuid::new_v4().simple()),
                command: command.to_string(),
                params: Some(params),
                argv: Vec::new(),
                session: rt.tmux.session().to_string(),
                window: String::new(),
                result: result.to_string(),
                exit: None,
                reason,
                ms,
                bytes,
                config: rt.config.digest.clone(),
                peer: peer.to_string(),
            })
            .await;
    }

    pub fn snapshot(&self) -> Arc<Runtime> {
        self.runtime.load_full()
    }

    /// Swap in a new runtime. Returns the windows that are no longer used by
    /// the new config (removed/disabled commands and a disabled or renamed raw
    /// window), so the caller can close them.
    pub fn install(&self, runtime: Runtime) -> Vec<String> {
        let old = self.runtime.swap(Arc::new(runtime));
        let new = self.runtime.load_full();
        let mut keep = BTreeSet::new();
        for command in new.config.commands.iter().filter(|c| c.enabled) {
            keep.insert(window_for(&command.name));
        }
        if new.config.raw.enabled {
            keep.insert(new.config.raw.window.clone());
        }
        let mut removed: Vec<String> = old
            .config
            .commands
            .iter()
            .map(|c| window_for(&c.name))
            .filter(|w| !keep.contains(w))
            .collect();
        if !keep.contains(&old.config.raw.window) {
            removed.push(old.config.raw.window.clone());
        }
        removed.sort();
        removed.dedup();
        removed
    }

    fn lock_for(&self, window: &str) -> Arc<Mutex<()>> {
        // A poisoned map only means some other task panicked; the map itself is
        // still usable, and aborting here would take the whole server down.
        let mut locks = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        locks
            .entry(window.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// True while an invocation owns this window. Used by config reload to
    /// avoid killing a command that is still running. A run holds the window
    /// lock before it publishes its holder, so both count.
    pub fn window_busy(&self, window: &str) -> bool {
        if self
            .holders
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(window)
        {
            return true;
        }
        let lock = self
            .locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(window)
            .cloned();
        match lock {
            Some(lock) => lock.try_lock().is_err(),
            None => false,
        }
    }

    fn holder(&self, window: &str) -> Option<String> {
        let holders = self.holders.lock().unwrap_or_else(|e| e.into_inner());
        holders.get(window).cloned()
    }

    fn set_holder(&self, window: &str, id: Option<String>) {
        let mut holders = self.holders.lock().unwrap_or_else(|e| e.into_inner());
        match id {
            Some(id) => {
                holders.insert(window.to_string(), id);
            }
            None => {
                holders.remove(window);
            }
        }
    }

    pub async fn run_command(
        self: Arc<Self>,
        name: &str,
        params: BTreeMap<String, String>,
        wait: bool,
        max_chars: Option<u64>,
        peer: &str,
    ) -> RunResult {
        let rt = self.snapshot();
        let Some(template) = rt.config.command(name).cloned() else {
            let reason = format!("unknown command '{name}'");
            self.audit_rejected(name, "", &params, &reason, peer, &rt.config);
            return RunResult::simple("rejected", reason);
        };
        let window = window_for(&template.name);
        if !template.enabled {
            let reason = format!("command '{name}' is disabled");
            self.audit_rejected(name, &window, &params, &reason, peer, &rt.config);
            return RunResult::simple("rejected", reason);
        }
        let resolved = match render::resolve(&template, &params, &rt.config) {
            Ok(r) => r,
            Err(reason) => {
                self.audit_rejected(name, &window, &params, &reason, peer, &rt.config);
                return RunResult::simple("rejected", reason);
            }
        };
        let cwd = self.cwd_for(&rt, &template);
        let launch = Launch {
            command: &template.name,
            window: &window,
            program: Some(template.program_path().to_string()),
            line: resolved.line,
            argv: resolved.argv,
            params: Some(params.clone()),
            cwd,
            timeout_seconds: template.timeout(&rt.config),
        };
        self.launch(rt, launch, wait, max_chars, peer).await
    }

    pub async fn run_raw(
        self: Arc<Self>,
        command: &str,
        wait: bool,
        max_chars: Option<u64>,
        peer: &str,
    ) -> RunResult {
        let rt = self.snapshot();
        let window = rt.config.raw.window.clone();
        if !rt.config.raw.enabled {
            let reason = "raw mode is disabled in config".to_string();
            self.audit_rejected("raw", &window, &BTreeMap::new(), &reason, peer, &rt.config);
            return RunResult::simple("rejected", reason);
        }
        if command.trim().is_empty() {
            // The composed line would be `( cd … &&  )`, a syntax error that
            // never reaches the completion marker: the call would burn the
            // whole timeout and report a fake timeout.
            let reason = "raw command is empty".to_string();
            self.audit_rejected("raw", &window, &BTreeMap::new(), &reason, peer, &rt.config);
            return RunResult::simple("rejected", reason);
        }
        if security::has_control_chars(command) {
            let reason = "raw command contains control characters".to_string();
            self.audit_rejected("raw", &window, &BTreeMap::new(), &reason, peer, &rt.config);
            return RunResult::simple("rejected", reason);
        }
        if let Some(reason) = crate::raw::breaks_epilogue(command) {
            self.audit_rejected("raw", &window, &BTreeMap::new(), &reason, peer, &rt.config);
            return RunResult::simple("rejected", reason);
        }
        if let Err(reason) = crate::raw::check_denied(command, &rt.config.security.deny_binaries) {
            self.audit_rejected("raw", &window, &BTreeMap::new(), &reason, peer, &rt.config);
            return RunResult::simple("rejected", reason);
        }
        let launch = Launch {
            command: "raw",
            window: &window,
            program: None,
            line: command.to_string(),
            argv: vec![command.to_string()],
            params: None,
            cwd: rt.default_cwd(),
            timeout_seconds: rt.config.raw.timeout_seconds,
        };
        self.launch_inner(rt, launch, wait, max_chars, peer).await
    }

    fn cwd_for(&self, rt: &Runtime, template: &CommandTemplate) -> PathBuf {
        match &template.cwd {
            Some(c) => {
                let p = PathBuf::from(c);
                std::fs::canonicalize(&p).unwrap_or(p)
            }
            None => rt.default_cwd(),
        }
    }

    async fn launch(
        self: Arc<Self>,
        rt: Arc<Runtime>,
        launch: Launch<'_>,
        wait: bool,
        max_chars: Option<u64>,
        peer: &str,
    ) -> RunResult {
        self.launch_inner(rt, launch, wait, max_chars, peer).await
    }

    async fn launch_inner(
        self: Arc<Self>,
        rt: Arc<Runtime>,
        launch: Launch<'_>,
        wait: bool,
        max_chars: Option<u64>,
        peer: &str,
    ) -> RunResult {
        let window = launch.window.to_string();
        let lock = self.lock_for(&window);
        let guard: OwnedMutexGuard<()> = match lock.clone().try_lock_owned() {
            Ok(g) => g,
            Err(_) => {
                let holder = self.holder(&window).unwrap_or_else(|| "unknown".into());
                let reason = format!("window '{window}' is busy (invocation {holder})");
                self.audit_refusal(
                    "busy",
                    launch.command,
                    launch.window,
                    &launch.params.clone().unwrap_or_default(),
                    &reason,
                    peer,
                    &rt.config,
                );
                return RunResult::simple("busy", reason);
            }
        };

        // The load-time check can be defeated by swapping the file (or a
        // symlink) afterwards; re-check the pinned path immediately before
        // sending.
        if let Some(program) = &launch.program {
            let check = crate::security::check_program_file(program)
                .and_then(|()| crate::security::check_program_identity(program))
                .and_then(|()| {
                    match crate::security::denied_program(
                        program,
                        &rt.config.security.deny_binaries,
                    ) {
                        Some(denied) => Err(format!("program '{denied}' is on the deny list")),
                        None => Ok(()),
                    }
                });
            if let Err(e) = check {
                self.audit_rejected(
                    launch.command,
                    launch.window,
                    &launch.params.clone().unwrap_or_default(),
                    &e,
                    peer,
                    &rt.config,
                );
                return RunResult::simple("rejected", e);
            }
        }
        if let Err(e) = rt.tmux.ensure_ready().await {
            self.audit_rejected(
                launch.command,
                launch.window,
                &BTreeMap::new(),
                &e,
                peer,
                &rt.config,
            );
            return RunResult::simple("rejected", e);
        }
        if let Err(e) = rt.tmux.ensure_window(&window, &launch.cwd).await {
            self.audit_rejected(
                launch.command,
                launch.window,
                &BTreeMap::new(),
                &e,
                peer,
                &rt.config,
            );
            return RunResult::simple("rejected", e);
        }
        if !rt.tmux.wait_idle(&window).await {
            let holder = self.holder(&window).unwrap_or_else(|| "unknown".into());
            let reason = format!("window '{window}' has a running process (invocation {holder})");
            self.audit_refusal(
                "busy",
                launch.command,
                launch.window,
                &launch.params.clone().unwrap_or_default(),
                &reason,
                peer,
                &rt.config,
            );
            return RunResult::simple("busy", reason);
        }

        let id = format!("inv_{}", uuid::Uuid::new_v4().simple());
        let started = Instant::now();
        {
            let mut map = self.invocations.write().await;
            // Finished entries pin their output, so the map must not grow
            // for the lifetime of the process.
            map.retain(|_, inv| {
                inv.finished
                    .map(|at| at.elapsed() < INVOCATION_TTL)
                    .unwrap_or(true)
            });
            while map.len() >= MAX_INVOCATIONS {
                let oldest = map
                    .iter()
                    .filter(|(_, inv)| inv.finished.is_some())
                    .min_by_key(|(_, inv)| inv.started)
                    .map(|(id, _)| id.clone());
                match oldest {
                    Some(id) => {
                        map.remove(&id);
                    }
                    None => break,
                }
            }
            map.insert(
                id.clone(),
                Invocation {
                    id: id.clone(),
                    command: launch.command.to_string(),
                    window: window.clone(),
                    status: Status::Running,
                    output: String::new(),
                    exit_code: None,
                    reason: None,
                    started,
                    finished: None,
                },
            );
        }
        self.set_holder(&window, Some(id.clone()));

        let nonce = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
        // Subshell isolates cd/export/exec (raw included); the inner `cd` keeps
        // the template's cwd authoritative on every run; the start marker bounds
        // the capture to this run even if the pane still shows older output.
        let cwd = crate::security::shell_escape(&launch.cwd.to_string_lossy());
        let line = format!(
            "printf '\\n__MCP_START_{nonce}__\\n'; ( cd -- {cwd} && {} ); st=$?; printf '\\n__MCP_DONE_{nonce}__%d\\n' \"$st\"",
            launch.line
        );
        let marker = format!("__MCP_DONE_{nonce}__");
        let start_marker = format!("__MCP_START_{nonce}__");

        let app = Arc::clone(&self);
        let params = launch.params.clone();
        let argv = launch.argv.clone();
        let command_name = launch.command.to_string();
        let timeout = Duration::from_secs(launch.timeout_seconds);
        let peer = peer.to_string();
        let task_app = Arc::clone(&app);
        let task_id = id.clone();
        let task_window = window.clone();
        tokio::spawn(async move {
            task_app
                .execute(
                    rt,
                    task_id,
                    command_name,
                    task_window,
                    line,
                    start_marker,
                    marker,
                    timeout,
                    argv,
                    params,
                    peer,
                )
                .await;
            drop(guard);
        });

        if !wait {
            return RunResult {
                invocation_id: Some(id),
                status: Status::Running.as_str().into(),
                exit_code: None,
                window: Some(window),
                output: None,
                truncated: None,
                reason: None,
            };
        }

        self.wait_for(&id, max_chars, timeout).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute(
        self: &Arc<Self>,
        rt: Arc<Runtime>,
        id: String,
        command: String,
        window: String,
        line: String,
        start_marker: String,
        marker: String,
        timeout: Duration,
        argv: Vec<String>,
        params: Option<BTreeMap<String, String>>,
        peer: String,
    ) {
        let started = Instant::now();
        let mut status = Status::Failed;
        let mut exit_code = None;
        let mut output = String::new();
        // True once a final capture (completion marker or post-timeout state)
        // was taken: an empty `output` then means "the command printed
        // nothing", not "we have nothing better".
        let mut completed = false;
        let mut reason = None;
        // Kept so a later capture failure (window killed) still reports the
        // live tail instead of an empty string.
        let mut partial_tail = String::new();

        if let Err(e) = rt.tmux.send_line(&window, &line).await {
            reason = Some(e);
        } else {
            let deadline = Instant::now() + timeout;
            loop {
                let lines = rt.config.clamp_capture_lines(None);
                match rt.tmux.capture(&window, lines).await {
                    Ok(raw) => {
                        if let Some(done) = extract_marker(&raw, &start_marker, &marker) {
                            output = drop_echo_lines(done.text);
                            exit_code = Some(done.exit_code);
                            status = if done.exit_code == 0 {
                                Status::Ok
                            } else {
                                Status::Failed
                            };
                            completed = true;
                            break;
                        }
                        // Live tail, so poll() on a long run never looks like
                        // "no output" while the command is still working.
                        let partial = truncate_tail(
                            &drop_echo_lines(clean(after_marker(&raw, &start_marker))),
                            rt.config.execution.max_output_chars.max(1),
                        )
                        .0;
                        partial_tail = partial.clone();
                        let mut map = self.invocations.write().await;
                        if let Some(inv) = map.get_mut(&id) {
                            inv.output = partial;
                        }
                    }
                    Err(e) => {
                        status = Status::Failed;
                        reason = Some(format!("capture failed: {e}"));
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    // The run may have finished between the last poll and the
                    // deadline; interrupting first would turn success into a
                    // fake timeout.
                    let mut finished = None;
                    if let Ok(raw) = rt.tmux.capture(&window, lines).await
                        && let Some(done) = extract_marker(&raw, &start_marker, &marker)
                    {
                        exit_code = Some(done.exit_code);
                        output = drop_echo_lines(done.text);
                        completed = true;
                        finished = Some(done.exit_code);
                    }
                    if let Some(code) = finished {
                        status = if code == 0 {
                            Status::Ok
                        } else {
                            Status::Failed
                        };
                        reason = None;
                        break;
                    }
                    let _ = rt.tmux.interrupt(&window).await;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    if let Ok(raw) = rt.tmux.capture(&window, lines).await {
                        completed = true;
                        if let Some(done) = extract_marker(&raw, &start_marker, &marker) {
                            // Ctrl-C makes bash abandon the whole line, so a
                            // completion marker here means the command finished
                            // between the last capture and the interrupt. Report
                            // the real outcome instead of a false timeout.
                            exit_code = Some(done.exit_code);
                            output = drop_echo_lines(done.text);
                            status = if done.exit_code == 0 {
                                Status::Ok
                            } else {
                                Status::Failed
                            };
                            reason = None;
                            break;
                        }
                        output = drop_echo_lines(clean(&raw));
                    }
                    status = Status::Timeout;
                    reason = Some(format!("timed out after {}s", timeout.as_secs()));
                    break;
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }

        let source = if completed || !output.is_empty() {
            &output
        } else {
            &partial_tail
        };
        let cleaned = clean(source);
        let (kept, _) = truncate_tail(&cleaned, rt.config.execution.max_output_chars.max(1));
        let ms = started.elapsed().as_millis();

        {
            let mut map = self.invocations.write().await;
            if let Some(inv) = map.get_mut(&id) {
                inv.status = status;
                inv.output = kept.clone();
                inv.exit_code = exit_code;
                inv.reason = reason.clone();
                inv.finished = Some(Instant::now());
            }
        }
        if status == Status::Timeout {
            // The process may have ignored SIGINT: keep the holder so the next
            // call names the owner, and clear it (only if still ours) once the
            // pane is back at the prompt.
            let app = Arc::clone(self);
            let watched = window.clone();
            let finished_id = id.clone();
            tokio::spawn(async move {
                for _ in 0..600 {
                    if app.snapshot().tmux.is_idle(&watched).await {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                if app.holder(&watched).as_deref() == Some(finished_id.as_str()) {
                    app.set_holder(&watched, None);
                }
            });
        } else {
            self.set_holder(&window, None);
        }

        self.audit
            .load_full()
            .write(AuditRecord {
                ts: rfc3339_now(),
                id,
                command,
                params: params.clone(),
                argv,
                session: rt.tmux.session().to_string(),
                window,
                result: status.as_str().to_string(),
                exit: exit_code,
                reason,
                ms,
                bytes: cleaned.len(),
                config: rt.config.digest.clone(),
                peer,
            })
            .await;
    }

    async fn wait_for(&self, id: &str, max_chars: Option<u64>, timeout: Duration) -> RunResult {
        let budget = Instant::now() + timeout + Duration::from_secs(10);
        loop {
            {
                let map = self.invocations.read().await;
                match map.get(id) {
                    Some(inv) if inv.status != Status::Running => {
                        let (output, truncated) = clip(
                            &inv.output,
                            self.snapshot().config.clamp_max_chars(max_chars),
                        );
                        return RunResult {
                            invocation_id: Some(inv.id.clone()),
                            status: inv.status.as_str().into(),
                            exit_code: inv.exit_code,
                            window: Some(inv.window.clone()),
                            output: Some(output),
                            truncated,
                            reason: inv.reason.clone(),
                        };
                    }
                    Some(_) => {}
                    None => {
                        return RunResult::simple("not_found", format!("unknown invocation {id}"));
                    }
                }
            }
            if Instant::now() >= budget {
                let window = {
                    let map = self.invocations.read().await;
                    map.get(id).map(|inv| inv.window.clone())
                };
                return RunResult {
                    invocation_id: Some(id.to_string()),
                    status: Status::Running.as_str().into(),
                    exit_code: None,
                    window,
                    output: None,
                    truncated: None,
                    reason: Some("still running; poll for the result".into()),
                };
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn poll(&self, id: &str, max_chars: Option<u64>) -> RunResult {
        let map = self.invocations.read().await;
        let Some(inv) = map.get(id) else {
            return RunResult::simple("not_found", format!("unknown invocation {id}"));
        };
        let limit = self.snapshot().config.clamp_max_chars(max_chars);
        let (output, truncated) = clip(&inv.output, limit);
        RunResult {
            invocation_id: Some(inv.id.clone()),
            status: inv.status.as_str().into(),
            exit_code: inv.exit_code,
            window: Some(inv.window.clone()),
            output: Some(output),
            truncated,
            reason: inv.reason.clone(),
        }
    }

    pub async fn cancel(&self, id: &str, peer: &str) -> RunResult {
        let rt = self.snapshot();
        let map = self.invocations.read().await;
        let Some(inv) = map.get(id) else {
            drop(map);
            return RunResult::simple("not_found", format!("unknown invocation {id}"));
        };
        if inv.status != Status::Running {
            return RunResult::simple(inv.status.as_str(), "invocation already finished");
        }
        let window = inv.window.clone();
        let status = inv.status.as_str();
        let invocation_id = inv.id.clone();
        let command = inv.command.clone();
        drop(map);
        let _ = rt.tmux.interrupt(&window).await;
        // Cancelling is a state change on someone else's run: it must leave a
        // trace even though it does not go through `execute`.
        self.audit
            .load_full()
            .write(AuditRecord {
                ts: rfc3339_now(),
                id: invocation_id.clone(),
                command,
                params: None,
                argv: vec!["C-c".into()],
                session: rt.tmux.session().to_string(),
                window: window.clone(),
                result: "cancelled".into(),
                exit: None,
                reason: Some("interrupt sent".into()),
                ms: 0,
                bytes: 0,
                config: rt.config.digest.clone(),
                peer: peer.to_string(),
            })
            .await;
        RunResult {
            invocation_id: Some(invocation_id),
            status: status.into(),
            exit_code: None,
            window: Some(window),
            output: None,
            truncated: None,
            reason: Some("interrupt sent".into()),
        }
    }

    fn audit_rejected(
        &self,
        command: &str,
        window: &str,
        params: &BTreeMap<String, String>,
        reason: &str,
        peer: &str,
        cfg: &Config,
    ) {
        self.audit_refusal("rejected", command, window, params, reason, peer, cfg);
    }

    /// Refusals that never reach tmux still get a record, with the outcome that
    /// the caller saw (`rejected`, `busy`, ...). The window is empty only when
    /// the command name itself is unknown.
    #[allow(clippy::too_many_arguments)]
    fn audit_refusal(
        &self,
        result: &str,
        command: &str,
        window: &str,
        params: &BTreeMap<String, String>,
        reason: &str,
        peer: &str,
        cfg: &Config,
    ) {
        self.audit.load_full().write_blocking(AuditRecord {
            ts: rfc3339_now(),
            id: format!("inv_{}", uuid::Uuid::new_v4().simple()),
            command: command.to_string(),
            params: if params.is_empty() {
                None
            } else {
                Some(params.clone())
            },
            argv: vec![command.to_string()],
            session: cfg.tmux.session.clone(),
            window: window.to_string(),
            result: result.to_string(),
            exit: None,
            reason: Some(reason.to_string()),
            ms: 0,
            bytes: 0,
            config: cfg.digest.clone(),
            peer: peer.to_string(),
        });
    }
}

pub fn window_for(command: &str) -> String {
    format!("cmd-{command}")
}

const ANSI: &str = r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-_])";

/// Strips ANSI escapes and collapses `\r` progress redraws to their final state.
pub fn clean(raw: &str) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(ANSI).expect("valid ansi regex"));
    let stripped = re.replace_all(raw, "");
    let mut out = String::with_capacity(stripped.len());
    let mut line_start = 0usize;
    for c in stripped.chars() {
        if c == '\r' {
            out.truncate(line_start);
        } else {
            out.push(c);
            if c == '\n' {
                line_start = out.len();
            }
        }
    }
    out.trim_end_matches('\n').to_string()
}

/// A finished run, recovered from the marker lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// Output between the start and completion markers.
    pub text: String,
    /// The command's exit status.
    pub exit_code: i32,
    /// False when the start marker was already scrolled out of the captured
    /// window (the command produced more than `capture_lines` of output), in
    /// which case `text` is simply everything captured before the marker.
    pub delimited: bool,
}

/// Text after the last occurrence of `marker`, used to bound the live tail to
/// the current run. Falls back to the whole capture when the marker has
/// already scrolled out.
fn after_marker<'a>(text: &'a str, marker: &str) -> &'a str {
    text.rfind(marker)
        .map(|idx| &text[idx + marker.len()..])
        .unwrap_or(text)
}

/// Finds the completion marker and the exit code that follows it.
///
/// The completion marker alone is authoritative: a command that prints more
/// than `capture_lines` pushes the start marker out of the window, and losing
/// the exit code in that case would turn a finished run into a false timeout.
pub fn extract_marker(raw: &str, start: &str, done: &str) -> Option<Completion> {
    let done_idx = raw.rfind(done)?;
    let after = &raw[done_idx + done.len()..];
    let digits: String = after
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    let exit_code: i32 = digits.parse().ok()?;
    let before = &raw[..done_idx];
    let (mut text, delimited) = match before.rfind(start) {
        Some(idx) => (before[idx + start.len()..].to_string(), true),
        None => (before.to_string(), false),
    };
    if delimited {
        // The marker printf starts with a newline; drop exactly that one.
        if let Some(stripped) = text.strip_prefix("\r\n") {
            text = stripped.to_string();
        } else if let Some(stripped) = text.strip_prefix('\n') {
            text = stripped.to_string();
        }
    }
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    Some(Completion {
        text,
        exit_code,
        delimited,
    })
}

/// The terminal echoes the typed line (which contains the marker format
/// string), so drop any line that still mentions it.
pub fn drop_echo_lines(text: String) -> String {
    text.lines()
        .filter(|l| !l.contains("__MCP_DONE_") && !l.contains("__MCP_START_"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn truncate_tail(s: &str, max_chars: usize) -> (String, Option<Truncation>) {
    let total = s.chars().count();
    if total <= max_chars {
        return (s.to_string(), None);
    }
    // Walk backwards so the retained slice never splits a multi-byte char.
    let mut start = s.len();
    for (kept, (idx, _)) in s.char_indices().rev().enumerate() {
        if kept == max_chars {
            break;
        }
        start = idx;
    }
    let kept = &s[start..];
    (
        kept.to_string(),
        Some(Truncation {
            chars: total,
            kept: max_chars,
            lines_kept: kept.lines().count(),
        }),
    )
}

fn clip(s: &str, max_chars: usize) -> (String, Option<Truncation>) {
    truncate_tail(s, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_carriage_returns() {
        let raw = "\x1b[1mhello\x1b[0m\rprogress 10%\rprogress 100%\ndone";
        assert_eq!(clean(raw), "progress 100%\ndone");
    }

    #[test]
    fn extracts_marker() {
        let raw = "old output\n__MCP_START_abc__\nline1\nline2\n__MCP_DONE_abc__0\n";
        let done = extract_marker(raw, "__MCP_START_abc__", "__MCP_DONE_abc__").unwrap();
        assert_eq!(done.exit_code, 0);
        assert!(done.delimited);
        assert_eq!(done.text, "line1\nline2");
    }

    #[test]
    fn extracts_marker_without_start_marker() {
        // More output than the captured window: the start marker is gone.
        let raw = "181\n182\n...\n400\n__MCP_DONE_abc__1\n";
        let done = extract_marker(raw, "__MCP_START_abc__", "__MCP_DONE_abc__").unwrap();
        assert_eq!(done.exit_code, 1);
        assert!(!done.delimited);
        assert!(done.text.ends_with("400"));
    }

    #[test]
    fn extracts_marker_with_empty_output() {
        let raw = "prompt$ printf ...\n__MCP_START_abc__\n__MCP_DONE_abc__0\n";
        let done = extract_marker(raw, "__MCP_START_abc__", "__MCP_DONE_abc__").unwrap();
        assert_eq!(done.exit_code, 0);
        assert_eq!(done.text, "");
    }

    #[test]
    fn truncates_to_tail() {
        let s = "a".repeat(100);
        let (kept, t) = truncate_tail(&s, 10);
        assert_eq!(kept.len(), 10);
        assert_eq!(t.unwrap().chars, 100);
    }

    #[test]
    fn live_tail_starts_after_the_start_marker() {
        let raw = "old\n__MCP_START_abc__\nnew\n";
        assert_eq!(after_marker(raw, "__MCP_START_abc__"), "\nnew\n");
        assert_eq!(after_marker("no marker", "__MCP_START_abc__"), "no marker");
    }

    fn runtime_from_yaml(yaml: &str) -> Runtime {
        let cfg: Config = serde_yaml_ng::from_str(yaml).expect("config parses");
        Runtime {
            tmux: Tmux::new(cfg.tmux.clone()),
            config: cfg,
            binary_dir: PathBuf::from("."),
        }
    }

    #[tokio::test]
    async fn state_set_and_delete_roundtrip() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("state.yml");
        let app = App::new(
            runtime_from_yaml("version: 1\nserver: {name: t, transport: stdio}\n"),
            AuditLog::disabled(),
        );
        app.set_state(StateStore::load(Some(path.clone())).expect("load"));

        assert_eq!(
            app.state_set("tag.loki", "3.7.11", "test")
                .await
                .expect("set"),
            None
        );
        assert_eq!(app.state_snapshot().get("tag.loki"), Some("3.7.11"));
        assert_eq!(
            app.state_set("tag.loki", "3.7.12", "test")
                .await
                .expect("set"),
            Some("3.7.11".to_string())
        );
        let text = std::fs::read_to_string(&path).expect("file");
        assert!(text.contains("3.7.12"), "{text}");

        assert_eq!(
            app.state_delete("tag.loki", "test").await.expect("delete"),
            Some("3.7.12".to_string())
        );
        assert_eq!(app.state_snapshot().get("tag.loki"), None);
        assert_eq!(
            app.state_delete("missing", "test").await.expect("delete"),
            None
        );
    }

    #[tokio::test]
    async fn state_writes_are_rejected_when_not_configured() {
        let app = App::new(
            runtime_from_yaml("version: 1\nserver: {name: t, transport: stdio}\n"),
            AuditLog::disabled(),
        );
        let err = app.state_set("a", "b", "test").await.unwrap_err();
        assert!(err.contains("state.path"), "{err}");
    }

    #[test]
    fn install_reports_removed_command_and_raw_windows() {
        let old = runtime_from_yaml(
            "version: 1\nserver: {name: t, transport: stdio}\nraw: {enabled: true, window: cmd-raw}\ncommands:\n  - name: a\n    program: /bin/echo\n    args: []\n  - name: b\n    program: /bin/echo\n    args: []\n",
        );
        let new = runtime_from_yaml(
            "version: 1\nserver: {name: t, transport: stdio}\nraw: {enabled: false}\ncommands:\n  - name: a\n    program: /bin/echo\n    args: []\n",
        );
        let app = App::new(old, AuditLog::disabled());
        let removed = app.install(new);
        assert_eq!(removed, vec!["cmd-b".to_string(), "cmd-raw".to_string()]);

        let renamed = runtime_from_yaml(
            "version: 1\nserver: {name: t, transport: stdio}\nraw: {enabled: true, window: cmd-raw2}\ncommands:\n  - name: a\n    program: /bin/echo\n    args: []\n",
        );
        let removed = app.install(renamed);
        assert_eq!(removed, vec!["cmd-raw".to_string()]);
    }
}
