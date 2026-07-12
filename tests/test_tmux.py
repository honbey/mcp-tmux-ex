import subprocess
import time
import uuid
from unittest.mock import MagicMock, patch

import pytest

from src.tools.tmux import (
    _session_name,
    run_tmux,
    tmux_command,
)
from src._base import CommandExecutionError


def test_session_name_adds_prefix():
    assert _session_name("build") == "mcp-build"


def test_session_name_invalid_chars():
    with pytest.raises(CommandExecutionError, match="Invalid session name"):
        _session_name("bad;name")


def test_session_name_starts_with_dash():
    with pytest.raises(CommandExecutionError, match="Invalid session name"):
        _session_name("-invalid")


def test_run_tmux_create(allowed_tmp_path):
    with patch("src.tools.tmux.subprocess.run") as mock_run:
        mock_run.return_value = MagicMock(stdout="", stderr="", returncode=0)
        output, rc = run_tmux("create", name="build", path=str(allowed_tmp_path))
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args[0].endswith("tmux")
        assert args[1] == "new-session"
        assert args[3] == "-s"
        assert args[4] == "mcp-build"
        assert args[5] == "-c"
        assert args[6] == str(allowed_tmp_path)


def test_run_tmux_create_path_blocked():
    with pytest.raises(CommandExecutionError, match="Path not allowed"):
        run_tmux("create", name="build", path="/etc/passwd")


def test_run_tmux_create_missing_params():
    with pytest.raises(CommandExecutionError, match="tmux create requires 'name' and 'path'"):
        run_tmux("create", name="build")
    with pytest.raises(CommandExecutionError, match="tmux create requires 'name' and 'path'"):
        run_tmux("create", path="/workspace/project")


def test_run_tmux_send():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True), \
         patch("src.tools.tmux.time.sleep"):
        mock_run.return_value = MagicMock(stdout="build output\n", stderr="", returncode=0)
        output, rc = run_tmux("send", name="build", command="make_build")
        assert rc == 0
        assert "build output" in output
        calls = [c[0][0] for c in mock_run.call_args_list]
        send_call = calls[0]
        assert send_call[3] == "mcp-build"
        assert send_call[4] == "make build"


def test_run_tmux_send_not_found():
    with patch("src.tools.tmux._session_exists", return_value=True):
        with pytest.raises(CommandExecutionError, match="Tmux command not allowed"):
            run_tmux("send", name="build", command="unknown_command")


def test_run_tmux_send_session_not_found():
    with patch("src.tools.tmux._session_exists", return_value=False):
        with pytest.raises(CommandExecutionError, match="Tmux session not found"):
            run_tmux("send", name="build", command="make_build")


def test_run_tmux_send_missing_params():
    with pytest.raises(CommandExecutionError, match="tmux send requires 'name' and 'command'"):
        run_tmux("send", name="build")
    with pytest.raises(CommandExecutionError, match="tmux send requires 'name' and 'command'"):
        run_tmux("send", command="make_build")


def test_run_tmux_ctrl_c():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="", stderr="", returncode=0)
        output, rc = run_tmux("ctrl_c", name="build")
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args == ["/usr/bin/tmux", "send-keys", "-t", "mcp-build", "C-c"]


def test_run_tmux_ctrl_c_missing_name():
    with pytest.raises(CommandExecutionError, match="tmux ctrl_c requires 'name'"):
        run_tmux("ctrl_c")


def test_run_tmux_kill():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="", stderr="", returncode=0)
        output, rc = run_tmux("kill", name="build")
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args[0].endswith("tmux")
        assert args[1] == "kill-session"
        assert args[2] == "-t"
        assert args[3] == "mcp-build"


def test_run_tmux_kill_missing_name():
    with pytest.raises(CommandExecutionError, match="tmux kill requires 'name'"):
        run_tmux("kill")


def test_run_tmux_list():
    with patch("src.tools.tmux.subprocess.run") as mock_run:
        mock_run.return_value = MagicMock(
            stdout="mcp-build: 1 windows\nmcp-test: 1 windows\n",
            stderr="",
            returncode=0,
        )
        output, rc = run_tmux("list")
        assert rc == 0
        assert "build: 1 windows" in output
        assert "test: 1 windows" in output
        assert "mcp-" not in output


def test_run_tmux_list_filters_non_mcp():
    with patch("src.tools.tmux.subprocess.run") as mock_run:
        mock_run.return_value = MagicMock(
            stdout="mcp-build: 1 windows\nmy-session: 1 windows\n",
            stderr="",
            returncode=0,
        )
        output, rc = run_tmux("list")
        assert rc == 0
        assert "build: 1 windows" in output
        assert "my-session" not in output
        assert "mcp-" not in output


def test_run_tmux_invalid_subcommand():
    with pytest.raises(CommandExecutionError, match="Tmux subcommand not allowed"):
        run_tmux("invalid")


def test_format_tmux_output_create():
    from src.tools.tmux import format_tmux_output
    out = format_tmux_output("create", "session created", 0, "build")
    assert "## tmux create mcp-build" in out
    assert "[✓ Success]" in out
    assert "session created" in out


def test_format_tmux_output_list():
    from src.tools.tmux import format_tmux_output
    out = format_tmux_output("list", "build: 1 windows\n", 0)
    assert "## tmux list-sessions" in out
    assert "[✓ Success]" in out
    assert "build: 1 windows" in out


@pytest.fixture
def tmux_session(allowed_tmp_path):
    name = "itest-" + uuid.uuid4().hex[:6]
    run_tmux("create", name=name, path=str(allowed_tmp_path))
    yield name
    run_tmux("kill", name=name)


@pytest.mark.integration
def test_tmux_create_real(allowed_tmp_path):
    output, rc = run_tmux("create", name="itest", path=str(allowed_tmp_path))
    assert rc == 0
    sessions = subprocess.run(
        ["tmux", "list-sessions"], capture_output=True, text=True
    ).stdout
    assert "mcp-itest" in sessions
    run_tmux("kill", name="itest")


@pytest.mark.integration
def test_tmux_send_real(tmux_session):
    output, rc = run_tmux("send", name=tmux_session, command="echo_test")
    assert rc == 0
    assert "hello" in output


@pytest.mark.integration
def test_tmux_list_real(tmux_session):
    output, rc = run_tmux("list")
    assert rc == 0
    assert tmux_session in output
    assert "mcp-" not in output


@pytest.mark.integration
def test_tmux_ctrl_c_real(tmux_session):
    run_tmux("send", name=tmux_session, command="sleep_10")
    time.sleep(0.3)
    output, rc = run_tmux("ctrl_c", name=tmux_session)
    assert rc == 0


@pytest.mark.integration
def test_tmux_kill_real(tmux_session):
    output, rc = run_tmux("kill", name=tmux_session)
    assert rc == 0
    sessions = subprocess.run(
        ["tmux", "list-sessions"], capture_output=True, text=True
    ).stdout
    assert f"mcp-{tmux_session}" not in sessions
