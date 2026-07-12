import sys

from fastmcp import FastMCP

from .config import config
from .config_audit import audit_config, print_findings
from .tools import (
    list_folder,
    list_allowed_folders,
    git_command,
    podman_command,
    podman_compose_command,
    tmux_command,
)

mcp = FastMCP(config.server.name)

if config.is_command_executable("ls"):
    list_folder.__doc__ = (
        "List contents of an allowed directory.\n\n"
        "Use a named folder (e.g. 'project') or a direct path.\n"
        "Use list_allowed_folders to see available named folders.\n\n"
        "Examples:\n"
        "  list_folder(path='project')\n"
        "  list_folder(path='/workspace/project/src')"
    )
    list_allowed_folders.__doc__ = (
        "List all allowed named folders.\n\n"
        "Returns name and path for each configured folder.\n\n"
        "Example:\n"
        "  list_allowed_folders()"
    )
    mcp.tool(list_folder)
    mcp.tool(list_allowed_folders)

if config.is_command_executable("git"):
    git_cfg = config.get_command_config("git")
    assert git_cfg is not None
    subcommands = ", ".join(git_cfg.allowed_subcommands or [])
    branches = config.get_tool_allowed_branches("git")
    git_command.__doc__ = (
        "Run a whitelisted git command in an allowed directory.\n\n"
        f"Allowed subcommands: {subcommands}\n"
        f"Allowed branches: {', '.join(branches or [])}\n\n"
        "Examples:\n"
        "  git_command(subcommand='status', path='project')\n"
        "  git_command(subcommand='log', path='project')\n"
        "  git_command(subcommand='diff', path='project')\n"
        "  git_command(subcommand='branch', path='project')\n"
        "  git_command(subcommand='shortlog', path='project')\n"
        "  git_command(subcommand='pull', path='project', branch='main')"
    )
    mcp.tool(git_command)

if config.is_command_executable("podman"):
    podman_cfg = config.get_command_config("podman")
    assert podman_cfg is not None
    subcommands = ", ".join(podman_cfg.allowed_subcommands or [])
    podman_command.__doc__ = (
        "Execute a whitelisted podman command.\n\n"
        f"Allowed subcommands: {subcommands}\n"
        "ps: list containers (all=true to show stopped)\n"
        "run: requires image, optional name\n"
        "start/stop: requires name, optional timeout (max 10s)\n\n"
        "Examples:\n"
        "  podman_command(subcommand='ps', all=true)\n"
        "  podman_command(subcommand='run', image='alpine', name='test')\n"
        "  podman_command(subcommand='start', name='test')\n"
        "  podman_command(subcommand='stop', name='test', timeout=1)"
    )
    mcp.tool(podman_command)

if config.is_command_executable("podman-compose"):
    compose_cfg = config.get_command_config("podman-compose")
    assert compose_cfg is not None
    subcommands = ", ".join(compose_cfg.allowed_subcommands or [])
    podman_compose_command.__doc__ = (
        "Execute podman-compose in an allowed directory.\n\n"
        f"Allowed subcommands: {subcommands}\n"
        "up: detached=true runs in background (default), detached=false runs in foreground\n"
        "down: optional timeout in seconds (max 10s)\n\n"
        "Examples:\n"
        "  podman_compose_command(subcommand='up', path='project', detached=true)\n"
        "  podman_compose_command(subcommand='up', path='project', detached=false)\n"
        "  podman_compose_command(subcommand='down', path='project', timeout=1)\n"
        "  podman_compose_command(subcommand='start', path='project')\n"
        "  podman_compose_command(subcommand='stop', path='project')"
    )
    mcp.tool(podman_compose_command)

if config.is_command_executable("tmux"):
    allowed = config.get_tool_allowed_commands("tmux")
    if allowed:
        names = ", ".join(entry.name for entry in allowed)
        subcommands = ", ".join([
            "create", "send", "ctrl_c", "kill", "list",
            "create_window", "kill_window", "list_window", "capture",
        ])
        tmux_command.__doc__ = (
            "Execute a whitelisted tmux command.\n\n"
            f"Allowed subcommands: {subcommands}\n"
            f"Send subcommand executes whitelisted commands: {names}\n\n"
            "Examples:\n"
            "  tmux_command(subcommand='create', name='session', path='project')\n"
            "  tmux_command(subcommand='send', name='session', command='echo_test')\n"
            "  tmux_command(subcommand='send', name='session', command='echo_test', window='worker')\n"
            "  tmux_command(subcommand='capture', name='session', window='worker', lines=100)\n"
            "  tmux_command(subcommand='ctrl_c', name='session')\n"
            "  tmux_command(subcommand='kill', name='session')\n"
            "  tmux_command(subcommand='list')\n"
            "  tmux_command(subcommand='create_window', name='session', window='worker', path='project')\n"
            "  tmux_command(subcommand='kill_window', name='session', window='worker')\n"
            "  tmux_command(subcommand='list_window', name='session')"
        )
    mcp.tool(tmux_command)


def run():
    findings = audit_config()
    print_findings(findings)

    if findings:
        if sys.stdin.isatty():
            try:
                answer = input("Type 'yes' to confirm starting: ")
            except (EOFError, KeyboardInterrupt):
                print("Aborted.")
                return
            if answer.strip().lower() != "yes":
                print("Aborted.")
                return
        else:
            print("Non-interactive mode, skipping confirmation.")

    mcp.run(
        transport=config.server.transport,
        host=config.server.host,
        port=config.server.port,
    )
