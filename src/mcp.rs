//! MCP surface: ten tools, no tmux management verbs.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::validate::param_schema;
use crate::config::{CommandTemplate, Config, Transport};
use crate::exec::{App, window_for};
use crate::render::compare_tags;
use crate::security::program_matches;

#[derive(Clone)]
pub struct McpServer {
    app: Arc<App>,
    tool_router: ToolRouter<Self>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RunCommandParams {
    /// Name of a command declared in config.yml (see list_commands).
    pub command: String,
    /// Parameters for that command. Values are strings; integer parameters are parsed.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    /// Wait for completion. Set false for long operations and poll afterwards.
    #[serde(default = "default_true")]
    pub wait: bool,
    /// Lower the response size limit (cannot exceed the configured hard cap).
    pub max_chars: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RunRawParams {
    /// Full shell command; rejected unless `raw.enabled` is true.
    pub command: String,
    #[serde(default = "default_true")]
    pub wait: bool,
    pub max_chars: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PollParams {
    pub invocation_id: String,
    pub max_chars: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CancelParams {
    pub invocation_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StateKeyParams {
    /// Key from the state file (see state_list).
    pub key: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StateSetParams {
    /// Key: [A-Za-z0-9][A-Za-z0-9_.-]{0,127}.
    pub key: String,
    /// Value, at most 8 KiB. Newlines are allowed.
    pub value: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CheckVersionParams {
    /// Group entry name, e.g. a container name from the `containers` group.
    pub name: String,
    /// Tag the caller found upstream, e.g. `1.4.2`.
    pub candidate: String,
}

#[tool_router]
impl McpServer {
    /// `run_raw` is always advertised: stdio builds the server once, so trimming
    /// the route at startup would hide a reloaded `raw.enabled: true`.
    /// `exec::run_raw` gates each call on the current config instead.
    pub fn new(app: Arc<App>) -> Self {
        Self {
            app,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        name = "list_commands",
        description = "List every command this server may execute, with parameters and their valid values, timeout and tmux window, plus the groups (each entry's fields, e.g. name/image/tag). Omitting a parameter applies its configured `default`; if that default is a template expression such as `${name.tag}`, omit the parameter rather than sending the expression. Call this first: the config can be reloaded while the server runs."
    )]
    async fn list_commands(&self) -> Json<Value> {
        let rt = self.app.snapshot();
        let commands: Vec<Value> = rt
            .config
            .commands
            .iter()
            .filter(|c| c.enabled)
            .map(|cmd| command_json(cmd, &rt.config))
            .collect();
        let groups: BTreeMap<&str, Vec<Value>> = rt
            .config
            .groups
            .iter()
            .map(|(name, entries)| {
                (
                    name.as_str(),
                    entries.iter().map(|e| json!(e.fields())).collect(),
                )
            })
            .collect();
        let warning = self.app.warning.read().await.clone();
        Json(json!({
            "commands": commands,
            "groups": groups,
            "state": {
                "enabled": rt.config.state.path.is_some(),
            },
            "raw": {
                "enabled": rt.config.raw.enabled,
                "window": rt.config.raw.window,
                "timeout_seconds": rt.config.raw.timeout_seconds,
            },
            "execution": {
                "timeout_seconds": rt.config.execution.timeout_seconds,
                "max_output_chars": rt.config.execution.max_output_chars,
                "capture_lines": rt.config.execution.capture_lines,
            },
            "config_warning": warning,
        }))
    }

    #[tool(
        name = "check_version",
        description = "Compare a candidate tag with the tag recorded for a group entry. Read-only, never pulls. verdict: newer/same/older/floating/incomparable."
    )]
    async fn check_version(
        &self,
        Parameters(p): Parameters<CheckVersionParams>,
    ) -> Result<Json<Value>, String> {
        let rt = self.app.snapshot();
        let Some((group, entry)) = rt.config.find_entry(&p.name) else {
            return Err(format!(
                "unknown group entry '{}': see list_commands.groups",
                p.name
            ));
        };
        let fields = entry.fields();
        let current = entry.tag.clone();
        let verdict = match &current {
            None => "incomparable",
            Some(cur) => match compare_tags(&p.candidate, cur) {
                Some(Ordering::Greater) => "newer",
                Some(Ordering::Equal) => "same",
                Some(Ordering::Less) => "older",
                None => {
                    if compare_tags(cur, cur).is_none() {
                        "floating"
                    } else {
                        "incomparable"
                    }
                }
            },
        };

        let mut applicable = Vec::new();
        let mut pull_enabled = false;
        for cmd in rt.config.commands.iter().filter(|c| c.enabled) {
            let uses_group = cmd
                .params
                .values()
                .any(|spec| spec.group_names().contains(&group.as_str()));
            if !uses_group {
                continue;
            }
            let program_pulls = program_matches(cmd.program_path(), "podman")
                && cmd.args.first().map(String::as_str) == Some("pull");
            if program_pulls {
                pull_enabled = true;
            }
            applicable.push(cmd.name.clone());
        }

        let note = (!pull_enabled)
            .then_some("no pull command targets this entry: it is not managed for updates");

        Ok(Json(json!({
            "name": entry.name,
            "group": group,
            "image": fields.get("image"),
            "current_tag": current,
            "candidate": p.candidate,
            "verdict": verdict,
            "pull_enabled": pull_enabled,
            "commands": applicable,
            "note": note,
        })))
    }

    #[tool(
        name = "run_command",
        description = "Run one configured template in its own tmux window. Parameters and valid values are in list_commands. The same command is serial: a second call while it runs returns 'busy'. Set wait=false for long operations, then poll. A finished run carries exit_code; timeout omits it."
    )]
    async fn run_command(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<RunCommandParams>,
    ) -> Result<Json<Value>, McpError> {
        let peer = peer_of(&ctx);
        let result = self
            .app
            .clone()
            .run_command(&p.command, p.params, p.wait, p.max_chars, &peer)
            .await;
        Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
    }

    #[tool(
        name = "run_raw",
        description = "Run a full shell command in the raw window; returns 'rejected' when raw.enabled is false. The built-in deny list still applies, the rest is the operator's risk."
    )]
    async fn run_raw(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<RunRawParams>,
    ) -> Result<Json<Value>, McpError> {
        let peer = peer_of(&ctx);
        let result = self
            .app
            .clone()
            .run_raw(&p.command, p.wait, p.max_chars, &peer)
            .await;
        Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
    }

    #[tool(
        name = "poll",
        description = "Fetch the status and output tail of an invocation started with wait=false. While status is 'running' the output is a live tail; a finished run carries exit_code; timeout omits it."
    )]
    async fn poll(&self, Parameters(p): Parameters<PollParams>) -> Json<Value> {
        let result = self.app.poll(&p.invocation_id, p.max_chars).await;
        Json(serde_json::to_value(result).unwrap_or(Value::Null))
    }

    #[tool(
        name = "cancel",
        description = "Send Ctrl-C to the tmux window running an invocation."
    )]
    async fn cancel(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<CancelParams>,
    ) -> Json<Value> {
        let peer = peer_of(&ctx);
        let result = self.app.cancel(&p.invocation_id, &peer).await;
        Json(serde_json::to_value(result).unwrap_or(Value::Null))
    }

    #[tool(
        name = "state_list",
        description = "List the keys in the MCP-maintained key-value state file. Read-only; fetch values with state_get."
    )]
    async fn state_list(&self) -> Json<Value> {
        let state = self.app.state_snapshot();
        let keys: Vec<Value> = state
            .values
            .iter()
            .map(|(key, value)| json!({"key": key, "bytes": value.len()}))
            .collect();
        Json(json!({
            "count": keys.len(),
            "keys": keys,
            "enabled": state.path.is_some(),
        }))
    }

    #[tool(
        name = "state_get",
        description = "Read one key from the MCP-maintained key-value state file. Read-only."
    )]
    async fn state_get(&self, Parameters(p): Parameters<StateKeyParams>) -> Json<Value> {
        let state = self.app.state_snapshot();
        let value = state.get(&p.key);
        Json(json!({
            "key": p.key,
            "enabled": state.path.is_some(),
            "found": value.is_some(),
            "value": value,
        }))
    }

    #[tool(
        name = "state_set",
        description = "Create or replace one key in the MCP-maintained state file. Keys are [A-Za-z0-9][A-Za-z0-9_.-]{0,127}; values are up to 8 KiB."
    )]
    async fn state_set(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<StateSetParams>,
    ) -> Result<Json<Value>, String> {
        let peer = peer_of(&ctx);
        let previous = self.app.state_set(&p.key, &p.value, &peer).await?;
        Ok(Json(json!({
            "key": p.key,
            "previous": previous,
            "bytes": p.value.len(),
        })))
    }

    #[tool(
        name = "state_delete",
        description = "Delete one key from the MCP-maintained state file. Returns the previous value, or null when the key was absent."
    )]
    async fn state_delete(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<StateKeyParams>,
    ) -> Result<Json<Value>, String> {
        let peer = peer_of(&ctx);
        let previous = self.app.state_delete(&p.key, &peer).await?;
        Ok(Json(json!({
            "key": p.key,
            "deleted": previous.is_some(),
            "previous": previous,
        })))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for McpServer {
    /// `server.name` is what MCP clients see. The macro only generates this
    /// when the impl does not provide it, so a reloaded name reaches the next
    /// session instead of being frozen at build time.
    fn get_info(&self) -> rmcp::model::ServerConfig {
        let rt = self.app.snapshot();
        rmcp::model::ServerConfig::new(
            rmcp::model::ServerCapabilities::builder()
                .enable_tools()
                .build(),
        )
        .with_server_info(rmcp::model::Implementation::new(
            rt.config.server.name.clone(),
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "Only the command templates declared in config.yml can run, each in its own tmux \
             window; there is no arbitrary shell (run_raw is rejected unless list_commands.raw.enabled \
             is true). Call list_commands first: it returns every command with its parameters and \
             valid values, the groups (each entry's fields), and whether raw/state are enabled. \
             An omitted parameter falls back to its configured default; when that default is a \
             template expression such as \"${name.tag}\", omit it rather than sending the expression. \
             Parameters are validated and escaped before use; a rejected call carries a reason and \
             changes nothing. Pulling an image does not restart the container: restart it after a \
             successful pull, and for versioned tags edit the unit first. check_version is read-only \
             and never pulls. state_list/state_get/state_set/state_delete persist small key-value \
             entries between sessions.",
        )
    }
}

fn command_json(cmd: &CommandTemplate, cfg: &Config) -> Value {
    let params: BTreeMap<String, Value> = cmd
        .params
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                serde_json::to_value(param_schema(v, cfg)).unwrap_or(Value::Null),
            )
        })
        .collect();
    json!({
        "name": cmd.name,
        "description": cmd.description,
        "window": window_for(&cmd.name),
        "timeout_seconds": cmd.timeout(cfg),
        "cwd": cmd.cwd,
        "params": params,
    })
}

