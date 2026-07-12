import re
import subprocess
import time
from typing import Literal

from fastmcp import FastMCP

from .._base import _is_safe_identifier, _SESSION_RE, _truncate_output, _validate_path, CommandExecutionError
from ..config import config

mcp = FastMCP(config.server.name)


def _session_name(name: str) -> str:
    if not _is_safe_identifier(name, _SESSION_RE):
        raise CommandExecutionError(f"Invalid session name: {name}")
    return f"mcp-{name}"


def _session_exists(session: str) -> bool:
    try:
        result = subprocess.run(
            ["tmux", "list-sessions"],
            capture_output=True,
            text=True,
            timeout=5,
        )
        return session in result.stdout
    except Exception:
        return False


def _do_create(name: str, path: str, window: str = "") -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    session = _session_name(name)
    real = _validate_path(path)
    window_name = window if window else name
    cmd = [
        tmux_config.path,
        "new-session",
        "-d",
        "-s",
        session,
        "-n",
        window_name,
        "-c",
        real,
    ]
    try:
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux create-session timed out after 10s"
        ) from exc
    return (result.stdout + result.stderr, result.returncode)


def _do_send(name: str, command: str, window: str = "") -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    session = _session_name(name)
    if not _session_exists(session):
        raise CommandExecutionError(f"Tmux session not found: {name}")

    allowed = config.get_tool_allowed_commands("tmux")
    real_cmd = None
    if allowed:
        for entry in allowed:
            if entry.name == command:
                real_cmd = entry.command
                break
    if real_cmd is None:
        raise CommandExecutionError(f"Tmux command not allowed: {command}")

    target = f"{session}:{window}" if window else session
    send_cmd = [tmux_config.path, "send-keys", "-t", target, real_cmd, "C-m"]
    try:
        subprocess.run(send_cmd, capture_output=True, text=True, timeout=10)
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux send-keys timed out after 10s"
        ) from exc

    time.sleep(0.5)

    try:
        result = subprocess.run(
            [tmux_config.path, "capture-pane", "-t", target, "-p", "-S", "-200"],
            capture_output=True,
            text=True,
            timeout=10,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux capture-pane timed out after 10s"
        ) from exc

    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr

    return (_truncate_output(output), result.returncode)


def _do_interrupt(name: str, window: str = "") -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    session = _session_name(name)
    if not _session_exists(session):
        raise CommandExecutionError(f"Tmux session not found: {name}")

    target = f"{session}:{window}" if window else session
    try:
        result = subprocess.run(
            [tmux_config.path, "send-keys", "-t", target, "C-c"],
            capture_output=True,
            text=True,
            timeout=10,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux send-keys timed out after 10s"
        ) from exc
    return (result.stdout + result.stderr, result.returncode)


def _do_kill(name: str) -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    session = _session_name(name)
    if not _session_exists(session):
        return ("", 0)
    try:
        result = subprocess.run(
            [tmux_config.path, "kill-session", "-t", session],
            capture_output=True,
            text=True,
            timeout=10,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux kill-session timed out after 10s"
        ) from exc
    return (result.stdout + result.stderr, result.returncode)


def _do_create_window(name: str, window: str, path: str) -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    session = _session_name(name)
    real = _validate_path(path)
    if not _is_safe_identifier(window, _SESSION_RE):
        raise CommandExecutionError(f"Invalid window name: {window}")
    cmd = [
        tmux_config.path,
        "new-window",
        "-t",
        session,
        "-n",
        window,
        "-c",
        real,
    ]
    try:
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux create-window timed out after 10s"
        ) from exc
    return (result.stdout + result.stderr, result.returncode)


def _do_kill_window(name: str, window: str) -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    session = _session_name(name)
    if not _session_exists(session):
        return ("", 0)
    if not _is_safe_identifier(window, _SESSION_RE):
        raise CommandExecutionError(f"Invalid window name: {window}")
    cmd = [
        tmux_config.path,
        "kill-window",
        "-t",
        f"{session}:{window}",
    ]
    try:
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux kill-window timed out after 10s"
        ) from exc
    return (result.stdout + result.stderr, result.returncode)


def _do_list_windows(name: str) -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    session = _session_name(name)
    if not _session_exists(session):
        raise CommandExecutionError(f"Tmux session not found: {name}")
    try:
        result = subprocess.run(
            [tmux_config.path, "list-windows", "-t", session],
            capture_output=True,
            text=True,
            timeout=10,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux list-windows timed out after 10s"
        ) from exc
    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr
    lines = output.strip().split("\n")
    cleaned = []
    for line in lines:
        line = line.strip()
        if not line:
            continue
        parts = line.split(":", 1)
        if len(parts) == 2:
            window_name = parts[1].strip().split(" ")[0]
            cleaned.append(window_name)
    return ("\n".join(cleaned), result.returncode)


