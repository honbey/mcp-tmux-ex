from typing import Literal

from fastmcp import FastMCP

from ..config import config
from ..executor import run_podman_compose
from ..formatter import format_podman_compose_output

mcp = FastMCP(config.server.name)


@mcp.tool
def podman_compose_command(
    subcommand: Literal["up", "down", "start", "stop"],
    path: str,
) -> str:
    """Execute podman-compose in an allowed directory."""
    output, returncode = run_podman_compose(subcommand, path)
    return format_podman_compose_output(subcommand, output, returncode, path)
