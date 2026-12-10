//! Placeholder parsing, parameter validation and argv assembly.
//!
//! Values are validated first, then substituted into the template, then each
//! resulting element is single-quoted. Because escaping happens *after*
//! substitution, a parameter can never escape its argv element.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::config::{CommandTemplate, Config, ParamSpec};
use crate::security::{has_control_chars, shell_escape};

/// Maximum length of a single parameter value.
pub const MAX_PARAM_LEN: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    pub param: String,
    pub field: Option<String>,
}

/// Extracts `${name}` and `${name.field}` occurrences. A stray `$` is literal.
pub fn placeholders(template: &str) -> Result<Vec<Placeholder>, String> {
    let mut out = Vec::new();
    let bytes: Vec<char> = template.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '$' && i + 1 < bytes.len() && bytes[i + 1] == '{' {
            let start = i + 2;
            let mut j = start;
            while j < bytes.len() && bytes[j] != '}' {
                j += 1;
            }
            if j >= bytes.len() {
                return Err(format!("unterminated placeholder in: {template}"));
            }
            let inner: String = bytes[start..j].iter().collect();
            if inner.is_empty() {
                return Err(format!("empty placeholder in: {template}"));
            }
            let mut parts = inner.split('.');
            let param = parts.next().unwrap_or_default().to_string();
            let field = parts.next().map(|s| s.to_string());
            if parts.next().is_some() {
                return Err(format!("placeholder has too many dots: ${{{inner}}}"));
            }
            if !is_ident(&param) || field.as_deref().is_some_and(|f| !is_ident(f)) {
                return Err(format!("invalid placeholder name: ${{{inner}}}"));
            }
            out.push(Placeholder { param, field });
            i = j + 1;
        } else {
            i += 1;
        }
    }
    Ok(out)
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[derive(Debug, Clone)]
pub struct ResolvedParam {
    pub value: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedCommand {
    /// argv with the program as element 0, not shell-escaped.
    pub argv: Vec<String>,
    /// A single shell line: every element escaped and joined by spaces.
    pub line: String,
}

pub fn resolve(
    template: &CommandTemplate,
    input: &BTreeMap<String, String>,
    cfg: &Config,
) -> Result<ResolvedCommand, String> {
    for key in input.keys() {
        if !template.params.contains_key(key) {
            return Err(format!(
                "unknown parameter '{key}' for command '{}'",
                template.name
            ));
        }
    }

    // Group-backed parameters are resolved first: they carry the baseline that
    // `tag_increasing` compares against.
    let group_param = template
        .params
        .iter()
        .find(|(_, spec)| spec.is_group_backed())
        .map(|(name, _)| name.clone());

    let mut resolved: BTreeMap<String, ResolvedParam> = BTreeMap::new();
    if let Some(group_name) = &group_param {
        let spec = &template.params[group_name];
        let raw = input
            .get(group_name)
            .ok_or_else(|| format!("missing required parameter '{group_name}'"))?;
        resolved.insert(
            group_name.clone(),
            resolve_one(group_name, spec, raw, cfg, None)?,
        );
    }
    for (name, spec) in &template.params {
        if group_param.as_deref() == Some(name.as_str()) {
            continue;
        }
        let from_default = !input.contains_key(name);
        let default_value: String;
        let raw = match input.get(name) {
            Some(value) => value.as_str(),
            None => match &spec.default {
                Some(default) => {
                    default_value = substitute(default, &resolved)
                        .map_err(|e| format!("parameter '{name}': {e}"))?;
                    default_value.as_str()
                }
                None => return Err(format!("missing required parameter '{name}'")),
            },
        };
        let baseline = if spec.validators.iter().any(|v| v == "tag_increasing") {
            group_param
                .as_ref()
                .and_then(|g| baseline_tag(template, g, &resolved, cfg))
        } else {
            None
        };
        let value = resolve_one(name, spec, raw, cfg, baseline).map_err(|e| {
            if from_default {
                format!("{e} (from default)")
            } else {
                e
            }
        })?;
        resolved.insert(name.clone(), value);
    }

    let mut argv = Vec::with_capacity(template.args.len() + 1);
    argv.push(template.program_path().to_string());
    for arg in &template.args {
        argv.push(substitute(arg, &resolved)?);
    }

    for element in &argv {
        if has_control_chars(element) {
            return Err(format!(
                "command element contains control characters: {:?}",
                element.escape_debug()
            ));
        }
    }

    let line = argv
        .iter()
        .map(|a| shell_escape(a))
        .collect::<Vec<_>>()
        .join(" ");
    Ok(ResolvedCommand { argv, line })
}

fn substitute(arg: &str, resolved: &BTreeMap<String, ResolvedParam>) -> Result<String, String> {
    let mut out = String::with_capacity(arg.len());
    let chars: Vec<char> = arg.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            let start = i + 2;
            let mut j = start;
            while j < chars.len() && chars[j] != '}' {
                j += 1;
            }
            let inner: String = chars[start..j].iter().collect();
            let mut parts = inner.split('.');
            let param = parts.next().unwrap_or_default();
            let field = parts.next();
            let value = resolved
                .get(param)
                .ok_or_else(|| format!("placeholder '${{{inner}}}' has no parameter"))?;
            match field {
                None => out.push_str(&value.value),
                Some(f) => {
                    let v = value
                        .fields
                        .get(f)
                        .ok_or_else(|| format!("parameter '{param}' has no field '{f}'"))?;
                    out.push_str(v);
                }
            }
            i = j + 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    Ok(out)
}

/// The `tag` of the entry selected by the group-backed parameter, which is the
/// baseline for `tag_increasing`. `None` means no group parameter exists (the
/// loader rejects that), `Some(None)` means the entry has no tag configured.
fn baseline_tag(
    template: &CommandTemplate,
    group_param: &str,
    resolved: &BTreeMap<String, ResolvedParam>,
    cfg: &Config,
) -> Option<Option<String>> {
    let spec = template.params.get(group_param)?;
    let entry_name = resolved.get(group_param)?.value.clone();
    let entry = spec
        .group_names()
        .iter()
        .filter_map(|group| cfg.group(group))
        .flatten()
        .find(|e| e.name == entry_name)?;
    Some(entry.tag.clone())
}

/// Applies the normalize steps and the length/control-character bounds that
/// every value passes through, whether it came from the caller or a default.
/// `label` names the value in errors (`parameter 'x'` / `default for 'x'`).
fn normalize_and_bound(label: &str, spec: &ParamSpec, raw: &str) -> Result<String, String> {
    let mut value = raw.to_string();
    for step in &spec.normalize {
        apply_normalize(step, &mut value)?;
    }

    if has_control_chars(&value) {
        return Err(format!("{label} contains control characters"));
    }
    if value.len() > spec.max_len.unwrap_or(MAX_PARAM_LEN) {
        return Err(format!(
            "{label} is longer than {} bytes",
            spec.max_len.unwrap_or(MAX_PARAM_LEN)
        ));
    }
    Ok(value)
}

/// Enum, type and pattern checks. Validators are excluded because
/// `tag_increasing` needs the selected entry's tag as a baseline.
fn check_builtin(label: &str, spec: &ParamSpec, value: &str) -> Result<(), String> {
    if let Some(choices) = &spec.choices
        && !choices.iter().any(|c| c == value)
    {
        return Err(format!("{label}: '{value}' is not one of {:?}", choices));
    }

    match spec.ty.as_deref() {
        Some("integer") => {
            let n: i64 = value
                .parse()
                .map_err(|_| format!("{label} must be an integer, got '{value}'"))?;
            if let Some(min) = spec.min
                && n < min
            {
                return Err(format!("{label} must be >= {min}, got {n}"));
            }
            if let Some(max) = spec.max
                && n > max
            {
                return Err(format!("{label} must be <= {max}, got {n}"));
            }
        }
        Some("string") | None => {}
        Some(other) => return Err(format!("unknown parameter type '{other}'")),
    }

    if let Some(pattern) = &spec.pattern {
        let re = regex::Regex::new(pattern)
            .map_err(|e| format!("{label} has invalid match pattern: {e}"))?;
        if !re.is_match(value) {
            return Err(format!("{label} does not match the required pattern"));
        }
    }
    Ok(())
}

/// Validates a literal default at load time. Placeholders are skipped by the
/// caller: their value depends on the group entry and is checked per call.
/// Validators are skipped because `tag_increasing` needs the runtime baseline.
pub(crate) fn check_default(name: &str, spec: &ParamSpec, default: &str) -> Result<(), String> {
    let label = format!("default for '{name}'");
    let value = normalize_and_bound(&label, spec, default)?;
    check_builtin(&label, spec, &value)
}

fn resolve_one(
    name: &str,
    spec: &ParamSpec,
    raw: &str,
    cfg: &Config,
    baseline: Option<Option<String>>,
) -> Result<ResolvedParam, String> {
    let label = format!("parameter '{name}'");
    let value = normalize_and_bound(&label, spec, raw)?;

    if spec.is_group_backed() {
        let groups = spec.group_names();
        let entry = groups
            .iter()
            .filter_map(|group| cfg.group(group))
            .flatten()
            .find(|entry| entry.name == value)
            .ok_or_else(|| match groups.as_slice() {
                [group] => format!("{label}: '{value}' is not in group '{group}'"),
                _ => format!("{label}: '{value}' is not in groups {groups:?}"),
            })?;
        // Validators on a group parameter itself are rejected at load time.
        run_validators(name, spec, &value, None)?;
        return Ok(ResolvedParam {
            value: entry.name.clone(),
            fields: entry.fields(),
        });
    }

    check_builtin(&label, spec, &value)?;
    run_validators(name, spec, &value, baseline)?;
    Ok(ResolvedParam {
        value,
        fields: BTreeMap::new(),
    })
}

fn apply_normalize(step: &str, value: &mut String) -> Result<(), String> {
    if let Some(suffix) = step.strip_prefix("strip_suffix:") {
        if let Some(stripped) = value.strip_suffix(suffix) {
            *value = stripped.to_string();
        }
        Ok(())
    } else if step == "lowercase" {
        *value = value.to_lowercase();
        Ok(())
    } else if step == "trim" {
        *value = value.trim().to_string();
        Ok(())
    } else {
        Err(format!("unknown normalize step '{step}'"))
    }
}

fn run_validators(
    name: &str,
    spec: &ParamSpec,
    value: &str,
    baseline: Option<Option<String>>,
) -> Result<(), String> {
    for v in &spec.validators {
        match v.as_str() {
            "tag_increasing" => {
                let Some(current) = baseline.as_ref() else {
                    return Err(format!(
                        "validator 'tag_increasing' on '{name}' needs a group-backed sibling parameter"
                    ));
                };
                let Some(current) = current else {
                    // No baseline tag configured: nothing to compare against.
                    continue;
                };
                // Equal or newer are both fine; non-numeric tags are not comparable.
                if let Some(Ordering::Less) = compare_tags(value, current) {
                    return Err(format!(
                        "tag '{value}' is older than the current tag '{current}'"
                    ));
                }
            }
            other => return Err(format!("unknown validator '{other}'")),
        }
    }
    Ok(())
}

/// Compares dotted numeric tags (`1.2.3`, `v2.0`). A `-suffix` is ignored, so
/// `13.3.2-slim` orders by `13.3.2`. Returns `None` for anything without a
/// purely numeric core (`latest`, `main`, `9-alpine` is comparable but
/// `stable-alpine` is not).
pub fn compare_tags(a: &str, b: &str) -> Option<Ordering> {
    fn parts(tag: &str) -> Option<Vec<u64>> {
        let t = tag.trim().strip_prefix(['v', 'V']).unwrap_or(tag.trim());
        let core = t.split('-').next().unwrap_or(t);
        if core.is_empty() {
            return None;
        }
        core.split('.')
            .map(|p| {
                if p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()) {
                    None
                } else {
                    p.parse::<u64>().ok()
                }
            })
            .collect()
    }
    let mut pa = parts(a)?;
    let mut pb = parts(b)?;
    let len = pa.len().max(pb.len());
    pa.resize(len, 0);
    pb.resize(len, 0);
    Some(pa.cmp(&pb))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_placeholders() {
        let p = placeholders("docker.io/acme/${name}:${name.tag}").unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].param, "name");
        assert_eq!(p[0].field, None);
        assert_eq!(p[1].field.as_deref(), Some("tag"));
    }

    #[test]
    fn rejects_unterminated() {
        assert!(placeholders("${name").is_err());
    }

    #[test]
    fn numeric_tag_ordering() {
        assert_eq!(compare_tags("1.2.10", "1.2.9"), Some(Ordering::Greater));
        assert_eq!(compare_tags("v1.2", "1.2.0"), Some(Ordering::Equal));
        assert_eq!(compare_tags("latest", "1.0"), None);
        // A suffix is ignored: only the numeric core is ordered.
        assert_eq!(compare_tags("1.0.0-rc1", "1.0.0"), Some(Ordering::Equal));
        assert_eq!(compare_tags("13.3.2-slim", "13.3.2"), Some(Ordering::Equal));
        assert_eq!(
            compare_tags("13.4.0-slim", "13.3.9-slim"),
            Some(Ordering::Greater)
        );
        assert_eq!(compare_tags("9-alpine", "10-alpine"), Some(Ordering::Less));
        assert_eq!(compare_tags("stable-alpine", "1"), None);
    }

    #[test]
    fn tag_increasing_uses_the_group_tag_as_baseline() {
        let yaml = r#"
version: 1
server: {name: t, transport: stdio}
groups:
  containers:
    - {name: app-one, tag: 2.0.0}
commands:
  - name: pull
    program: /bin/echo
    args: ["${name}", "${tag}"]
    params:
      name: {group: containers}
      tag: {type: string, validators: [tag_increasing]}
"#;
        let cfg: Config = serde_yaml_ng::from_str(yaml).expect("config parses");
        let command = &cfg.commands[0];
        let mut input = BTreeMap::new();
        input.insert("name".to_string(), "app-one".to_string());

        input.insert("tag".to_string(), "1.9.9".to_string());
        let err = resolve(command, &input, &cfg).unwrap_err();
        assert!(err.contains("older"), "{err}");

        input.insert("tag".to_string(), "2.1.0".to_string());
        assert!(resolve(command, &input, &cfg).is_ok());
    }

    #[test]
    fn multiple_groups_and_a_default_tag() {
        let yaml = r#"
version: 1
server: {name: t, transport: stdio}
groups:
  versioned:
    - {name: app, image: docker.io/app, tag: 2.0.0}
  fixed:
    - {name: db, image: docker.io/db, tag: 9-alpine}
commands:
  - name: pull
    program: /bin/echo
    args: ["pull", "${name.image}:${tag}"]
    params:
      name: {groups: [versioned, fixed]}
      tag: {type: string, validators: [tag_increasing], default: "${name.tag}"}
"#;
        let cfg: Config = serde_yaml_ng::from_str(yaml).expect("config parses");
        let command = &cfg.commands[0];
        let mut input = BTreeMap::new();
        input.insert("name".to_string(), "db".to_string());

        // Omitted tag falls back to the entry's tag, which equals the baseline.
        let resolved = resolve(command, &input, &cfg).expect("default tag");
        assert_eq!(resolved.argv.last().unwrap(), "docker.io/db:9-alpine");

        input.insert("name".to_string(), "app".to_string());
        input.insert("tag".to_string(), "2.1.0".to_string());
        assert!(resolve(command, &input, &cfg).is_ok());

        input.insert("tag".to_string(), "1.9.0".to_string());
        let err = resolve(command, &input, &cfg).unwrap_err();
        assert!(err.contains("older"), "{err}");

        input.insert("name".to_string(), "nope".to_string());
        let err = resolve(command, &input, &cfg).unwrap_err();
        assert!(err.contains("not in groups"), "{err}");
    }

    #[test]
    fn a_literal_default_is_applied_when_omitted() {
        let yaml = r#"
version: 1
server: {name: t, transport: stdio}
commands:
  - name: svc
    program: /bin/echo
    args: ["${action}"]
    params:
      action: {enum: [start, stop], normalize: [lowercase], default: START}
"#;
        let cfg: Config = serde_yaml_ng::from_str(yaml).expect("config parses");
        let resolved = resolve(&cfg.commands[0], &BTreeMap::new(), &cfg).expect("default");
        assert_eq!(resolved.argv.last().unwrap(), "start");
    }

    #[test]
    fn a_mixed_default_substitutes_the_group_field() {
        let yaml = r#"
version: 1
server: {name: t, transport: stdio}
groups:
  g:
    - {name: a, tag: '1.0'}
commands:
  - name: x
    program: /bin/echo
    args: ["${name}", "${tag}"]
    params:
      name: {group: g}
      tag: {type: string, default: "v${name.tag}"}
"#;
        let cfg: Config = serde_yaml_ng::from_str(yaml).expect("config parses");
        let mut input = BTreeMap::new();
        input.insert("name".to_string(), "a".to_string());
        let resolved = resolve(&cfg.commands[0], &input, &cfg).expect("default");
        assert_eq!(resolved.argv.last().unwrap(), "v1.0");
    }

    #[test]
    fn a_default_that_fails_validation_says_it_came_from_the_default() {
        let yaml = r#"
version: 1
server: {name: t, transport: stdio}
groups:
  g:
    - {name: a, tag: abcdef}
commands:
  - name: x
    program: /bin/echo
    args: ["${name}", "${tag}"]
    params:
      name: {group: g}
      tag: {type: string, max_len: 3, default: "${name.tag}"}
"#;
        let cfg: Config = serde_yaml_ng::from_str(yaml).expect("config parses");
        let command = &cfg.commands[0];
        let mut input = BTreeMap::new();
        input.insert("name".to_string(), "a".to_string());

        let err = resolve(command, &input, &cfg).unwrap_err();
        assert!(err.contains("longer than 3 bytes"), "{err}");
        assert!(err.contains("from default"), "{err}");

        input.insert("tag".to_string(), "toolong".to_string());
        let err = resolve(command, &input, &cfg).unwrap_err();
        assert!(err.contains("longer than 3 bytes"), "{err}");
        assert!(!err.contains("from default"), "{err}");
    }

    #[test]
    fn escaping_is_per_element() {
        assert_eq!(shell_escape("a;rm -rf /"), "'a;rm -rf /'");
    }
}
