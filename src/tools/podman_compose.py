import subprocess
from typing import Literal

from fastmcp import FastMCP

from .._base import _truncate_output, _validate_path, CommandExecutionError
from ..config import config

mcp = FastMCP(config.server.name)


def run_podman_compose(
    subcommand: str,
    path: str,
    detached: bool = True,
    timeout: int | None = None,
) -> tuple[str, int]:
    cmd_config = config.get_command_config("podman-compose")
    if cmd_config is None or cmd_config.allowed_subcommands is None:
        raise CommandExecutionError("Command 'podman-compose' is not configured")
    if subcommand not in cmd_config.allowed_subcommands:
        raise CommandExecutionError(
            f"Podman-compose subcommand not allowed: {subcommand}"
        )

    real = _validate_path(path)

    cmd = [cmd_config.path]
    if subcommand == "up":
        cmd.append("up")
        if detached:
            cmd.append("-d")
    elif subcommand == "down":
        cmd.append("down")
        if timeout is not None and timeout <= 10:
            cmd.extend(["-t", str(timeout)])
    elif subcommand == "start":
        cmd.append("start")
    elif subcommand == "stop":
        cmd.append("stop")
    else:
        raise CommandExecutionError(
            f"Podman-compose subcommand not allowed: {subcommand}"
        )

    try:
        result = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=config.execution.timeout_seconds,
            cwd=real,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            f"podman-compose {subcommand} timed out after {config.execution.timeout_seconds}s"
        ) from exc

    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr

    return (_truncate_output(output), result.returncode)


def format_podman_compose_output(subcommand: str, output: str, returncode: int, path: str) -> str:
    result = f"## podman-compose {subcommand} {path}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
    result += "```\n"
    result += output
    result += "\n```\n"
    return result


@mcp.tool
def podman_compose_command(
    subcommand: Literal["up", "down", "start", "stop"],
    path: str,
    detached: bool = True,
    timeout: int | None = None,
) -> str:
    """Execute podman-compose in an allowed directory."""
    output, returncode = run_podman_compose(subcommand, path, detached=detached, timeout=timeout)
    return format_podman_compose_output(subcommand, output, returncode, path)
