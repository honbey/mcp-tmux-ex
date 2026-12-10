use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::render;
use crate::security;

use super::{
    CONFIG_VERSION, CommandTemplate, Config, MAX_CAPTURE_LINES, MIN_CAPTURE_LINES, ParamSpec,
};

pub fn validate(cfg: &mut Config) -> Result<(), String> {
    if cfg.version != CONFIG_VERSION {
        return Err(format!(
            "unsupported config version {} (expected {CONFIG_VERSION})",
            cfg.version
        ));
    }
    check_server(cfg)?;
    check_tmux(cfg)?;
    check_execution(cfg)?;
    check_groups(cfg)?;
    check_commands(cfg)?;
    check_raw(cfg)?;
    check_allowed_folders(cfg)?;
    check_state(cfg)?;
    Ok(())
}

fn check_state(cfg: &Config) -> Result<(), String> {
    if let Some(path) = &cfg.state.path
        && (path.trim().is_empty() || security::has_control_chars(path))
    {
        return Err(format!("state.path is not a valid path: {path:?}"));
    }
    Ok(())
}

fn check_server(cfg: &Config) -> Result<(), String> {
    if cfg.server.name.trim().is_empty() {
        return Err("server.name must not be empty".into());
    }
    if cfg.server.port == 0 {
        return Err("server.port must be greater than 0".into());
    }
    if cfg.server.transport == super::Transport::Http {
        let host = cfg.server.host.as_str();
        let loopback = host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        let unspecified = matches!(host, "0.0.0.0" | "::" | "[::]");
        if unspecified && cfg.server.allowed_hosts.is_empty() {
            return Err(format!(
                "server.host '{host}' listens on every interface, so server.allowed_hosts must \
                 list the names or IPs clients use (e.g. [\"192.168.1.10\"]): the Host allowlist \
                 is what blocks DNS-rebinding requests"
            ));
        }
        for entry in &cfg.server.allowed_hosts {
            let entry = entry.trim();
            if entry.is_empty() || security::has_control_chars(entry) {
                return Err(format!(
                    "server.allowed_hosts entry is not a host name or IP: {entry:?}"
                ));
            }
        }
        for origin in &cfg.server.allowed_origins {
            if !(origin.starts_with("http://") || origin.starts_with("https://")) {
                return Err(format!(
                    "server.allowed_origins entry must be an origin like https://app.example: {origin:?}"
                ));
            }
        }
        if !loopback && !has_token(cfg) {
            return Err(format!(
                "server.host '{host}' is not loopback: a bearer token is required \
                 (server.auth.bearer_token_env or bearer_token_file)"
            ));
        }
    }
    Ok(())
}

pub fn has_token(cfg: &Config) -> bool {
    if let Some(var) = &cfg.server.auth.bearer_token_env
        && let Ok(v) = std::env::var(var)
        && !v.trim().is_empty()
    {
        return true;
    }
    if let Some(path) = &cfg.server.auth.bearer_token_file
        && let Ok(v) = std::fs::read_to_string(path)
        && !v.trim().is_empty()
    {
        return true;
    }
    false
}

