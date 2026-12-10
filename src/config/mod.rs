use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

pub mod validate;

pub const CONFIG_VERSION: u32 = 1;

/// A YAML scalar forced into its original text. Going through
/// `serde_yaml_ng::Value` would turn `1.20` into the float `1.2`, silently
/// changing an image tag; deserializing as a string keeps the literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scalar(pub String);

impl<'de> Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ScalarVisitor;

        impl<'de> Visitor<'de> for ScalarVisitor {
            type Value = Scalar;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a scalar")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Scalar, E> {
                Ok(Scalar(v.to_string()))
            }

            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Scalar, E> {
                Ok(Scalar(v.to_string()))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Scalar, E> {
                Ok(Scalar(v))
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Scalar, E> {
                Ok(Scalar(v.to_string()))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Scalar, E> {
                Ok(Scalar(v.to_string()))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Scalar, E> {
                Ok(Scalar(v.to_string()))
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Scalar, E> {
                Ok(Scalar(v.to_string()))
            }
        }

        d.deserialize_str(ScalarVisitor)
    }
}

fn de_scalar_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<Scalar>::deserialize(d)?.map(|s| s.0))
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Http,
    Stdio,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(Default)]
pub struct AuthConfig {
    #[serde(default)]
    pub bearer_token_env: Option<String>,
    #[serde(default)]
    pub bearer_token_file: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub name: String,
    #[serde(default = "default_transport")]
    pub transport: Transport,
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub auth: AuthConfig,
    /// Extra `Host` values the HTTP transport accepts. Required when binding a
    /// wildcard address: the allowlist is what stops DNS-rebinding requests
    /// from reaching the endpoint with a loopback peer address.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Browser origins allowed to call the HTTP endpoint. Empty means every
    /// request that carries an `Origin` header is rejected; MCP clients do not
    /// send one, browsers always do.
    #[serde(default)]
    pub allowed_origins: Vec<String>,
}

