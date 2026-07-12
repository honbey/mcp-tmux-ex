import os
import sys
from unittest.mock import MagicMock, patch

import pytest

from src.config_audit import AuditFinding, audit_config, print_findings


def _make_tool_cfg(**kwargs):
    defaults = {
        "path": "/usr/bin/ls",
        "description": "List directory contents",
        "default_args": [],
        "allowed_subcommands": None,
        "allowed_commands": None,
        "allowed_branches": None,
    }
    defaults.update(kwargs)
    return defaults


def _make_folder_cfg(name="project", folder="/workspace/project/**"):
    return MagicMock(name=name, folder=folder)


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_clean(mock_config):
    mock_config.tools = {
        "ls": MagicMock(**_make_tool_cfg(path="/usr/bin/ls")),
    }
    mock_config.allowed_folders = [_make_folder_cfg()]
    mock_config.tools["tmux"] = MagicMock(**_make_tool_cfg(
        path="/usr/bin/tmux",
        allowed_commands=[MagicMock(name="echo_test", command="echo hello")],
    ))

    with patch("os.stat") as mock_stat, \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=True):
        mock_stat.return_value.st_mode = 0o600
        findings = audit_config()

    assert findings == []


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_errors(mock_config):
    mock_config.tools = {
        "ls": MagicMock(**_make_tool_cfg(path="/nonexistent/ls")),
        "git": MagicMock(**_make_tool_cfg(path="/usr/bin/git")),
    }
    mock_config.allowed_folders = []
    mock_config.tools["tmux"] = MagicMock(**_make_tool_cfg(
        path="/usr/bin/tmux",
        allowed_commands=[],
    ))

    with patch("os.stat") as mock_stat, \
         patch("os.path.isfile", side_effect=lambda p: p == "/usr/bin/git"), \
         patch("os.access", side_effect=lambda p, mode: p == "/usr/bin/git"), \
         patch("os.path.isdir", return_value=True):
        mock_stat.return_value.st_mode = 0o666
        findings = audit_config()

    errors = [f for f in findings if f.level == "error"]
    warnings = [f for f in findings if f.level == "warning"]
    assert len(errors) == 1
    assert any("world-writable" in f.message for f in errors)
    assert any("not found" in f.message for f in warnings)


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_warnings(mock_config):
    mock_config.tools = {
        "tmux": MagicMock(**_make_tool_cfg(
            path="/usr/bin/tmux",
            allowed_commands=[],
            allowed_subcommands=[],
        )),
        "ls": MagicMock(**_make_tool_cfg(path="/usr/bin/ls")),
    }
    mock_config.allowed_folders = [_make_folder_cfg(folder="/nonexistent/**")]

    with patch("os.stat") as mock_stat, \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=False):
        mock_stat.return_value.st_mode = 0o600
        findings = audit_config()

    warnings = [f for f in findings if f.level == "warning"]
    assert len(warnings) >= 2
    assert any("allowed_folder" in f.message for f in warnings)
    assert any("allowed_commands" in f.message for f in warnings)


def test_print_findings(capsys):
    findings = [
        AuditFinding(level="error", message="err", suggestion="fix err"),
        AuditFinding(level="warning", message="warn", suggestion="fix warn"),
    ]
    print_findings(findings)
    captured = capsys.readouterr()
    assert "[ERROR] err" in captured.out
    assert "Suggestion: fix err" in captured.out
    assert "[WARNING] warn" in captured.out
    assert "Suggestion: fix warn" in captured.out


@patch("src.server.audit_config")
@patch("src.server.print_findings")
@patch("src.server.mcp")
def test_run_prompts_on_findings(mock_mcp, mock_print, mock_audit):
    from src.server import run

    mock_audit.return_value = [AuditFinding(level="error", message="err")]
    with patch("sys.stdin.isatty", return_value=True), \
         patch("builtins.input", return_value="yes"):
        run()
    mock_mcp.run.assert_called_once()


@patch("src.server.audit_config")
@patch("src.server.print_findings")
@patch("src.server.mcp")
def test_run_aborts_on_no(mock_mcp, mock_print, mock_audit):
    from src.server import run

    mock_audit.return_value = [AuditFinding(level="error", message="err")]
    with patch("sys.stdin.isatty", return_value=True), \
         patch("builtins.input", return_value="no"):
        run()
    mock_mcp.run.assert_not_called()