def _do_capture(name: str, window: str = "", lines: int = 200) -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    session = _session_name(name)
    if not _session_exists(session):
        raise CommandExecutionError(f"Tmux session not found: {name}")
    target = f"{session}:{window}" if window else session
    limit = max(1, min(lines, 200))
    cmd = [
        tmux_config.path,
        "capture-pane",
        "-t", target,
        "-p",
        "-S", f"-{limit}",
    ]
    try:
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=10)
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux capture-pane timed out after 10s"
        ) from exc
    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr
    return (_truncate_output(output), result.returncode)


def _do_list() -> tuple[str, int]:
    tmux_config = config.get_command_config("tmux")
    if tmux_config is None:
        raise CommandExecutionError("Command 'tmux' is not configured")
    try:
        result = subprocess.run(
            [tmux_config.path, "list-sessions"],
            capture_output=True,
            text=True,
            timeout=10,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            "tmux list-sessions timed out after 10s"
        ) from exc
    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr
    lines = output.strip().split("\n")
    cleaned = [
        line[len("mcp-"):]
        for line in lines
        if line and line.startswith("mcp-")
    ]
    return ("\n".join(cleaned), result.returncode)


def run_tmux(
    subcommand: str,
    name: str = "",
    path: str = "",
    command: str = "",
    window: str = "",
    lines: int = 200,
) -> tuple[str, int]:
    if subcommand == "create":
        if not name or not path:
            raise CommandExecutionError("tmux create requires 'name' and 'path'")
        return _do_create(name, path, window)
    elif subcommand == "send":
        if not name or not command:
            raise CommandExecutionError("tmux send requires 'name' and 'command'")
        return _do_send(name, command, window)
    elif subcommand == "ctrl_c":
        if not name:
            raise CommandExecutionError("tmux ctrl_c requires 'name'")
        return _do_interrupt(name, window)
    elif subcommand == "create_window":
        if not name or not window or not path:
            raise CommandExecutionError("tmux create_window requires 'name', 'window', and 'path'")
        return _do_create_window(name, window, path)
    elif subcommand == "kill_window":
        if not name or not window:
            raise CommandExecutionError("tmux kill_window requires 'name' and 'window'")
        return _do_kill_window(name, window)
    elif subcommand == "list_window":
        if not name:
            raise CommandExecutionError("tmux list_window requires 'name'")
        return _do_list_windows(name)
    elif subcommand == "capture":
        if not name:
            raise CommandExecutionError("tmux capture requires 'name'")
        if lines < 1:
            raise CommandExecutionError("tmux capture lines must be >= 1")
        return _do_capture(name, window, lines)
    elif subcommand == "kill":
        if not name:
            raise CommandExecutionError("tmux kill requires 'name'")
        return _do_kill(name)
    elif subcommand == "list":
        return _do_list()
    else:
        raise CommandExecutionError(f"Tmux subcommand not allowed: {subcommand}")


def format_tmux_output(
    subcommand: str, output: str, returncode: int, name: str = "", window: str = ""
) -> str:
    display_name = f"mcp-{name}" if name else ""
    if subcommand == "list":
        result = "## tmux list-sessions\n\n"
        if returncode == 0:
            result += "- Execution status: [✓ Success]\n"
        else:
            result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
        result += "```\n"
        result += output
        result += "\n```\n"
        return result

    if subcommand == "list_window":
        result = f"## tmux list-windows {display_name}\n\n"
        if returncode == 0:
            result += "- Execution status: [✓ Success]\n"
        else:
            result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
        result += "```\n"
        result += output
        result += "\n```\n"
        return result

    target = f"{display_name}:{window}" if window else display_name

    if subcommand == "capture":
        result = f"## tmux capture {target}\n\n"
        if returncode == 0:
            result += "- Execution status: [✓ Success]\n"
        else:
            result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
        result += "```\n"
        result += output
        result += "\n```\n"
        return result

    result = f"## tmux {subcommand} {target}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
    result += "```\n"
    result += output
    result += "\n```\n"
    return result


@mcp.tool
def tmux_command(
    subcommand: Literal[
        "create", "send", "ctrl_c", "kill", "list",
        "create_window", "kill_window", "list_window", "capture",
    ],
    name: str = "",
    path: str = "",
    command: str = "",
    window: str = "",
    lines: int = 200,
) -> str:
    """Execute a whitelisted tmux command.

    Subcommands:
    - create: create a session (requires name, path, optional window)
    - send: send a whitelisted command (requires name, command, optional window)
    - ctrl_c: send interrupt (requires name, optional window)
    - kill: destroy session (requires name)
    - list: list all sessions
    - create_window: create a window in a session (requires name, window, path)
    - kill_window: destroy a window in a session (requires name, window)
    - list_window: list windows in a session (requires name)
    - capture: capture window output (requires name, optional window, optional lines)
    """
    output, returncode = run_tmux(subcommand, name=name, path=path, command=command, window=window, lines=lines)
    return format_tmux_output(subcommand, output, returncode, name, window)
