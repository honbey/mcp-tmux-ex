from fastmcp import FastMCP

from ..config import config
from ..executor import run_cmake
from ..formatter import format_cmake_output


mcp = FastMCP(config.server.name)


@mcp.tool
def cmake_command(path: str) -> str:
    """Execute cmake in an allowed project directory."""
    output, returncode = run_cmake(path)
    return format_cmake_output(output, returncode, path)
