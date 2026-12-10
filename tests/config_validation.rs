use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use mcp_tmux_ex::config::Config;

fn temp() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

fn write(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("config.yml");
    let mut f = std::fs::File::create(&path).expect("create config");
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
        .expect("chmod");
    f.write_all(body.as_bytes()).expect("write config");
    path
}

fn load(body: &str) -> Result<Config, String> {
    let dir = temp();
    let path = write(dir.path(), body);
    Config::load(&path)
}

const BASE: &str = "version: 1\nserver:\n  name: test\n  transport: stdio\n";

fn with_commands(commands: &str) -> String {
    format!("{BASE}commands:\n{commands}")
}

/// Program ownership is part of the threat model, so fixtures that impersonate
/// a system binary can only be created by root.
fn running_as_root() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self")
        .map(|m| m.uid() == 0)
        .unwrap_or(true)
}

fn copy_binary(dir: &Path, name: &str) -> String {
    let dst = dir.join(name);
    std::fs::copy("/bin/echo", &dst).expect("copy binary");
    std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    dst.to_string_lossy().to_string()
}

#[test]
fn accepts_minimal_config() {
    load(BASE).expect("minimal config should load");
}

#[test]
fn program_path_is_pinned_to_the_canonical_path() {
    let body = with_commands("  - name: x\n    program: /bin/echo\n    args: []\n");
    let cfg = load(&body).expect("config loads");
    let expected = std::fs::canonicalize("/bin/echo").expect("canonicalize");
    assert_eq!(
        cfg.commands[0].program_path(),
        expected.to_string_lossy().as_ref()
    );
}

#[test]
fn relative_program_is_rejected() {
    let body = with_commands("  - name: x\n    program: bin/echo\n    args: []\n");
    let err = load(&body).unwrap_err();
    assert!(err.contains("absolute"), "{err}");
}

#[test]
fn rejects_unknown_top_level_field() {
    let err = load(&format!("{BASE}bogus: 1\n")).unwrap_err();
    assert!(err.contains("bogus"), "{err}");
}

#[test]
fn rejects_unknown_command_field() {
    let body = with_commands("  - name: x\n    program: /bin/echo\n    args: []\n    typo: true\n");
    let err = load(&body).unwrap_err();
    assert!(err.contains("typo"), "{err}");
}

#[test]
fn rejects_undeclared_placeholder() {
    let body = with_commands("  - name: x\n    program: /bin/echo\n    args: [\"${nope}\"]\n");
    let err = load(&body).unwrap_err();
    assert!(err.contains("nope"), "{err}");
}

#[test]
fn rejects_declared_but_unused_param() {
    let body = with_commands(
        "  - name: x\n    program: /bin/echo\n    args: []\n    params:\n      who: {type: string}\n",
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("never used"), "{err}");
}

#[test]
fn rejects_group_field_missing_on_an_entry() {
    let body = format!(
        "{BASE}groups:\n  c:\n    - {{name: a, image: img}}\n    - {{name: b}}\n\
         commands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name.image}}\"]\n    params:\n      name: {{group: c}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("image"), "{err}");
}

#[test]
fn rejects_denied_program_by_basename() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "reboot");
    let body = format!("{BASE}commands:\n  - name: x\n    program: {program}\n    args: []\n");
    let err = load(&body).unwrap_err();
    assert!(err.contains("deny list"), "{err}");
}

#[test]
fn systemctl_must_use_user_scope() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "systemctl");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"restart\", \"a\"]\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("--user"), "{err}");
}

#[test]
fn podman_run_is_rejected() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "podman");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"run\", \"alpine\"]\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("podman"), "{err}");
}

#[test]
fn duplicate_names_are_rejected() {
    let body = with_commands(
        "  - name: x\n    program: /bin/echo\n    args: []\n  - name: x\n    program: /bin/echo\n    args: []\n",
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("duplicate"), "{err}");
}

