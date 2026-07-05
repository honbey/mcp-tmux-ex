import asyncio
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

from fastmcp import Client


async def test_ls():
    from src.tools.ls_tool import mcp as ls_mcp

    async with Client(ls_mcp) as client:
        os.makedirs("/workspace/project/src", exist_ok=True)
        with open("/workspace/project/src/test.txt", "w") as f:
            f.write("hello world")

        result = await client.call_tool("list_folder", {"path": "/workspace/project/src"})
        print("=== list_folder /workspace/project/src ===")
        print(result.structured_content)
        print()


async def test_git_log():
    from src.tools.git_tool import mcp as git_mcp

    async with Client(git_mcp) as client:
        os.chdir("/workspace/project")
        os.system("git init 2>/dev/null")
        os.system("git add . 2>/dev/null")
        os.system("git commit -m 'init' 2>/dev/null")

        result = await client.call_tool("git_command", {"subcommand": "log", "path": "/workspace/project"})
        print("=== git log /workspace/project ===")
        print(result.structured_content)
        print()


async def test_git_status():
    from src.tools.git_tool import mcp as git_mcp

    async with Client(git_mcp) as client:
        with open("/workspace/project/src/test.txt", "a") as f:
            f.write("\nmodified")

        result = await client.call_tool("git_command", {"subcommand": "status", "path": "/workspace/project"})
        print("=== git status /workspace/project ===")
        print(result.structured_content)
        print()


async def test_security():
    from src.executor import CommandExecutionError, run_ls, run_git

    print("=== Security tests ===")

    try:
        run_ls("/etc/passwd")
    except CommandExecutionError as e:
        print(f"ls /etc/passwd blocked: {e}")

    try:
        run_git("status", "/etc")
    except CommandExecutionError as e:
        print(f"git status /etc blocked: {e}")

    try:
        run_git("push", "/workspace/project")
    except CommandExecutionError as e:
        print(f"git push blocked: {e}")


async def main():
    await test_ls()
    await test_git_log()
    await test_git_status()
    await test_security()


if __name__ == "__main__":
    asyncio.run(main())
