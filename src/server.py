from fastmcp import FastMCP

from .config import config

mcp = FastMCP(config.server.name)

if config.is_command_executable("ls"):
    from .tools.ls import list_folder
    mcp.add_tool(list_folder)

if config.is_command_executable("git"):
    from .tools.git import git_command
    mcp.add_tool(git_command)

if config.is_command_executable("podman"):
    from .tools.podman import podman_command
    mcp.add_tool(podman_command)

if config.is_command_executable("podman-compose"):
    from .tools.podman_compose import podman_compose_command
    mcp.add_tool(podman_compose_command)

if config.is_command_executable("cmake"):
    from .tools.cmake import cmake_command
    mcp.add_tool(cmake_command)

if __name__ == "__main__":
    mcp.run(
        transport=config.server.transport,
        host=config.server.host,
        port=config.server.port,
    )
