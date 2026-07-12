import subprocess

from fastmcp import FastMCP

from .._base import _truncate_output, _validate_path, CommandExecutionError
from ..config import config

mcp = FastMCP(config.server.name)


def run_ls(path: str) -> tuple[str, int]:
    real = _validate_path(path)
    cmd_config = config.get_command_config("ls")
    if cmd_config is None:
        raise CommandExecutionError("Command 'ls' is not configured")
    cmd = [cmd_config.path] + cmd_config.default_args + [real]

    try:
        result = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=config.execution.timeout_seconds,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            f"ls timed out after {config.execution.timeout_seconds}s"
        ) from exc

    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr

    return (_truncate_output(output), result.returncode)


def format_ls_output(output: str, returncode: int, path: str) -> str:
    lines = output.strip().split("\n")
    dirs = 0
    files = 0
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith("total"):
            continue
        parts = stripped.split(None, 8)
        if len(parts) < 9:
            continue
        filename = parts[8]
        if filename in (".", ".."):
            continue
        if parts[0].startswith("d"):
            dirs += 1
        else:
            files += 1

    result = f"## ls {path}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
    result += "```\n"
    result += output
    result += "\n```\n\n"
    result += f"> {dirs} dirs · {files} files\n"
    return result


@mcp.tool
def list_folder(path: str) -> str:
    """List contents of an allowed directory."""
    output, returncode = run_ls(path)
    return format_ls_output(output, returncode, path)


@mcp.tool
def list_allowed_folders() -> str:
    """List all allowed named folders."""
    folders = [
        f"{fc.name}: {fc.folder}" for fc in config.allowed_folders
    ]
    result = "## allowed_folders\n\n"
    result += "- Execution status: [✓ Success]\n"
    result += "```\n"
    result += "\n".join(folders)
    result += "\n```\n"
    return result
