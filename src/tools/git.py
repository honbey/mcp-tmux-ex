import os
import subprocess
from typing import Literal

from fastmcp import FastMCP

from .._base import _truncate_output, _validate_path, CommandExecutionError
from ..config import config

mcp = FastMCP(config.server.name)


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
        allowed_branches = config.get_tool_allowed_branches("git")
        if allowed_branches and branch not in allowed_branches:
            raise CommandExecutionError(f"Pull branch not allowed: {branch}")
        cmd.extend(["origin", branch])
    elif subcommand == "diff":
        cmd.append("--stat")

    env = os.environ.copy()
    env.pop("GIT_DIR", None)
    env.pop("GIT_WORK_TREE", None)
    env.pop("GIT_CONFIG_GLOBAL", None)
    env.pop("GIT_CONFIG_SYSTEM", None)

    try:
        result = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=config.execution.timeout_seconds,
            cwd=real,
            env=env,
        )
    except subprocess.TimeoutExpired as exc:
        raise CommandExecutionError(
            f"git {subcommand} timed out after {config.execution.timeout_seconds}s"
        ) from exc

    output = result.stdout
    if result.stderr:
        output += "\n" + result.stderr

    return (_truncate_output(output), result.returncode)


def _parse_git_log(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    current: dict[str, str] = {}
    for line in raw.split("\n"):
        if line.startswith("commit "):
            if current:
                entries.append(current)
            current = {"hash": line[7:14], "author": "", "date": "", "message": ""}
        elif line.startswith("Author:"):
            current["author"] = line[8:].strip()
        elif line.startswith("Date:"):
            current["date"] = line[5:].strip()
        elif line.startswith("    ") and current:
            current["message"] = line.strip()
            entries.append(current)
            current = {}
    if current:
        entries.append(current)
    return entries[:10]


def _parse_git_status(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    for line in raw.split("\n"):
        line = line.strip()
        if not line:
            continue
        if line.startswith("On branch"):
            continue
        if line.startswith("Changes to be committed"):
            continue
        if line.startswith("Changes not staged for commit"):
            continue
        if line.startswith("Untracked files"):
            continue
        if line.startswith("no changes added"):
            continue
        if line.startswith("("):
            continue
        if ":" in line:
            parts = line.split(":", 1)
            status = parts[0].strip()
            filepath = parts[1].strip()
            if status and filepath:
                entries.append({"status": status, "file": filepath})
    return entries


def _parse_git_diff_stats(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    for line in raw.split("\n"):
        if " | " in line and ("+" in line or "-" in line):
            parts = line.split(" | ", 1)
            filepath = parts[0].strip()
            stats = parts[1].strip()
            additions = stats.count("+")
            deletions = stats.count("-")
            entries.append(
                {
                    "file": filepath,
                    "additions": str(additions),
                    "deletions": str(deletions),
                }
            )
    return entries


def _parse_git_branch(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    for line in raw.split("\n"):
        line = line.strip()
        if not line:
            continue
        current = line.startswith("*")
        name = line.lstrip("* ").strip()
        entries.append({"name": name, "current": str(current)})
    return entries


def _parse_git_shortlog(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    for line in raw.split("\n"):
        line = line.strip()
        if not line:
            continue
        parts = line.split("\t", 1)
        if len(parts) == 2:
            entries.append({"count": parts[0].strip(), "author": parts[1].strip()})
    return entries


def format_git_output(subcommand: str, output: str, returncode: int, path: str) -> str:
    result = f"## git {subcommand} {path}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"

    if subcommand == "log":
        entries = _parse_git_log(output)
        if not entries:
            result += "_no commits_\n"
        else:
            result += "| Hash | Author | Date | Message |\n"
            result += "|------|--------|------|---------|\n"
            for entry in entries[:10]:
                msg = entry.get("message", "")
                author = entry.get("author", "")
                date = entry.get("date", "")
                result += f"| {entry.get('hash', '')} | {author} | {date} | {msg} |\n"
            if len(entries) > 10:
                result += f"\n> {len(entries)} commits total, showing last 10\n"

    elif subcommand == "status":
        entries = _parse_git_status(output)
        if entries:
            result += "| Status | File |\n"
            result += "|--------|------|\n"
            for entry in entries:
                result += f"| {entry['status']} | {entry['file']} |\n"
        else:
            result += "```\n"
            result += output
            result += "\n```\n"

    elif subcommand == "diff":
        stats = _parse_git_diff_stats(output)
        if stats:
            result += "| File | Additions | Deletions |\n"
            result += "|------|-----------|-----------|\n"
            for stat in stats:
                result += (
                    f"| {stat['file']} | {stat['additions']} | {stat['deletions']} |\n"
                )
        else:
            result += "```\n"
            result += output
            result += "\n```\n"

    elif subcommand == "branch":
        branches = _parse_git_branch(output)
        if branches:
            result += "| Branch | Current |\n"
            result += "|--------|---------|\n"
            for b in branches:
                marker = "✓" if b["current"] == "True" else ""
                result += f"| {b['name']} | {marker} |\n"
        else:
            result += "_no branches_\n"

    elif subcommand == "shortlog":
        entries = _parse_git_shortlog(output)
        if entries:
            result += "| Commits | Author |\n"
            result += "|---------|--------|\n"
            for entry in entries[:10]:
                result += f"| {entry['count']} | {entry['author']} |\n"
        else:
            result += "_no commits_\n"

    elif subcommand == "pull":
        result += "```\n"
        result += output
        result += "\n```\n"

    return result


@mcp.tool
def git_command(
    subcommand: Literal[
        "status",
        "diff",
        "log",
        "branch",
        "shortlog",
        "show",
        "pull",
    ],
    path: str,
    branch: Literal["main", "master"] = "main",
) -> str:
    """Run a whitelisted git command in an allowed directory."""
    output, returncode = run_git(subcommand, path, branch)
    return format_git_output(subcommand, output, returncode, path)
