from fastmcp import FastMCP

from ..config import config
from ..executor import run_ls
from ..formatter import format_ls_output


mcp = FastMCP(config.server.name)


@mcp.tool
def list_folder(path: str) -> str:
    """List contents of an allowed directory."""
    output, returncode = run_ls(path)
    return format_ls_output(output, returncode, path)
