from typing import Literal

from fastmcp import FastMCP

from ..config import config
from ..executor import run_podman
from ..formatter import format_podman_output

mcp = FastMCP(config.server.name)


@mcp.tool
def podman_command(
    subcommand: Literal["ps", "run", "start", "stop"],
    all: bool = False,
    image: str = "",
    name: str = "",
) -> str:
    """Execute a whitelisted podman command."""
    output, returncode = run_podman(subcommand, all=all, image=image, name=name)
    return format_podman_output(subcommand, output, returncode)