@patch("src.server.audit_config")
@patch("src.server.print_findings")
@patch("src.server.mcp")
def test_run_skips_prompt_non_interactive(mock_mcp, mock_print, mock_audit):
    from src.server import run

    mock_audit.return_value = [AuditFinding(level="error", message="err")]
    with patch("sys.stdin.isatty", return_value=False):
        run()
    mock_mcp.run.assert_called_once()


@patch("src.server.audit_config")
@patch("src.server.print_findings")
@patch("src.server.mcp")
def test_run_skips_prompt_no_findings(mock_mcp, mock_print, mock_audit):
    from src.server import run

    mock_audit.return_value = []
    with patch("sys.stdin.isatty", return_value=True), \
         patch("builtins.input") as mock_input:
        run()
    mock_mcp.run.assert_called_once()
    mock_input.assert_not_called()


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_file_owner_root(mock_config):
    mock_config.tools = {}
    mock_config.allowed_folders = []

    class FakeStat:
        st_mode = 0o600
        st_uid = 1000

    mock_pwd = MagicMock()
    mock_pwd.getpwuid.return_value = MagicMock(pw_name="root")

    with patch("os.stat", return_value=FakeStat()), \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=True), \
         patch.dict("sys.modules", {"pwd": mock_pwd}):
        findings = audit_config()

    assert any("owned by root" in f.message for f in findings)
    assert any(f.level == "info" for f in findings)


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_tool_path_relative(mock_config):
    mock_config.tools = {
        "ls": MagicMock(**_make_tool_cfg(path="bin/ls")),
    }
    mock_config.allowed_folders = []

    with patch("os.stat") as mock_stat, \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=True):
        mock_stat.return_value.st_mode = 0o600
        findings = audit_config()

    assert any("path is not absolute" in f.message for f in findings)


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_wildcard_sensitive(mock_config):
    mock_config.tools = {}
    mock_config.allowed_folders = [_make_folder_cfg(folder="/etc/**")]

    with patch("os.stat") as mock_stat, \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=True):
        mock_stat.return_value.st_mode = 0o600
        findings = audit_config()

    assert any("sensitive path" in f.message for f in findings)
    assert any(f.level == "error" for f in findings)


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_tmux_dangerous_command(mock_config):
    mock_config.tools = {
        "tmux": MagicMock(**_make_tool_cfg(
            path="/usr/bin/tmux",
            allowed_commands=[
                MagicMock(name="danger", command="rm -rf /"),
                MagicMock(name="safe", command="echo hello"),
            ],
        )),
    }
    mock_config.allowed_folders = []

    with patch("os.stat") as mock_stat, \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=True):
        mock_stat.return_value.st_mode = 0o600
        findings = audit_config()

    assert any("dangerous pattern" in f.message for f in findings)
    assert any(f.level == "warning" for f in findings)


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_folder_permissions_world_writable(mock_config):
    mock_config.tools = {}
    mock_config.allowed_folders = [_make_folder_cfg(folder="/workspace/project/**")]

    class FakeStat:
        st_mode = 0o777
        st_uid = 1000

    with patch("os.stat", return_value=FakeStat()), \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=True):
        findings = audit_config()

    assert any("world-writable" in f.message for f in findings)
    assert any(f.level == "warning" for f in findings)


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_folder_permissions_group_writable_non_root(mock_config):
    mock_config.tools = {}
    mock_config.allowed_folders = [_make_folder_cfg(folder="/workspace/project/**")]

    class FakeStat:
        st_mode = 0o770
        st_uid = 1000

    with patch("os.stat", return_value=FakeStat()), \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=True), \
         patch("os.getuid", return_value=1000):
        findings = audit_config()

    assert any("group-writable" in f.message for f in findings)
    assert any(f.level == "info" for f in findings)


@patch("src.config_audit._config_path", "/tmp/config.yaml")
@patch("src.config_audit.config")
def test_audit_config_folder_permissions_group_writable_root(mock_config):
    mock_config.tools = {}
    mock_config.allowed_folders = [_make_folder_cfg(folder="/workspace/project/**")]

    class FakeStat:
        st_mode = 0o770
        st_uid = 1000

    with patch("os.stat", return_value=FakeStat()), \
         patch("os.path.isfile", return_value=True), \
         patch("os.access", return_value=True), \
         patch("os.path.isdir", return_value=True), \
         patch("os.getuid", return_value=0):
        findings = audit_config()

    assert not any("group-writable" in f.message for f in findings)
