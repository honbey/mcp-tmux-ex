from src.server import mcp
from src.config import config

if __name__ == "__main__":
    mcp.run(
        transport=config.server.transport,
        host=config.server.host,
        port=config.server.port,
    )
