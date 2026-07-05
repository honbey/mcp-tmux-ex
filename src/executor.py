import os
import subprocess

from .config import config


class CommandExecutionError(Exception):
    pass


def _validate_path(path: str) -> str:
    real = os.path.realpath(path)
    if not config.is_path_allowed(real):
        raise CommandExecutionError(f"Path not allowed: {path}")
    return real


def _truncate_output(output: str) -> str:
    max_bytes = config.execution.max_output_bytes
    encoded = output.encode("utf-8")
    if len(encoded) > max_bytes:
        truncated = encoded[:max_bytes].decode("utf-8", errors="replace")
        return truncated + "\n... [output truncated]\n"
    return output


def run_ls(path: str) -> str:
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

    return _truncate_output(output)


def run_git(subcommand: str, path: str) -> str:
    cmd_config = config.get_command_config("git")
    if cmd_config is None or cmd_config.allowed_subcommands is None:
        raise CommandExecutionError("Command 'git' is not configured")
    if subcommand not in cmd_config.allowed_subcommands:
        raise CommandExecutionError(f"Git subcommand not allowed: {subcommand}")

    real = _validate_path(path)

    git_dir = os.path.join(real, ".git")
    if not os.path.isdir(git_dir):
        raise CommandExecutionError(f"Not a git repository: {path}")

    cmd = [cmd_config.path, subcommand]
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
            f"git {subcommand} timed out after {config.execution.timeout_seconds}s"
        ) from exc

    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr

    return _truncate_output(output)
