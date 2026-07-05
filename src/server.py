from fastmcp import FastMCP

from .config import config

mcp = FastMCP(config.server.name)

if config.is_command_executable("ls"):
    from .tools.ls_tool import list_folder
    mcp.add_tool(list_folder)

if config.is_command_executable("git"):
    from .tools.git_tool import git_command
    mcp.add_tool(git_command)

if __name__ == "__main__":
    mcp.run(
        transport=config.server.transport,
        host=config.server.host,
        port=config.server.port,
    )