fn peer_of(ctx: &RequestContext<RoleServer>) -> String {
    ctx.extensions
        .get::<http::request::Parts>()
        .and_then(|parts| {
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ci| ci.0.to_string())
        })
        .unwrap_or_else(|| "stdio".to_string())
}

// ---------------------------------------------------------------- transports

pub async fn serve(app: Arc<App>) -> Result<(), String> {
    let rt = app.snapshot();
    match rt.config.server.transport {
        Transport::Stdio => serve_stdio(app).await,
        Transport::Http => serve_http(app, rt).await,
    }
}

async fn serve_stdio(app: Arc<App>) -> Result<(), String> {
    let server = McpServer::new(app);
    let running = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| format!("stdio transport failed: {e}"))?;
    running
        .waiting()
        .await
        .map_err(|e| format!("stdio session failed: {e}"))?;
    Ok(())
}

#[derive(Clone)]
struct AuthState {
    token: Arc<arc_swap::ArcSwapOption<String>>,
}

async fn auth_mw(
    State(state): State<AuthState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    // Loopback is trusted. X-Forwarded-For is deliberately ignored: trusting it
    // would let a proxy convince us that a remote peer is local.
    if peer.ip().is_loopback() {
        return next.run(req).await;
    }
    let Some(token) = state.token.load_full() else {
        return (
            axum::http::StatusCode::FORBIDDEN,
            "bearer token not configured",
        )
            .into_response();
    };
    let ok = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|v| constant_time_eq(v.as_bytes(), token.as_bytes()));
    if ok {
        next.run(req).await
    } else {
        (axum::http::StatusCode::UNAUTHORIZED, "invalid bearer token").into_response()
    }
}