fn check_tmux(cfg: &Config) -> Result<(), String> {
    let t = &cfg.tmux;
    for (label, p) in [("tmux.path", &t.path), ("tmux.shell", &t.shell)] {
        let path = Path::new(p);
        if !path.is_absolute() {
            return Err(format!("{label} must be an absolute path: {p}"));
        }
        let meta =
            std::fs::metadata(path).map_err(|e| format!("{label} does not exist: {p} ({e})"))?;
        if !meta.is_file() {
            return Err(format!("{label} is not a file: {p}"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.mode() & 0o111 == 0 {
                return Err(format!("{label} is not executable: {p}"));
            }
        }
    }
    if !security::is_safe_name(&t.socket) {
        return Err(format!("tmux.socket is not a safe name: {}", t.socket));
    }
    if !security::is_safe_name(&t.session) {
        return Err(format!("tmux.session is not a safe name: {}", t.session));
    }
    if t.history_limit < 100 {
        return Err("tmux.history_limit must be >= 100".into());
    }
    for s in &t.shell_args {
        if security::has_control_chars(s) {
            return Err(format!(
                "tmux.shell_args contains control characters: {s:?}"
            ));
        }
    }
    for key in &t.env_passthrough {
        if matches!(key.as_str(), "PATH" | "SHELL" | "TERM") {
            return Err(format!(
                "tmux.env_passthrough must not override {key}: the tmux client pins it"
            ));
        }
        if key.is_empty() || security::has_control_chars(key) {
            return Err(format!(
                "tmux.env_passthrough has an invalid variable name: {key:?}"
            ));
        }
    }
    Ok(())
}

fn check_execution(cfg: &Config) -> Result<(), String> {
    let e = &cfg.execution;
    if e.timeout_seconds == 0 || e.timeout_seconds > 3600 {
        return Err("execution.timeout_seconds must be in 1..=3600".into());
    }
    if e.max_output_chars < 1000 || e.max_output_chars > 1_000_000 {
        return Err("execution.max_output_chars must be in 1000..=1000000".into());
    }
    if e.capture_lines < MIN_CAPTURE_LINES || e.capture_lines > MAX_CAPTURE_LINES {
        return Err(format!(
            "execution.capture_lines must be in {MIN_CAPTURE_LINES}..={MAX_CAPTURE_LINES}"
        ));
    }
    Ok(())
}

fn check_groups(cfg: &Config) -> Result<(), String> {
    // `check_version` addresses an entry by name alone, so a name that appears
    // in two groups would silently resolve to whichever group comes first.
    let mut owners: BTreeMap<&str, &str> = BTreeMap::new();
    for (group, entries) in &cfg.groups {
        if !security::is_safe_name(group) {
            return Err(format!("group name is not safe: {group}"));
        }
        if entries.is_empty() {
            return Err(format!("group '{group}' is empty"));
        }
        let mut seen = BTreeSet::new();
        for entry in entries {
            if !is_entry_name(&entry.name) {
                return Err(format!(
                    "group '{group}': entry name '{}' is not allowed",
                    entry.name
                ));
            }
            if !seen.insert(entry.name.clone()) {
                return Err(format!("group '{group}': duplicate entry '{}'", entry.name));
            }
            if let Some(previous) = owners.insert(entry.name.as_str(), group) {
                return Err(format!(
                    "entry '{}' appears in groups '{previous}' and '{group}'",
                    entry.name
                ));
            }
            for (label, value) in [("unit", &entry.unit), ("tag", &entry.tag)] {
                if let Some(value) = value
                    && security::has_control_chars(value)
                {
                    return Err(format!(
                        "group '{group}': entry '{}' has control characters in {label}",
                        entry.name
                    ));
                }
            }
            // `name`/`unit`/`tag` are real struct fields, so serde has already
            // consumed them; only genuinely extra fields can appear here.
            for key in entry.extra.keys() {
                if !is_field_name(key) {
                    return Err(format!(
                        "group '{group}': field '{key}' is not a valid identifier"
                    ));
                }
                let value = &entry.extra[key].0;
                if security::has_control_chars(value) {
                    return Err(format!(
                        "group '{group}': field '{key}' contains control characters"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn is_entry_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' || c == '@')
}

fn is_field_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn check_commands(cfg: &Config) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for cmd in &cfg.commands {
        if !security::is_safe_command_name(&cmd.name) {
            return Err(format!(
                "command name '{}' must be [A-Za-z0-9][A-Za-z0-9_-]{{0,63}} (no '.': tmux reads it as a pane separator)",
                cmd.name
            ));
        }
        if !seen.insert(cmd.name.clone()) {
            return Err(format!("duplicate command name '{}'", cmd.name));
        }
        check_command(cfg, cmd)?;
    }
    Ok(())
}

fn check_command(cfg: &Config, cmd: &CommandTemplate) -> Result<(), String> {
    security::check_program_file(cmd.program_path())
        .map_err(|e| format!("command '{}': {e}", cmd.name))?;
    if let Some(denied) = security::denied_program(cmd.program_path(), &cfg.security.deny_binaries)
    {
        return Err(format!(
            "command '{}': program '{denied}' is on the deny list",
            cmd.name
        ));
    }

    if let Some(timeout) = cmd.timeout_seconds
        && (timeout == 0 || timeout > 3600)
    {
        return Err(format!(
            "command '{}': timeout_seconds must be in 1..=3600",
            cmd.name
        ));
    }

    // Program-specific rules key off either the configured name or the
    // resolved one; a symlink must not be able to rename `podman` to `podctl`.
    let is_by = |wanted: &str| security::program_matches(cmd.program_path(), wanted);

    if is_by("systemctl") && cmd.args.first().map(String::as_str) != Some("--user") {
        return Err(format!(
            "command '{}': systemctl templates must start with '--user' (only user units are allowed)",
            cmd.name
        ));
    }
    if is_by("podman") {
        // The subcommand must be the first argument and a literal. A global
        // flag in front of it would make the effective subcommand depend on
        // call-time data (`--log-level warn ${sub}`), which is what this rule
        // forbids. Only leaf, read-only/pull subcommands are accepted.
        let Some(sub) = cmd.args.first() else {
            return Err(format!(
                "command '{}': podman templates must start with a literal subcommand",
                cmd.name
            ));
        };
        if sub.starts_with('-') {
            return Err(format!(
                "command '{}': podman templates must start with the literal subcommand, before any global flags",
                cmd.name
            ));
        }
        if sub.contains("${") {
            return Err(format!(
                "command '{}': podman's subcommand must be a literal, not a placeholder",
                cmd.name
            ));
        }
        if !security::PODMAN_ALLOWED_SUBCOMMANDS.contains(&sub.as_str()) {
            return Err(format!(
                "command '{}': podman subcommand '{sub}' is not allowed in templates",
                cmd.name
            ));
        }
    }

    let mut used_params = BTreeSet::new();
    for (idx, arg) in cmd.args.iter().enumerate() {
        if security::has_control_chars(arg) {
            return Err(format!(
                "command '{}': args[{idx}] contains control characters",
                cmd.name
            ));
        }
        for ph in render::placeholders(arg).map_err(|e| format!("command '{}': {e}", cmd.name))? {
            used_params.insert(ph.param.clone());
            let spec = cmd.params.get(&ph.param).ok_or_else(|| {
                format!(
                    "command '{}': placeholder '${{{}}}' has no matching parameter",
                    cmd.name, ph.param
                )
            })?;
            if let Some(field) = &ph.field {
                if !spec.is_group_backed() {
                    return Err(format!(
                        "command '{}': '${{{}.{}}}' needs a group-backed parameter",
                        cmd.name, ph.param, field
                    ));
                }
                check_group_field(
                    cfg,
                    &cmd.name,
                    spec,
                    field,
                    &format!("'${{{}.{}}}'", ph.param, field),
                )?;
            }
        }
    }

    // A default is only substituted when the caller omits the parameter, but a
    // parameter referenced from a default is still used by the template.
    for (name, spec) in &cmd.params {
        let Some(default) = &spec.default else {
            continue;
        };
        for ph in render::placeholders(default)
            .map_err(|e| format!("command '{}': parameter '{name}': {e}", cmd.name))?
        {
            used_params.insert(ph.param);
        }
    }

    for (name, spec) in &cmd.params {
        if !used_params.contains(name) {
            return Err(format!(
                "command '{}': parameter '{name}' is declared but never used",
                cmd.name
            ));
        }
        check_param(cfg, cmd, name, spec)?;
    }

    // Checked last: an empty groups list or an unknown group is the more
    // specific error, so it must win over the count.
    let group_params: Vec<&str> = cmd
        .params
        .iter()
        .filter(|(_, spec)| spec.is_group_backed())
        .map(|(name, _)| name.as_str())
        .collect();
    if group_params.len() > 1 {
        let names = group_params
            .iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "command '{}': parameters {names} are all group-backed; a template may have at most one",
            cmd.name
        ));
    }

    if let Some(cwd) = &cmd.cwd {
        check_cwd(cfg, cmd, cwd)?;
    }
    Ok(())
}

/// `${param.field}` is only valid when every entry of every listed group has
/// that field; the result would otherwise be a runtime error for some choices.
fn check_group_field(
    cfg: &Config,
    cmd_name: &str,
    spec: &ParamSpec,
    field: &str,
    what: &str,
) -> Result<(), String> {
    for group in spec.group_names() {
        let entries = cfg
            .groups
            .get(group)
            .ok_or_else(|| format!("command '{cmd_name}': group '{group}' does not exist"))?;
        for entry in entries {
            if !entry.fields().contains_key(field) {
                return Err(format!(
                    "command '{cmd_name}': {what}: entry '{}' of group '{group}' has no field '{field}'",
                    entry.name
                ));
            }
        }
    }
    Ok(())
}

fn check_param(
    cfg: &Config,
    cmd: &CommandTemplate,
    name: &str,
    spec: &ParamSpec,
) -> Result<(), String> {
    if spec.group.is_some() && spec.groups.is_some() {
        return Err(format!(
            "command '{}': parameter '{name}' cannot declare both group and groups",
            cmd.name
        ));
    }
    let sources = [
        spec.is_group_backed(),
        spec.choices.is_some(),
        spec.ty.is_some(),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    if sources != 1 {
        return Err(format!(
            "command '{}': parameter '{name}' must declare exactly one of group / groups / enum / type",
            cmd.name
        ));
    }
    if let Some(ty) = &spec.ty
        && ty != "string"
        && ty != "integer"
    {
        return Err(format!(
            "command '{}': parameter '{name}' has unknown type '{ty}' (expected string or integer)",
            cmd.name
        ));
    }
    if let Some(choices) = &spec.choices {
        if choices.is_empty() {
            return Err(format!(
                "command '{}': parameter '{name}' has an empty enum",
                cmd.name
            ));
        }
        for choice in choices {
            if security::has_control_chars(choice) {
                return Err(format!(
                    "command '{}': parameter '{name}' has control characters in enum value {choice:?}",
                    cmd.name
                ));
            }
        }
    }
    if spec.is_group_backed() {
        let groups = spec.group_names();
        if groups.is_empty() {
            return Err(format!(
                "command '{}': parameter '{name}' has an empty groups list",
                cmd.name
            ));
        }
        let unique: BTreeSet<&str> = groups.iter().copied().collect();
        if unique.len() != groups.len() {
            return Err(format!(
                "command '{}': parameter '{name}' lists the same group twice",
                cmd.name
            ));
        }
        for group in &groups {
            if !cfg.groups.contains_key(*group) {
                return Err(format!(
                    "command '{}': parameter '{name}' references unknown group '{group}'",
                    cmd.name
                ));
            }
        }
        if spec.pattern.is_some() || spec.min.is_some() || spec.max.is_some() {
            return Err(format!(
                "command '{}': parameter '{name}' cannot combine group with match/min/max",
                cmd.name
            ));
        }
    }

    if spec.ty.as_deref() != Some("integer") && (spec.min.is_some() || spec.max.is_some()) {
        return Err(format!(
            "command '{}': parameter '{name}' can only use min/max with type=integer",
            cmd.name
        ));
    }
    if spec.ty.as_deref() == Some("integer") {
        if spec.pattern.is_some() {
            return Err(format!(
                "command '{}': parameter '{name}' cannot combine type=integer with match",
                cmd.name
            ));
        }
        if let (Some(min), Some(max)) = (spec.min, spec.max)
            && min > max
        {
            return Err(format!(
                "command '{}': parameter '{name}' has min > max",
                cmd.name
            ));
        }
    }
    if let Some(pattern) = &spec.pattern {
        regex::Regex::new(pattern).map_err(|e| {
            format!(
                "command '{}': parameter '{name}' has an invalid match pattern: {e}",
                cmd.name
            )
        })?;
    }
    for step in &spec.normalize {
        let ok = step.starts_with("strip_suffix:") || step == "lowercase" || step == "trim";
        if !ok {
            return Err(format!(
                "command '{}': parameter '{name}' uses unknown normalize step '{step}'",
                cmd.name
            ));
        }
    }
    for v in &spec.validators {
        if v != "tag_increasing" {
            return Err(format!(
                "command '{}': parameter '{name}' uses unknown validator '{v}'",
                cmd.name
            ));
        }
        if spec.is_group_backed() {
            return Err(format!(
                "command '{}': parameter '{name}': '{v}' applies to the version parameter, not to the group parameter",
                cmd.name
            ));
        }
        let group_params = cmd
            .params
            .iter()
            .filter(|(other, spec)| other.as_str() != name && spec.is_group_backed())
            .count();
        if group_params != 1 {
            return Err(format!(
                "command '{}': parameter '{name}': '{v}' needs exactly one group-backed parameter beside it (found {group_params})",
                cmd.name
            ));
        }
    }

    // Checked last: a bad declaration above (type, match, min/max, normalize,
    // validator) is the root cause, so it must not be blamed on the default.
    if let Some(default) = &spec.default {
        if spec.is_group_backed() {
            return Err(format!(
                "command '{}': parameter '{name}' is group-backed and cannot have a default",
                cmd.name
            ));
        }
        if security::has_control_chars(default) {
            return Err(format!(
                "command '{}': parameter '{name}' has control characters in its default",
                cmd.name
            ));
        }
        let placeholders = render::placeholders(default)
            .map_err(|e| format!("command '{}': parameter '{name}': {e}", cmd.name))?;
        if placeholders.is_empty() {
            render::check_default(name, spec, default)
                .map_err(|e| format!("command '{}': {e}", cmd.name))?;
        }
        for ph in placeholders {
            if ph.param == *name {
                return Err(format!(
                    "command '{}': parameter '{name}' has a default that references itself",
                    cmd.name
                ));
            }
            let target = cmd.params.get(&ph.param).ok_or_else(|| {
                format!(
                    "command '{}': default for '{name}' references unknown parameter '{}'",
                    cmd.name, ph.param
                )
            })?;
            if !target.is_group_backed() {
                return Err(format!(
                    "command '{}': default for '{name}' may only reference the group-backed parameter",
                    cmd.name
                ));
            }
            if let Some(field) = &ph.field {
                check_group_field(
                    cfg,
                    &cmd.name,
                    target,
                    field,
                    &format!("default for '{name}'"),
                )?;
            }
        }
    }
    Ok(())
}

fn check_cwd(cfg: &Config, cmd: &CommandTemplate, cwd: &str) -> Result<(), String> {
    if security::has_control_chars(cwd) {
        return Err(format!(
            "command '{}': cwd contains control characters",
            cmd.name
        ));
    }
    let path = Path::new(cwd);
    if !path.is_absolute() {
        return Err(format!(
            "command '{}': cwd must be an absolute path: {cwd}",
            cmd.name
        ));
    }
    let real = std::fs::canonicalize(path)
        .map_err(|e| format!("command '{}': cwd not accessible: {cwd} ({e})", cmd.name))?;
    if !real.is_dir() {
        return Err(format!(
            "command '{}': cwd is not a directory: {cwd}",
            cmd.name
        ));
    }
    if !cfg.allowed_folders.is_empty() && !security::path_in_folders(&real, &cfg.allowed_folders) {
        return Err(format!(
            "command '{}': cwd '{cwd}' is outside allowed_folders",
            cmd.name
        ));
    }
    Ok(())
}

fn check_allowed_folders(cfg: &Config) -> Result<(), String> {
    for f in &cfg.allowed_folders {
        let p = Path::new(f);
        if !p.is_absolute() {
            return Err(format!("allowed_folders entry must be absolute: {f}"));
        }
        if f.contains('*') && !f.ends_with("/**") {
            return Err(format!(
                "allowed_folders entry may only use a trailing '/**': {f}"
            ));
        }
        let base = f.strip_suffix("/**").unwrap_or(f);
        if !Path::new(base).is_dir() {
            return Err(format!("allowed_folders entry does not exist: {f}"));
        }
    }
    Ok(())
}

fn check_raw(cfg: &Config) -> Result<(), String> {
    if !cfg.raw.enabled {
        return Ok(());
    }
    if !security::is_safe_command_name(&cfg.raw.window) {
        return Err(format!("raw.window is not a safe name: {}", cfg.raw.window));
    }
    if cfg
        .commands
        .iter()
        .any(|c| c.enabled && crate::exec::window_for(&c.name) == cfg.raw.window)
    {
        return Err(format!(
            "raw.window '{}' collides with a command window",
            cfg.raw.window
        ));
    }
    if cfg.raw.timeout_seconds == 0 || cfg.raw.timeout_seconds > 3600 {
        return Err("raw.timeout_seconds must be in 1..=3600".into());
    }
    Ok(())
}

/// Used by `list_commands` to describe parameters without leaking internals.
/// A group parameter also lists its entry names, so a schema-driven caller
/// does not have to cross-reference `groups` to know the valid values.
pub fn param_schema(spec: &ParamSpec, cfg: &Config) -> BTreeMap<String, serde_json::Value> {
    let mut out = BTreeMap::new();
    if spec.is_group_backed() {
        match (&spec.group, &spec.groups) {
            (Some(group), _) => {
                out.insert("group".into(), group.clone().into());
            }
            (None, Some(groups)) => {
                out.insert("groups".into(), groups.clone().into());
            }
            _ => {}
        }
        let mut names: Vec<String> = Vec::new();
        for group in spec.group_names() {
            if let Some(entries) = cfg.group(group) {
                names.extend(entries.iter().map(|e| e.name.clone()));
            }
        }
        out.insert("enum".into(), names.into());
    }
    if let Some(default) = &spec.default {
        out.insert("default".into(), default.clone().into());
    }
    if let Some(choices) = &spec.choices {
        out.insert("enum".into(), choices.clone().into());
    }
    if let Some(ty) = &spec.ty {
        out.insert("type".into(), ty.clone().into());
    }
    if let Some(pattern) = &spec.pattern {
        out.insert("match".into(), pattern.clone().into());
    }
    if let Some(max_len) = spec.max_len {
        out.insert("max_len".into(), max_len.into());
    }
    if let Some(min) = spec.min {
        out.insert("min".into(), min.into());
    }
    if let Some(max) = spec.max {
        out.insert("max".into(), max.into());
    }
    if !spec.normalize.is_empty() {
        out.insert("normalize".into(), spec.normalize.clone().into());
    }
    if !spec.validators.is_empty() {
        out.insert("validators".into(), spec.validators.clone().into());
    }
    if let Some(d) = &spec.description {
        out.insert("description".into(), d.clone().into());
    }
    out
}