fn default_transport() -> Transport {
    Transport::Http
}
fn default_host() -> String {
    "127.0.0.1".into()
}
fn default_port() -> u16 {
    8000
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TmuxConfig {
    #[serde(default = "default_tmux_path")]
    pub path: String,
    #[serde(default = "default_socket")]
    pub socket: String,
    #[serde(default = "default_server_config")]
    pub server_config: String,
    #[serde(default = "default_session")]
    pub session: String,
    #[serde(default = "default_shell")]
    pub shell: String,
    #[serde(default = "default_shell_args")]
    pub shell_args: Vec<String>,
    #[serde(default = "default_history_limit")]
    pub history_limit: u32,
    #[serde(default = "default_env_path")]
    pub env_path: String,
    #[serde(default = "default_env_passthrough")]
    pub env_passthrough: Vec<String>,
}

fn default_tmux_path() -> String {
    "/usr/bin/tmux".into()
}
fn default_socket() -> String {
    "mcp-tmux-ex".into()
}
fn default_server_config() -> String {
    "/dev/null".into()
}
fn default_session() -> String {
    "mcp-tmux-ex".into()
}
fn default_shell() -> String {
    "/bin/bash".into()
}
fn default_shell_args() -> Vec<String> {
    vec!["--noprofile".into(), "--norc".into()]
}
fn default_history_limit() -> u32 {
    2000
}
fn default_env_path() -> String {
    "/usr/local/bin:/usr/bin:/bin".into()
}
fn default_env_passthrough() -> Vec<String> {
    vec![
        "HOME".into(),
        "XDG_RUNTIME_DIR".into(),
        "DBUS_SESSION_BUS_ADDRESS".into(),
        "LANG".into(),
    ]
}

impl Default for TmuxConfig {
    fn default() -> Self {
        Self {
            path: default_tmux_path(),
            socket: default_socket(),
            server_config: default_server_config(),
            session: default_session(),
            shell: default_shell(),
            shell_args: default_shell_args(),
            history_limit: default_history_limit(),
            env_path: default_env_path(),
            env_passthrough: default_env_passthrough(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionConfig {
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    #[serde(default = "default_max_output_chars")]
    pub max_output_chars: usize,
    #[serde(default = "default_capture_lines")]
    pub capture_lines: usize,
}

pub const MIN_CAPTURE_LINES: usize = 10;
pub const MAX_CAPTURE_LINES: usize = 100;

fn default_timeout() -> u64 {
    30
}
fn default_max_output_chars() -> usize {
    10_000
}
fn default_capture_lines() -> usize {
    50
}

impl Default for ExecutionConfig {
    fn default() -> Self {
        Self {
            timeout_seconds: default_timeout(),
            max_output_chars: default_max_output_chars(),
            capture_lines: default_capture_lines(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_raw_timeout")]
    pub timeout_seconds: u64,
    #[serde(default = "default_raw_window")]
    pub window: String,
}

fn default_raw_timeout() -> u64 {
    60
}
fn default_raw_window() -> String {
    "cmd-raw".into()
}

impl Default for RawConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            timeout_seconds: default_raw_timeout(),
            window: default_raw_window(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityConfig {
    /// Additional denied programs. Can only extend the built-in list.
    #[serde(default)]
    pub deny_binaries: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditConfig {
    /// Defaults to $XDG_STATE_HOME/mcp-tmux-ex/audit.jsonl (or ~/.local/state/...).
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            path: None,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GroupEntry {
    pub name: String,
    pub unit: Option<String>,
    pub tag: Option<String>,
    pub extra: BTreeMap<String, Scalar>,
}

impl<'de> Deserialize<'de> for GroupEntry {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct EntryVisitor;

        impl<'de> Visitor<'de> for EntryVisitor {
            type Value = GroupEntry;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a group entry mapping")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<GroupEntry, A::Error> {
                let mut name = None;
                let mut unit = None;
                let mut tag = None;
                let mut extra = BTreeMap::new();
                let mut seen = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!("duplicate field '{key}'")));
                    }
                    match key.as_str() {
                        "name" => name = Some(map.next_value::<String>()?),
                        "unit" => unit = Some(map.next_value::<Option<String>>()?),
                        "tag" => tag = Some(map.next_value::<Option<String>>()?),
                        _ => {
                            let value = map.next_value::<Option<Scalar>>()?;
                            let Some(value) = value else {
                                return Err(de::Error::custom(format!(
                                    "field '{key}' must not be null"
                                )));
                            };
                            extra.insert(key, value);
                        }
                    }
                }
                let name = name.ok_or_else(|| de::Error::missing_field("name"))?;
                Ok(GroupEntry {
                    name,
                    unit: unit.flatten(),
                    tag: tag.flatten(),
                    extra,
                })
            }
        }

        d.deserialize_map(EntryVisitor)
    }
}

impl GroupEntry {
    pub fn unit(&self) -> String {
        self.unit
            .clone()
            .unwrap_or_else(|| format!("{}.service", self.name))
    }

    /// Fields addressable as `${param.<field>}`.
    pub fn fields(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        out.insert("name".into(), self.name.clone());
        out.insert("unit".into(), self.unit());
        if let Some(tag) = &self.tag {
            out.insert("tag".into(), tag.clone());
        }
        for (k, v) in &self.extra {
            out.insert(k.clone(), v.0.clone());
        }
        out
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamSpec {
    #[serde(default)]
    pub group: Option<String>,
    /// Several groups a single value may come from. Mutually exclusive with
    /// `group`, `enum` and `type`.
    #[serde(default)]
    pub groups: Option<Vec<String>>,
    /// Used when the call omits the parameter. Placeholders may only refer to
    /// the template's group-backed parameter.
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default, rename = "enum")]
    pub choices: Option<Vec<String>>,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    #[serde(default, rename = "match")]
    pub pattern: Option<String>,
    #[serde(default)]
    pub max_len: Option<usize>,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub normalize: Vec<String>,
    #[serde(default)]
    pub validators: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
}

impl ParamSpec {
    /// Groups this parameter may draw an entry from: `group` or `groups`.
    pub fn group_names(&self) -> Vec<&str> {
        match (&self.group, &self.groups) {
            (Some(group), _) => vec![group.as_str()],
            (None, Some(groups)) => groups.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        }
    }

    pub fn is_group_backed(&self) -> bool {
        self.group.is_some() || self.groups.is_some()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandTemplate {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub program: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub params: BTreeMap<String, ParamSpec>,
    /// Inherited from `execution.timeout_seconds` when omitted.
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
    #[serde(default, deserialize_with = "de_scalar_opt")]
    pub cwd: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Canonical program path resolved at load time. Not part of the YAML.
    #[serde(skip)]
    pub resolved_program: Option<String>,
}

impl CommandTemplate {
    /// Per-command timeout, falling back to `execution.timeout_seconds`.
    pub fn timeout(&self, cfg: &Config) -> u64 {
        self.timeout_seconds
            .unwrap_or(cfg.execution.timeout_seconds)
    }

    /// Path actually executed: the canonical path pinned at load time.
    pub fn program_path(&self) -> &str {
        self.resolved_program.as_deref().unwrap_or(&self.program)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateConfig {
    /// Key-value file the `state_*` tools maintain. Relative paths are
    /// rejected; `~/` is expanded by the caller.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub server: ServerConfig,
    #[serde(default)]
    pub tmux: TmuxConfig,
    #[serde(default)]
    pub execution: ExecutionConfig,
    #[serde(default)]
    pub groups: BTreeMap<String, Vec<GroupEntry>>,
    #[serde(default)]
    pub commands: Vec<CommandTemplate>,
    #[serde(default)]
    pub raw: RawConfig,
    #[serde(default)]
    pub security: SecurityConfig,
    #[serde(default)]
    pub audit: AuditConfig,
    #[serde(default)]
    pub state: StateConfig,
    /// Extra directories a template `cwd` may point at. `/**` means recursive.
    #[serde(default)]
    pub allowed_folders: Vec<String>,
    /// Where this config was loaded from. Not part of the YAML.
    #[serde(skip)]
    pub source_path: PathBuf,
    /// Content hash, so audit records can be tied to an exact revision.
    #[serde(skip)]
    pub digest: String,
}

/// Content hash, computed before parsing so a broken file can be recognised
/// as "already seen" and not retried on every filesystem event.
pub fn digest_of_text(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "sha256:{}",
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

impl Config {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        use std::io::Read;
        // Open once, validate the descriptor's metadata, then read from the
        // same descriptor: the parsed bytes cannot differ from the checked ones.
        crate::security::check_config_not_symlink(path)?;
        let mut file = std::fs::File::open(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let meta = file
            .metadata()
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        crate::security::check_config_meta(path, &meta)?;
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut cfg: Config = serde_yaml_ng::from_str(&text)
            .map_err(|e| format!("invalid {}: {e}", path.display()))?;
        cfg.source_path = path.to_path_buf();
        cfg.digest = digest_of_text(&text);
        // Canonicalise allowlisted folders before validation so that a `cwd`
        // and the allowlist are compared in the same shape (no `..`, no
        // symlinked prefixes). A missing path is left alone: validation
        // reports it with a better message.
        for folder in &mut cfg.allowed_folders {
            let (base, recursive) = match folder.strip_suffix("/**") {
                Some(base) => (base.to_string(), true),
                None => (folder.clone(), false),
            };
            if let Ok(real) = std::fs::canonicalize(&base) {
                let mut normalized = real.to_string_lossy().to_string();
                if recursive {
                    normalized.push_str("/**");
                }
                *folder = normalized;
            }
        }
        // Pin each program to its canonical path before validation, so a
        // symlink cannot be repointed between the check and execution. The
        // pinned path is what validation inspects and what runs. The
        // configured path must still be absolute: canonicalize would otherwise
        // silently resolve a relative program against the process cwd.
        for command in &mut cfg.commands {
            if !std::path::Path::new(&command.program).is_absolute() {
                return Err(format!(
                    "command '{}': program must be an absolute path: {}",
                    command.name, command.program
                ));
            }
            let real = std::fs::canonicalize(&command.program).map_err(|e| {
                format!(
                    "command '{}': cannot resolve program {}: {e}",
                    command.name, command.program
                )
            })?;
            command.resolved_program = Some(real.to_string_lossy().into_owned());
        }
        validate::validate(&mut cfg)?;
        // Fill the default only after validation, so an explicit 0 is still
        // reported instead of being silently replaced.
        let global_timeout = cfg.execution.timeout_seconds;
        for command in &mut cfg.commands {
            command.timeout_seconds.get_or_insert(global_timeout);
        }
        Ok(cfg)
    }

    pub fn command(&self, name: &str) -> Option<&CommandTemplate> {
        self.commands.iter().find(|c| c.name == name)
    }

    pub fn group(&self, name: &str) -> Option<&Vec<GroupEntry>> {
        self.groups.get(name)
    }

    pub fn find_entry(&self, entry_name: &str) -> Option<(&String, &GroupEntry)> {
        self.groups.iter().find_map(|(g, entries)| {
            entries
                .iter()
                .find(|e| e.name == entry_name)
                .map(|e| (g, e))
        })
    }

    pub fn clamp_capture_lines(&self, requested: Option<u64>) -> usize {
        let max = self
            .execution
            .capture_lines
            .clamp(MIN_CAPTURE_LINES, MAX_CAPTURE_LINES);
        match requested {
            Some(n) => (n as usize).clamp(MIN_CAPTURE_LINES, max),
            None => max,
        }
    }

    pub fn clamp_max_chars(&self, requested: Option<u64>) -> usize {
        let hard = self.execution.max_output_chars;
        match requested {
            Some(n) => (n as usize).clamp(1, hard),
            None => hard,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalars_keep_their_literal_text() {
        let cfg: Config = serde_yaml_ng::from_str(
            "version: 1\nserver: {name: t, transport: stdio}\ngroups:\n  g:\n    - {name: a, tag: 1.20, unit: app@1.10, image: app, extra: 1.10}\n",
        )
        .expect("config parses");
        let entry = &cfg.groups["g"][0];
        assert_eq!(entry.tag.as_deref(), Some("1.20"));
        assert_eq!(entry.unit.as_deref(), Some("app@1.10"));
        assert_eq!(entry.extra["image"].0, "app");
        assert_eq!(entry.extra["extra"].0, "1.10");
    }

    #[test]
    fn optional_scalars_accept_null() {
        let cfg: Config = serde_yaml_ng::from_str(
            "version: 1\nserver: {name: t, transport: stdio}\ngroups:\n  g:\n    - {name: a, tag: null}\n",
        )
        .expect("config parses");
        assert_eq!(cfg.groups["g"][0].tag, None);
    }

    #[test]
    fn extra_fields_reject_null() {
        let err = serde_yaml_ng::from_str::<Config>(
            "version: 1\nserver: {name: t, transport: stdio}\ngroups:\n  g:\n    - {name: a, extra: null}\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains("must not be null"), "{err}");
    }
}
