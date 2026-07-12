import subprocess
from typing import Literal

from fastmcp import FastMCP

from .._base import _is_safe_identifier, _IMAGE_RE, _NAME_RE, _truncate_output, CommandExecutionError
from ..config import config

mcp = FastMCP(config.server.name)


def run_podman(
    subcommand: str,
    all: bool = False,
    image: str = "",
    name: str = "",
    timeout: int | None = None,
) -> tuple[str, int]:
    cmd_config = config.get_command_config("podman")
    if cmd_config is None or cmd_config.allowed_subcommands is None:
        raise CommandExecutionError("Command 'podman' is not configured")
    if subcommand not in cmd_config.allowed_subcommands:
        raise CommandExecutionError(f"Podman subcommand not allowed: {subcommand}")

    cmd = [cmd_config.path]

    if subcommand == "ps":
        cmd.append("ps")
        if all:
            cmd.append("-a")
    elif subcommand == "run":
        if not image:
            raise CommandExecutionError("podman run requires 'image' parameter")
        if not _is_safe_identifier(image, _IMAGE_RE):
            raise CommandExecutionError(f"Invalid image name: {image}")
        cmd.extend(["run", "--name", name, image]) if name else cmd.extend(["run", image])
    elif subcommand == "start":
        if not name:
            raise CommandExecutionError("podman start requires 'name' parameter")
        if not _is_safe_identifier(name, _NAME_RE):
            raise CommandExecutionError(f"Invalid container name: {name}")
        cmd.extend(["start", name])
    elif subcommand == "stop":
        if not name:
            raise CommandExecutionError("podman stop requires 'name' parameter")
        if not _is_safe_identifier(name, _NAME_RE):
            raise CommandExecutionError(f"Invalid container name: {name}")
        cmd.extend(["stop", name])
        if timeout is not None and timeout <= 10:
            cmd.extend(["-t", str(timeout)])
    else:
        raise CommandExecutionError(f"Podman subcommand not allowed: {subcommand}")

    try:
        result = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=config.execution.timeout_seconds,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            f"podman {subcommand} timed out after {config.execution.timeout_seconds}s"
        ) from exc

    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr

    return (_truncate_output(output), result.returncode)


def _parse_podman_ps(raw: str) -> list[dict[str, str]]:
    lines = raw.strip().split("\n")
    entries: list[dict[str, str]] = []
    header_idx = None
    header_names = [
        "CONTAINER ID",
        "IMAGE",
        "COMMAND",
        "CREATED",
        "STATUS",
        "PORTS",
        "NAMES",
    ]

    for i, line in enumerate(lines):
        if line.startswith("CONTAINER ID"):
            header_idx = i
            break

    if header_idx is None:
        return entries

    header = lines[header_idx]
    col_starts: list[int] = []
    for name in header_names:
        pos = header.find(name)
        if pos >= 0:
            col_starts.append(pos)

    col_names = ["ID", "Image", "Command", "Created", "Status", "Ports", "Names"]
    for line in lines[header_idx + 1 :]:
        if not line.strip():
            continue
        entry: dict[str, str] = {}
        for i, col_name in enumerate(col_names):
            start = col_starts[i]
            end = col_starts[i + 1] if i + 1 < len(col_starts) else len(line)
            entry[col_name] = line[start:end].strip()
        entries.append(entry)

    return entries


def format_podman_output(subcommand: str, output: str, returncode: int) -> str:
    result = f"## podman {subcommand}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"

    if subcommand == "ps":
        entries = _parse_podman_ps(output)
        if not entries:
            result += "_no containers_\n"
        else:
            col_names = ["ID", "Image", "Command", "Created", "Status", "Ports", "Names"]
            widths = {col: len(col) for col in col_names}
            for entry in entries:
                for col in col_names:
                    widths[col] = max(widths[col], len(entry.get(col, "")))

            def _cell(value: str, width: int) -> str:
                return f" {value} " + " " * (width - len(value))

            result += "|" + "|".join(_cell(col, widths[col]) for col in col_names) + "|\n"
            result += "|" + "|".join("-" * (widths[col] + 2) for col in col_names) + "|\n"
            for entry in entries:
                result += (
                    "|"
                    + "|".join(
                        _cell(entry.get(col, ""), widths[col]) for col in col_names
                    )
                    + "|\n"
                )
    else:
        result += "```\n"
        result += output
        result += "\n```\n"

    return result


@mcp.tool
def podman_command(
    subcommand: Literal["ps", "run", "start", "stop"],
    all: bool = False,
    image: str = "",
    name: str = "",
    timeout: int | None = None,
) -> str:
    """Execute a whitelisted podman command."""
    output, returncode = run_podman(subcommand, all=all, image=image, name=name, timeout=timeout)
    return format_podman_output(subcommand, output, returncode)
