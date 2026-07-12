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
        assert args[5] == "-n"
        assert args[6] == "build"
        assert args[7] == "-c"
        assert args[8] == str(allowed_tmp_path)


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


def test_run_tmux_create_with_window(allowed_tmp_path):
    with patch("src.tools.tmux.subprocess.run") as mock_run:
        mock_run.return_value = MagicMock(stdout="", stderr="", returncode=0)
        output, rc = run_tmux("create", name="build", path=str(allowed_tmp_path), window="worker")
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args[0].endswith("tmux")
        assert args[1] == "new-session"
        assert args[3] == "-s"
        assert args[4] == "mcp-build"
        assert args[5] == "-n"
        assert args[6] == "worker"
        assert args[7] == "-c"
        assert args[8] == str(allowed_tmp_path)


def test_run_tmux_create_window(allowed_tmp_path):
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="", stderr="", returncode=0)
        output, rc = run_tmux("create_window", name="build", window="worker", path=str(allowed_tmp_path))
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args[0].endswith("tmux")
        assert args[1] == "new-window"
        assert args[2] == "-t"
        assert args[3] == "mcp-build"
        assert args[4] == "-n"
        assert args[5] == "worker"
        assert args[6] == "-c"
        assert args[7] == str(allowed_tmp_path)


def test_run_tmux_create_window_path_blocked():
    with pytest.raises(CommandExecutionError, match="Path not allowed"):
        run_tmux("create_window", name="build", window="worker", path="/etc/passwd")


def test_run_tmux_create_window_missing_params(allowed_tmp_path):
    with pytest.raises(CommandExecutionError, match="tmux create_window requires 'name', 'window', and 'path'"):
        run_tmux("create_window", name="build", window="worker")
    with pytest.raises(CommandExecutionError, match="tmux create_window requires 'name', 'window', and 'path'"):
        run_tmux("create_window", name="build", path=str(allowed_tmp_path))


def test_run_tmux_kill_window():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="", stderr="", returncode=0)
        output, rc = run_tmux("kill_window", name="build", window="worker")
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args[0].endswith("tmux")
        assert args[1] == "kill-window"
        assert args[2] == "-t"
        assert args[3] == "mcp-build:worker"


def test_run_tmux_kill_window_missing_params():
    with pytest.raises(CommandExecutionError, match="tmux kill_window requires 'name' and 'window'"):
        run_tmux("kill_window", name="build")
    with pytest.raises(CommandExecutionError, match="tmux kill_window requires 'name' and 'window'"):
        run_tmux("kill_window", window="worker")


def test_run_tmux_list_window():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(
            stdout="0: main (1 panes)\n1: worker (1 panes)\n",
            stderr="",
            returncode=0,
        )
        output, rc = run_tmux("list_window", name="build")
        assert rc == 0
        assert "main" in output
        assert "worker" in output


def test_run_tmux_list_window_missing_name():
    with pytest.raises(CommandExecutionError, match="tmux list_window requires 'name'"):
        run_tmux("list_window")


def test_run_tmux_capture():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="line1\nline2\n", stderr="", returncode=0)
        output, rc = run_tmux("capture", name="build")
        assert rc == 0
        assert "line1" in output
        assert "line2" in output
        args = mock_run.call_args[0][0]
        assert args[0].endswith("tmux")
        assert args[1] == "capture-pane"
        assert args[2] == "-t"
        assert args[3] == "mcp-build"
        assert args[4] == "-p"
        assert args[5] == "-S"
        assert args[6] == "-200"


def test_run_tmux_capture_with_window():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="output\n", stderr="", returncode=0)
        output, rc = run_tmux("capture", name="build", window="worker")
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args[3] == "mcp-build:worker"


def test_run_tmux_capture_with_lines():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="output\n", stderr="", returncode=0)
        output, rc = run_tmux("capture", name="build", lines=50)
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args[6] == "-50"


def test_run_tmux_capture_lines_capped_at_200():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="output\n", stderr="", returncode=0)
        output, rc = run_tmux("capture", name="build", lines=500)
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args[6] == "-200"


def test_run_tmux_capture_lines_rejects_less_than_1():
    with pytest.raises(CommandExecutionError, match="tmux capture lines must be >= 1"):
        run_tmux("capture", name="build", lines=0)
    with pytest.raises(CommandExecutionError, match="tmux capture lines must be >= 1"):
        run_tmux("capture", name="build", lines=-5)


def test_run_tmux_capture_missing_name():
    with pytest.raises(CommandExecutionError, match="tmux capture requires 'name'"):
        run_tmux("capture")


def test_format_tmux_output_capture():
    from src.tools.tmux import format_tmux_output
    out = format_tmux_output("capture", "output content", 0, "build", "worker")
    assert "## tmux capture mcp-build:worker" in out
    assert "[✓ Success]" in out
    assert "output content" in out


def test_run_tmux_send_with_window():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True), \
         patch("src.tools.tmux.time.sleep"):
        mock_run.return_value = MagicMock(stdout="build output\n", stderr="", returncode=0)
        output, rc = run_tmux("send", name="build", command="make_build", window="worker")
        assert rc == 0
        assert "build output" in output
        calls = [c[0][0] for c in mock_run.call_args_list]
        send_call = calls[0]
        assert send_call[3] == "mcp-build:worker"
        assert send_call[4] == "make build"
        capture_call = calls[1]
        assert capture_call[3] == "mcp-build:worker"


def test_run_tmux_ctrl_c_with_window():
    with patch("src.tools.tmux.subprocess.run") as mock_run, \
         patch("src.tools.tmux._session_exists", return_value=True):
        mock_run.return_value = MagicMock(stdout="", stderr="", returncode=0)
        output, rc = run_tmux("ctrl_c", name="build", window="worker")
        assert rc == 0
        args = mock_run.call_args[0][0]
        assert args == ["/usr/bin/tmux", "send-keys", "-t", "mcp-build:worker", "C-c"]


def test_format_tmux_output_create_window():
    from src.tools.tmux import format_tmux_output
    out = format_tmux_output("create_window", "window created", 0, "build", "worker")
    assert "## tmux create_window mcp-build:worker" in out
    assert "[✓ Success]" in out
    assert "window created" in out


def test_format_tmux_output_list_window():
    from src.tools.tmux import format_tmux_output
    out = format_tmux_output("list_window", "0: main\n1: worker\n", 0, "build")
    assert "## tmux list-windows mcp-build" in out
    assert "[✓ Success]" in out
    assert "0: main" in out


def test_format_tmux_output_kill_window():
    from src.tools.tmux import format_tmux_output
    out = format_tmux_output("kill_window", "window killed", 0, "build", "worker")
    assert "## tmux kill_window mcp-build:worker" in out
    assert "[✓ Success]" in out
    assert "window killed" in out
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
