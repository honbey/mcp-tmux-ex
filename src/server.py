from fastmcp import FastMCP

from .config import config
from .tools.ls_tool import list_folder
from .tools.git_tool import git_command

mcp = FastMCP(config.server.name)

mcp.add_tool(list_folder)
mcp.add_tool(git_command)

if __name__ == "__main__":
    mcp.run(
        transport=config.server.transport,
        host=config.server.host,
        port=config.server.port,
    )
