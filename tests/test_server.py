import asyncio
import os
import sys
from unittest.mock import MagicMock, patch

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

from fastmcp import Client


async def test_ls():
    from src.tools.ls import mcp as ls_mcp

    async with Client(ls_mcp) as client:
        os.makedirs("/workspace/project/src", exist_ok=True)
        with open("/workspace/project/src/test.txt", "w") as f:
            f.write("hello world")

        result = await client.call_tool("list_folder", {"path": "/workspace/project/src"})
        print("=== list_folder /workspace/project/src ===")
        print(result.structured_content)
        print()


async def test_git_log():
    from src.tools.git import mcp as git_mcp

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
    from src.tools.git import mcp as git_mcp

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


def test_podman_ps_parser():
    from src.formatter import _parse_podman_ps

    raw = """CONTAINER ID  IMAGE                                          COMMAND               CREATED       STATUS               PORTS                                         NAMES
e38bfc9add6a  localhost/anki-sync:25.09.4                    anki-sync-server      4 weeks ago   Up 8 days            0.0.0.0:1105->8080/tcp                        anki-sync
8a683beeb474  docker.io/valkey/valkey:9-alpine               valkey-server --s...  4 weeks ago   Up 8 days            127.0.0.1:1201->6379/tcp                      valkey
"""
    entries = _parse_podman_ps(raw)
    assert len(entries) == 2
    assert entries[0]["ID"] == "e38bfc9add6a"
    assert entries[0]["Image"] == "localhost/anki-sync:25.09.4"
    assert entries[0]["Names"] == "anki-sync"
    assert entries[1]["ID"] == "8a683beeb474"
    assert entries[1]["Names"] == "valkey"
    print("=== test_podman_ps_parser passed ===")


def test_podman_ps_formatter():
    from src.formatter import format_podman_output

    raw = """CONTAINER ID  IMAGE               COMMAND               CREATED             STATUS                         PORTS                         NAMES
e38bfc9add6a  alpine:latest       echo hello             4 weeks ago         Up 8 days                      0.0.0.0:1105->8080/tcp        test
"""
    result = format_podman_output("ps", raw, 0)
    assert "| ID " in result
    assert "| e38bfc9add6a" in result
    assert "| alpine:latest" in result
    assert "test" in result
    assert "[✓ Success]" in result
    print("=== test_podman_ps_formatter passed ===")


@patch("src.executor.subprocess.run")
def test_podman_command_mock(mock_run):
    from src.executor import run_podman

    mock_run.return_value = MagicMock(
        stdout="CONTAINER ID  IMAGE               COMMAND               CREATED             STATUS                         PORTS                         NAMES\ne38bfc9add6a  alpine:latest       echo hello             4 weeks ago         Up 8 days                      0.0.0.0:1105->8080/tcp        test\n",
        stderr="",
        returncode=0,
    )
    output, returncode = run_podman("ps")
    assert "e38bfc9add6a" in output
    assert "alpine:latest" in output
    assert returncode == 0
    print("=== test_podman_command_mock passed ===")


@patch("src.executor.subprocess.run")
def test_podman_compose_command_mock(mock_run):
    from src.executor import run_podman_compose

    mock_run.return_value = MagicMock(
        stdout="Container test started\n",
        stderr="",
        returncode=0,
    )
    output, returncode = run_podman_compose("up", "/workspace/project")
    assert "Container test started" in output
    assert returncode == 0
    print("=== test_podman_compose_command_mock passed ===")


@patch("src.executor.subprocess.run")
def test_cmake_command_mock(mock_run):
    from src.executor import run_cmake

    mock_run.return_value = MagicMock(
        stdout="Build completed\n",
        stderr="",
        returncode=0,
    )
    output, returncode = run_cmake("/workspace/project")
    assert "Build completed" in output
    assert returncode == 0
    print("=== test_cmake_command_mock passed ===")


@patch("src.executor.subprocess.run")
def test_git_pull_mock(mock_run):
    from src.executor import run_git

    mock_run.return_value = MagicMock(
        stdout="Already up to date.\n",
        stderr="",
        returncode=0,
    )
    output, returncode = run_git("pull", "/workspace/project", "main")
    mock_run.assert_called_once()
    call_args = mock_run.call_args
    assert call_args[0][0] == ["/usr/bin/git", "pull", "origin", "main"]
    assert "Already up to date" in output
    assert returncode == 0
    print("=== test_git_pull_mock passed ===")


@patch("src.executor.subprocess.run")
def test_git_pull_mock_master(mock_run):
    from src.executor import run_git

    mock_run.return_value = MagicMock(
        stdout="Already up to date.\n",
        stderr="",
        returncode=0,
    )
    output, returncode = run_git("pull", "/workspace/project", "master")
    mock_run.assert_called_once()
    call_args = mock_run.call_args
    assert call_args[0][0] == ["/usr/bin/git", "pull", "origin", "master"]
    assert returncode == 0
    print("=== test_git_pull_mock_master passed ===")


def test_git_pull_branch_validation():
    from src.executor import CommandExecutionError, run_git

    try:
        run_git("pull", "/workspace/project", "feature-branch")
    except CommandExecutionError as e:
        assert "Pull branch not allowed" in str(e)
        print("=== test_git_pull_branch_validation passed ===")
    else:
        raise AssertionError("Expected CommandExecutionError for invalid branch")


async def test_podman_tool_registered():
    from src.tools.podman import mcp as podman_mcp

    async with Client(podman_mcp) as client:
        tools = await client.list_tools()
        names = [t.name for t in tools]
        assert "podman_command" in names
        print("=== test_podman_tool_registered passed ===")


async def test_podman_compose_tool_registered():
    from src.tools.podman_compose import mcp as compose_mcp

    async with Client(compose_mcp) as client:
        tools = await client.list_tools()
        names = [t.name for t in tools]
        assert "podman_compose_command" in names
        print("=== test_podman_compose_tool_registered passed ===")


async def test_cmake_tool_registered():
    from src.tools.cmake import mcp as cmake_mcp

    async with Client(cmake_mcp) as client:
        tools = await client.list_tools()
        names = [t.name for t in tools]
        assert "cmake_command" in names
        print("=== test_cmake_tool_registered passed ===")


async def main():
    await test_ls()
    await test_git_log()
    await test_git_status()
    await test_security()
    test_podman_ps_parser()
    test_podman_ps_formatter()
    test_podman_command_mock()
    test_podman_compose_command_mock()
    test_git_pull_mock()
    test_git_pull_mock_master()
    test_git_pull_branch_validation()
    await test_podman_tool_registered()
    await test_podman_compose_tool_registered()
    await test_cmake_tool_registered()
    test_cmake_command_mock()


if __name__ == "__main__":
    asyncio.run(main())