#[test]
fn cwd_must_stay_inside_allowed_folders() {
    let dir = temp();
    let cwd = dir.path().to_string_lossy().to_string();
    let body = format!(
        "{BASE}allowed_folders: [\"/usr/**\"]\ncommands:\n  - name: x\n    program: /bin/echo\n    args: []\n    cwd: {cwd}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("outside allowed_folders"), "{err}");
}

#[test]
fn raw_window_cannot_collide_with_templates() {
    let body = format!(
        "{BASE}raw:\n  enabled: true\n  window: cmd-raw\ncommands:\n  - name: raw\n    program: /bin/echo\n    args: []\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("collides"), "{err}");
}

#[test]
fn version_must_match() {
    let err = load("version: 2\nserver:\n  name: test\n").unwrap_err();
    assert!(err.contains("version"), "{err}");
}

#[test]
fn wildcard_bind_requires_an_explicit_host_allowlist() {
    let body = "version: 1\nserver:\n  name: test\n  transport: http\n  host: 0.0.0.0\n";
    let err = load(body).unwrap_err();
    assert!(err.contains("allowed_hosts"), "{err}");
}

#[test]
fn non_loopback_requires_token() {
    let body = "version: 1\nserver:\n  name: test\n  transport: http\n  host: 0.0.0.0\n  allowed_hosts: [\"10.0.0.5\"]\n";
    let err = load(body).unwrap_err();
    assert!(err.contains("bearer token"), "{err}");
}

#[test]
fn allowed_origins_must_be_origins() {
    let body = "version: 1\nserver:\n  name: test\n  transport: http\n  allowed_origins: [\"app.example\"]\n";
    let err = load(body).unwrap_err();
    assert!(err.contains("allowed_origins"), "{err}");
}

#[test]
fn unknown_validator_is_rejected() {
    let body = with_commands(
        "  - name: x\n    program: /bin/echo\n    args: [\"${who}\"]\n    params:\n      who: {type: string, validators: [nope]}\n",
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("unknown validator"), "{err}");
}

#[test]
fn tag_increasing_cannot_sit_on_the_group_parameter() {
    let body = format!(
        "{BASE}groups:\n  containers:\n    - {{name: a, tag: 1.0}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\"]\n    params:\n      name: {{group: containers, validators: [tag_increasing]}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("version parameter"), "{err}");
}

#[test]
fn tag_increasing_needs_a_group_sibling() {
    let body = with_commands(
        "  - name: x\n    program: /bin/echo\n    args: [\"${tag}\"]\n    params:\n      tag: {type: string, validators: [tag_increasing]}\n",
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("exactly one group-backed"), "{err}");
}

#[test]
fn min_max_require_integer_type() {
    let body = with_commands(
        "  - name: x\n    program: /bin/echo\n    args: [\"${v}\"]\n    params:\n      v: {type: string, min: 1}\n",
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("min/max"), "{err}");
}

#[test]
fn podman_cannot_hide_a_denied_subcommand_behind_a_flag() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "podman");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"--log-level=warn\", \"run\", \"alpine\"]\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("podman"), "{err}");
}

#[test]
fn podman_subcommand_behind_a_separated_flag_value_is_rejected() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "podman");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"--log-level\", \"warn\", \"run\", \"alpine\"]\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("podman"), "{err}");
}

#[test]
fn podman_subcommand_cannot_come_from_a_placeholder() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "podman");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"${{sub}}\", \"alpine\"]\n    params:\n      sub: {{enum: [run, pull]}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("literal"), "{err}");
}

#[test]
fn podman_placeholder_after_a_global_flag_is_rejected() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "podman");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"--log-level\", \"warn\", \"${{sub}}\"]\n    params:\n      sub: {{enum: [run, pull]}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("global flags"), "{err}");
}

#[test]
fn podman_compose_is_rejected() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "podman");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"compose\", \"up\"]\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("not allowed"), "{err}");
}

#[test]
fn podman_compose_program_is_rejected() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "podman-compose");
    let body =
        format!("{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"up\"]\n");
    let err = load(&body).unwrap_err();
    assert!(err.contains("not allowed"), "{err}");
}

#[test]
fn podman_safe_subcommands_still_load() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let program = copy_binary(dir.path(), "podman");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {program}\n    args: [\"pull\", \"docker.io/acme/a:latest\"]\n"
    );
    load(&body).expect("pull is allowlisted");
}

#[test]
fn a_symlinked_program_cannot_dodge_program_rules() {
    if !running_as_root() {
        eprintln!("skipping: fixtures must be root-owned");
        return;
    }
    let dir = temp();
    let alias = dir.path().join("podctl");
    std::os::unix::fs::symlink("/usr/bin/systemctl", &alias).expect("symlink");
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: {}\n    args: [\"restart\", \"a.service\"]\n",
        alias.display()
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("--user"), "{err}");
}

#[test]
fn command_names_cannot_contain_dots() {
    // tmux reads `.` as a pane separator: `cmd-pull.0` would address pane 0 of
    // `cmd-pull`, so a dotted name could type into another template's window.
    let body = with_commands("  - name: pull.0\n    program: /bin/echo\n    args: []\n");
    let err = load(&body).unwrap_err();
    assert!(err.contains("pane separator"), "{err}");
}

