from typing import Literal

from fastmcp import FastMCP

from ..config import config
from ..executor import run_git
from ..formatter import format_git_output


mcp = FastMCP(config.server.name)


@mcp.tool
def git_command(
    subcommand: Literal[
        "status",
        "diff",
        "log",
        "branch",
        "shortlog",
        "show",
    ],
    path: str,
) -> str:
    """Run a whitelisted git command in an allowed directory."""
    output, returncode = run_git(subcommand, path)
    return format_git_output(subcommand, output, returncode, path)