/// Length-aware comparison that does not return early on the first mismatch.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn serve_http(app: Arc<App>, rt: Arc<crate::exec::Runtime>) -> Result<(), String> {
    let cfg = &rt.config;
    // Publish the startup token; reloads overwrite it.
    app.auth_token.store(load_token(cfg)?.map(Arc::new));
    let bind = format!("{}:{}", cfg.server.host, cfg.server.port);
    // `host` may be a name (`localhost`), not just an IP literal. Prefer IPv4
    // when the name resolves to both families: clients usually dial 127.0.0.1.
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host(&bind)
        .await
        .map_err(|e| format!("cannot resolve {bind}: {e}"))?
        .collect();
    let addr = addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| addrs.first())
        .copied()
        .ok_or_else(|| format!("{bind} resolved to no address"))?;

    // Host validation is a DNS-rebinding defence: a request from a rebinding
    // page arrives with a loopback peer address, so the peer check alone cannot
    // stop it. The allowlist is never disabled; wildcard binds must list the
    // names/IPs clients use (`server.allowed_hosts`, enforced at load time).
    let unspecified = matches!(cfg.server.host.as_str(), "0.0.0.0" | "::" | "[::]");
    let mut hosts = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    hosts.extend(cfg.server.allowed_hosts.iter().cloned());
    if !unspecified {
        hosts.push(cfg.server.host.clone());
        hosts.push(bind.clone());
    }
    hosts.sort();
    hosts.dedup();

    let mut http_config = StreamableHttpServerConfig::default().with_allowed_hosts(hosts);
    http_config = if cfg.server.allowed_origins.is_empty() {
        // No browser client is expected: reject anything carrying an Origin,
        // which is the remaining rebinding defence when a Host is spoofed.
        http_config.enforce_origin_validation()
    } else {
        http_config.with_allowed_origins(cfg.server.allowed_origins.clone())
    };

    let handler_app = app.clone();
    let service = StreamableHttpService::new(
        move || Ok(McpServer::new(handler_app.clone())),
        Arc::new(LocalSessionManager::default()),
        http_config,
    );

    let router =
        Router::new()
            .route_service("/mcp", service)
            .layer(axum::middleware::from_fn_with_state(
                AuthState {
                    token: app.auth_token.clone(),
                },
                auth_mw,
            ));

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("cannot bind {addr}: {e}"))?;
    eprintln!("mcp-tmux-ex listening on http://{addr}/mcp");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .map_err(|e| format!("http server failed: {e}"))
}