#[test]
fn unknown_parameter_type_is_rejected() {
    let body = with_commands(
        "  - name: x\n    program: /bin/echo\n    args: [\"${v}\"]\n    params:\n      v: {type: float}\n",
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("unknown type"), "{err}");
}

#[test]
fn empty_enum_is_rejected() {
    let body = with_commands(
        "  - name: x\n    program: /bin/echo\n    args: [\"${v}\"]\n    params:\n      v: {enum: []}\n",
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("empty enum"), "{err}");
}

#[test]
fn group_unit_and_tag_reject_control_characters() {
    for field in ["unit", "tag"] {
        let body = format!("{BASE}groups:\n  g:\n    - {{name: a, {field}: \"x\\ny\"}}\n");
        let err = load(&body).unwrap_err();
        assert!(
            err.contains("control characters") && err.contains(field),
            "{field}: {err}"
        );
    }
}

#[test]
fn cwd_rejects_control_characters() {
    let body = with_commands(
        "  - name: x\n    program: /bin/echo\n    args: []\n    cwd: \"/tmp/a\\nb\"\n",
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("cwd") && err.contains("control"), "{err}");
}

#[test]
fn env_passthrough_cannot_override_pinned_variables() {
    for key in ["PATH", "SHELL", "TERM"] {
        let body = format!("{BASE}tmux:\n  env_passthrough: [{key}]\n");
        let err = load(&body).unwrap_err();
        assert!(err.contains(key), "{key}: {err}");
    }
}

#[test]
fn tmux_path_must_be_executable() {
    let dir = temp();
    let path = dir.path().join("not-executable");
    std::fs::write(&path, "#!/bin/sh\n").expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let body = format!("{BASE}tmux:\n  path: {}\n", path.display());
    let err = load(&body).unwrap_err();
    assert!(err.contains("not executable"), "{err}");
}

#[test]
fn the_same_entry_name_cannot_appear_in_two_groups() {
    let body = format!(
        "{BASE}groups:\n  a:\n    - {{name: app, tag: 1.0}}\n  b:\n    - {{name: app, tag: 2.0}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("appears in groups"), "{err}");
}

#[test]
fn group_and_groups_cannot_be_combined() {
    let body = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\"]\n    params:\n      name: {{group: g, groups: [g]}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("both group and groups"), "{err}");
}

#[test]
fn groups_must_exist_and_be_non_empty() {
    for (groups, expected) in [
        ("[]", "empty groups list"),
        ("[missing]", "unknown group 'missing'"),
        ("[g, g]", "lists the same group twice"),
    ] {
        let body = format!(
            "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\"]\n    params:\n      name: {{groups: {groups}}}\n"
        );
        let err = load(&body).unwrap_err();
        assert!(err.contains(expected), "{groups}: {err}");
    }
}

#[test]
fn a_group_parameter_cannot_have_a_default() {
    let body = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\"]\n    params:\n      name: {{groups: [g], default: a}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("cannot have a default"), "{err}");
}

#[test]
fn a_default_may_only_reference_the_group_parameter() {
    let unknown = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\", \"${{tag}}\"]\n    params:\n      name: {{group: g}}\n      tag: {{type: string, default: \"${{nope.tag}}\"}}\n"
    );
    let err = load(&unknown).unwrap_err();
    assert!(err.contains("unknown parameter"), "{err}");

    let non_group = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\", \"${{tag}}\", \"${{other}}\"]\n    params:\n      name: {{group: g}}\n      tag: {{type: string, default: \"${{other}}\"}}\n      other: {{type: string}}\n"
    );
    let err = load(&non_group).unwrap_err();
    assert!(err.contains("only reference the group-backed"), "{err}");
}

#[test]
fn a_default_cannot_reference_itself() {
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{p}}\"]\n    params:\n      p: {{type: string, default: \"${{p}}\"}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("references itself"), "{err}");
}

#[test]
fn a_default_with_control_characters_is_rejected() {
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{p}}\"]\n    params:\n      p: {{type: string, default: \"a\\tb\"}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("control characters in its default"), "{err}");
}

#[test]
fn a_default_referencing_a_missing_field_is_rejected() {
    let body = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, image: docker.io/a, tag: '1.0'}}\n    - {{name: b, image: docker.io/b}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\", \"${{tag}}\"]\n    params:\n      name: {{group: g}}\n      tag: {{type: string, default: \"${{name.tag}}\"}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("has no field 'tag'"), "{err}");
}

