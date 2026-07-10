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


def run_git(subcommand: str, path: str, branch: str | None = None) -> tuple[str, int]:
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

    if subcommand == "pull":
        if branch is None:
            branch = "main"
        if branch not in ("main", "master"):
            raise CommandExecutionError(f"Pull branch not allowed: {branch}")
        cmd.extend(["origin", branch])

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

    return (_truncate_output(output), result.returncode)


def run_podman(
    subcommand: str,
    all: bool = False,
    image: str = "",
    name: str = "",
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
        cmd.extend(["run", "--name", name, image]) if name else cmd.extend(["run", image])
    elif subcommand == "start":
        if not name:
            raise CommandExecutionError("podman start requires 'name' parameter")
        cmd.extend(["start", name])
    elif subcommand == "stop":
        if not name:
            raise CommandExecutionError("podman stop requires 'name' parameter")
        cmd.extend(["stop", name])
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


def run_podman_compose(subcommand: str, path: str) -> tuple[str, int]:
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
        cmd.extend(["up", "-d"])
    elif subcommand == "down":
        cmd.append("down")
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


def run_cmake(path: str) -> tuple[str, int]:
    cmd_config = config.get_command_config("cmake")
    if cmd_config is None:
        raise CommandExecutionError("Command 'cmake' is not configured")

    real = _validate_path(path)

    cmd = [cmd_config.path] + cmd_config.default_args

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
            f"cmake timed out after {config.execution.timeout_seconds}s"
        ) from exc

    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr

    return (_truncate_output(output), result.returncode)