pub fn load_token(cfg: &crate::config::Config) -> Result<Option<String>, String> {
    if let Some(var) = &cfg.server.auth.bearer_token_env
        && let Ok(v) = std::env::var(var)
        && !v.trim().is_empty()
    {
        return Ok(Some(v.trim().to_string()));
    }
    if let Some(path) = &cfg.server.auth.bearer_token_file {
        let v = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read bearer token file {path}: {e}"))?;
        let v = v.trim();
        if !v.is_empty() {
            return Ok(Some(v.to_string()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::AuditLog;
    use crate::exec::Runtime;
    use crate::tmux::Tmux;

    #[test]
    fn server_info_uses_the_configured_name() {
        let cfg: Config =
            serde_yaml_ng::from_str("version: 1\nserver: {name: my-server, transport: stdio}\n")
                .expect("config parses");
        let app = App::new(
            Runtime {
                tmux: Tmux::new(cfg.tmux.clone()),
                config: cfg,
                binary_dir: std::path::PathBuf::from("."),
            },
            AuditLog::disabled(),
        );

        let info = McpServer::new(app).get_info();
        assert_eq!(info.server_info.name, "my-server");
        assert!(info.capabilities.tools.is_some());
    }

    #[tokio::test]
    async fn list_commands_describes_groups_and_values() {
        let cfg: Config = serde_yaml_ng::from_str(
            "version: 1\nserver: {name: t, transport: stdio}\n\
             groups:\n  g:\n    - {name: a, image: docker.io/x, tag: '1.0'}\n\
             commands:\n  - name: pull\n    program: /bin/echo\n    args: ['${name}']\n    params:\n      name: {group: g}\n\
             state: {path: /tmp/x-state.yml}\n",
        )
        .expect("config parses");
        let app = App::new(
            Runtime {
                tmux: Tmux::new(cfg.tmux.clone()),
                config: cfg,
                binary_dir: std::path::PathBuf::from("."),
            },
            AuditLog::disabled(),
        );
        let Json(v) = McpServer::new(app).list_commands().await;
        assert_eq!(v["groups"]["g"][0]["name"], "a");
        assert_eq!(v["groups"]["g"][0]["image"], "docker.io/x");
        assert_eq!(v["groups"]["g"][0]["tag"], "1.0");
        assert_eq!(v["commands"][0]["params"]["name"]["enum"][0], "a");
        assert_eq!(v["state"]["enabled"], true);
        assert_eq!(v["raw"]["enabled"], false);
    }

    #[test]
    fn command_json_shows_multiple_groups_and_a_default() {
        let cfg: Config = serde_yaml_ng::from_str(
            "version: 1\nserver: {name: t, transport: stdio}\n\
             groups:\n  g1:\n    - {name: a, image: docker.io/a, tag: '1.0'}\n  g2:\n    - {name: b, image: docker.io/b, tag: latest}\n\
             commands:\n  - name: pull\n    program: /bin/echo\n    args: ['${name}', '${tag}']\n    params:\n      name: {groups: [g1, g2]}\n      tag: {type: string, default: '${name.tag}'}\n",
        )
        .expect("config parses");
        let json = command_json(&cfg.commands[0], &cfg);
        assert_eq!(json["params"]["name"]["groups"], json!(["g1", "g2"]));
        assert_eq!(json["params"]["name"]["enum"], json!(["a", "b"]));
        assert_eq!(json["params"]["tag"]["default"], "${name.tag}");
    }

    #[test]
    fn command_json_expands_group_values_and_descriptions() {
        let cfg: Config = serde_yaml_ng::from_str(
            "version: 1\nserver: {name: t, transport: stdio}\n\
             groups:\n  g:\n    - {name: a, image: docker.io/x, tag: '1.0'}\n    - {name: b, image: docker.io/y, tag: latest}\n\
             commands:\n  - name: pull\n    program: /bin/echo\n    args: ['${name}']\n    params:\n      name: {group: g, description: pick one}\n",
        )
        .expect("config parses");
        let json = command_json(&cfg.commands[0], &cfg);
        assert_eq!(json["params"]["name"]["enum"], json!(["a", "b"]));
        assert_eq!(json["params"]["name"]["group"], "g");
        assert_eq!(json["params"]["name"]["description"], "pick one");
    }

    #[tokio::test]
    async fn check_version_notes_an_entry_that_nothing_pulls() {
        let cfg: Config = serde_yaml_ng::from_str(
            r#"
version: 1
server: {name: t, transport: stdio}
groups:
  used:
    - {name: a, image: docker.io/a, tag: '1.0'}
  idle:
    - {name: b, image: docker.io/b, tag: '2.0'}
  pulled:
    - {name: c, image: docker.io/c, tag: '3.0'}
  remote:
    - {name: d, image: docker.io/d, tag: '4.0'}
commands:
  - name: inspect_it
    program: /bin/echo
    args: ["${name}"]
    params:
      name: {group: used}
  - name: pull_it
    program: /usr/bin/podman
    args: ["pull", "${name.image}"]
    params:
      name: {group: pulled}
  - name: remote_pull
    program: /usr/bin/podman-remote
    args: ["pull", "${name.image}"]
    params:
      name: {group: remote}
"#,
        )
        .expect("config parses");
        let app = App::new(
            Runtime {
                tmux: Tmux::new(cfg.tmux.clone()),
                config: cfg,
                binary_dir: std::path::PathBuf::from("."),
            },
            AuditLog::disabled(),
        );
        let server = McpServer::new(app);

        let check = |name: &str, candidate: &str| {
            let server = server.clone();
            let name = name.to_string();
            let candidate = candidate.to_string();
            async move {
                let Json(v) = server
                    .check_version(Parameters(CheckVersionParams { name, candidate }))
                    .await
                    .expect("check");
                v
            }
        };

        // Referenced by a non-pull command: the note must still appear.
        let v = check("a", "1.1").await;
        assert_eq!(v["pull_enabled"], false);
        assert!(v["note"].as_str().is_some_and(|s| s.contains("no pull")));

        // Not referenced by any command at all.
        let v = check("b", "2.1").await;
        assert_eq!(v["pull_enabled"], false);
        assert!(v["note"].as_str().is_some_and(|s| s.contains("no pull")));

        // A podman pull command: no note.
        let v = check("c", "3.1").await;
        assert_eq!(v["pull_enabled"], true);
        assert!(v["note"].is_null());

        // `podman-remote` is matched by the same rule as validation.
        let v = check("d", "4.1").await;
        assert_eq!(v["pull_enabled"], true);
        assert!(v["note"].is_null());
    }
}