#[test]
fn a_literal_default_must_match_the_parameter_rules() {
    for (param, expected) in [
        ("{enum: [a, b], default: c}", "not one of"),
        ("{type: integer, min: 1, default: 0}", "must be >="),
        ("{type: string, max_len: 2, default: abc}", "longer than"),
        (
            "{type: string, match: '\\A[a-z]+\\z', default: ABC}",
            "does not match",
        ),
    ] {
        let body = format!(
            "{BASE}commands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{p}}\"]\n    params:\n      p: {param}\n"
        );
        let err = load(&body).unwrap_err();
        assert!(err.contains(expected), "{param}: {err}");
        assert!(err.contains("default for 'p'"), "{param}: {err}");
    }
}

#[test]
fn a_literal_default_is_normalized_before_the_checks() {
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{p}}\"]\n    params:\n      p: {{enum: [start, stop], normalize: [lowercase], default: START}}\n"
    );
    load(&body).expect("the default is lowercased before the enum check");
}

#[test]
fn a_default_does_not_make_its_parameter_unused() {
    let body = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{tag}}\"]\n    params:\n      name: {{group: g}}\n      tag: {{type: string, default: \"${{name.tag}}\"}}\n"
    );
    let cfg = load(&body).expect("a parameter referenced from a default counts as used");
    assert_eq!(cfg.commands.len(), 1);
}

#[test]
fn only_one_parameter_may_be_group_backed() {
    let body = format!(
        "{BASE}groups:\n  g1:\n    - {{name: a, tag: '1.0'}}\n  g2:\n    - {{name: b, tag: '2.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{one}}\", \"${{two}}\"]\n    params:\n      one: {{group: g1}}\n      two: {{group: g2}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("at most one"), "{err}");
}

#[test]
fn an_empty_groups_list_is_reported_before_the_group_count() {
    let body = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\", \"${{tag}}\"]\n    params:\n      name: {{groups: []}}\n      tag: {{group: g}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("empty groups list"), "{err}");
}

#[test]
fn tag_increasing_cannot_sit_on_a_groups_backed_parameter() {
    let body = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\"]\n    params:\n      name: {{groups: [g], validators: [tag_increasing]}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("applies to the version parameter"), "{err}");
}

#[test]
fn a_default_referencing_a_missing_field_in_the_second_group_is_rejected() {
    let body = format!(
        "{BASE}groups:\n  g1:\n    - {{name: a, image: docker.io/a, tag: '1.0'}}\n  g2:\n    - {{name: b, image: docker.io/b}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\", \"${{tag}}\"]\n    params:\n      name: {{groups: [g1, g2]}}\n      tag: {{type: string, default: \"${{name.tag}}\"}}\n"
    );
    let err = load(&body).unwrap_err();
    assert!(err.contains("entry 'b' of group 'g2'"), "{err}");
    assert!(err.contains("has no field 'tag'"), "{err}");
}

#[test]
fn a_single_group_list_and_a_mixed_default_load() {
    let body = format!(
        "{BASE}groups:\n  g:\n    - {{name: a, tag: '1.0'}}\ncommands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{name}}\", \"${{tag}}\"]\n    params:\n      name: {{groups: [g]}}\n      tag: {{type: string, default: \"v${{name.tag}}\"}}\n"
    );
    let cfg = load(&body).expect("a one-group list and a mixed default are valid");
    assert_eq!(cfg.commands.len(), 1);
}

#[test]
fn a_parameter_without_a_source_is_rejected() {
    for param in ["{}", "{groups: null}"] {
        let body = format!(
            "{BASE}commands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{p}}\"]\n    params:\n      p: {param}\n"
        );
        let err = load(&body).unwrap_err();
        assert!(
            err.contains("group / groups / enum / type"),
            "{param}: {err}"
        );
    }
}

#[test]
fn declaration_errors_are_reported_before_the_default() {
    for (param, expected) in [
        (
            "{type: string, match: '(', default: x}",
            "invalid match pattern",
        ),
        ("{type: integer, min: 10, max: 5, default: 7}", "min > max"),
        (
            "{type: string, normalize: [bogus], default: x}",
            "unknown normalize step",
        ),
    ] {
        let body = format!(
            "{BASE}commands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{p}}\"]\n    params:\n      p: {param}\n"
        );
        let err = load(&body).unwrap_err();
        assert!(err.contains(expected), "{param}: {err}");
        assert!(!err.contains("default for"), "{param}: {err}");
    }
}

#[test]
fn a_default_error_names_the_parameter_once() {
    let body = format!(
        "{BASE}commands:\n  - name: x\n    program: /bin/echo\n    args: [\"${{p}}\"]\n    params:\n      p: {{type: integer, min: 1, default: 0}}\n"
    );
    let err = load(&body).unwrap_err();
    assert_eq!(err.matches("'p'").count(), 1, "{err}");
}
