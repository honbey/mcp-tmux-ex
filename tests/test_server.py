import os
import subprocess
from unittest.mock import patch

import pytest
from fastmcp import Client

from src.tools.git import CommandExecutionError, run_git
from src.tools.ls import run_ls


@pytest.mark.asyncio
@pytest.mark.integration
async def test_ls(allowed_tmp_path):
    d = allowed_tmp_path / "src"
    d.mkdir()
    (d / "test.txt").write_text("hello world")

    from src.tools.ls import mcp as ls_mcp

    async with Client(ls_mcp) as client:
        result = await client.call_tool("list_folder", {"path": str(d)})
        assert result.structured_content is not None
        content = result.structured_content.get("result", "")
        assert "test.txt" in content


@pytest.mark.asyncio
@pytest.mark.integration
async def test_git_log(temp_git_repo):
    from src.tools.git import mcp as git_mcp

    async with Client(git_mcp) as client:
        result = await client.call_tool("git_command", {"subcommand": "log", "path": str(temp_git_repo)})
        assert result.structured_content is not None
        content = result.structured_content.get("result", "")
        assert "init" in content


@pytest.mark.asyncio
@pytest.mark.integration
async def test_git_status(temp_git_repo):
    (temp_git_repo / "file.txt").write_text("modified")

    from src.tools.git import mcp as git_mcp

    async with Client(git_mcp) as client:
        result = await client.call_tool("git_command", {"subcommand": "status", "path": str(temp_git_repo)})
        assert result.structured_content is not None
        content = result.structured_content.get("result", "")
        assert "file.txt" in content or "Changes" in content or "nothing to commit" in content


@pytest.mark.integration
def test_security_path_blocked():
    with pytest.raises(CommandExecutionError, match="Path not allowed"):
        run_ls("/etc/passwd")

    with pytest.raises(CommandExecutionError, match="Path not allowed"):
        run_git("status", "/etc")


def test_security_git_subcommand_blocked(allowed_tmp_path):
    repo = allowed_tmp_path / "repo"
    repo.mkdir()
    os.chdir(repo)
    subprocess.run(["git", "init"], capture_output=True)
    subprocess.run(["git", "config", "user.email", "test@test.com"], capture_output=True)
    subprocess.run(["git", "config", "user.name", "Test"], capture_output=True)
    (repo / "f").write_text("x")
    subprocess.run(["git", "add", "."], capture_output=True)
    subprocess.run(["git", "commit", "-m", "init"], capture_output=True)

    with pytest.raises(CommandExecutionError, match="Git subcommand not allowed"):
        run_git("push", str(repo))


def test_podman_ps_parser():
    from src.tools.podman import _parse_podman_ps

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


def test_podman_ps_formatter():
    from src.tools.podman import format_podman_output

    raw = """CONTAINER ID  IMAGE               COMMAND               CREATED             STATUS                         PORTS                         NAMES
e38bfc9add6a  alpine:latest       echo hello             4 weeks ago         Up 8 days                      0.0.0.0:1105->8080/tcp        test
"""
    result = format_podman_output("ps", raw, 0)
    assert "| ID " in result
    assert "| e38bfc9add6a" in result
    assert "| alpine:latest" in result
    assert "test" in result
    assert "[✓ Success]" in result


@pytest.mark.asyncio
async def test_podman_tool_registered():
    from src.tools.podman import mcp as podman_mcp

    async with Client(podman_mcp) as client:
        tools = await client.list_tools()
        names = [t.name for t in tools]
        assert "podman_command" in names


@pytest.mark.asyncio
async def test_podman_compose_tool_registered():
    from src.tools.podman_compose import mcp as compose_mcp

    async with Client(compose_mcp) as client:
        tools = await client.list_tools()
        names = [t.name for t in tools]
        assert "podman_compose_command" in names


@pytest.mark.parametrize(
    "tool_name,expected",
    [
        ("podman_command", "podman"),
        ("podman_compose_command", "podman-compose"),
    ],
)
@pytest.mark.asyncio
async def test_tools_registered(tool_name: str, expected: str):
    from src.config import config

    if not config.is_command_executable(expected):
        pytest.skip(f"{expected} binary not available")

    import src.tools as tools_mod

    assert hasattr(tools_mod, tool_name)


def test_podman_command_mock(mock_subprocess_run):
    from src.tools.podman import run_podman

    mock_subprocess_run.return_value.stdout = "CONTAINER ID  IMAGE\nabc  alpine\n"
    output, returncode = run_podman("ps")
    assert returncode == 0
    assert "abc" in output
    mock_subprocess_run.assert_called_once()
    args = mock_subprocess_run.call_args[0][0]
    assert args[0].endswith("podman")
    assert args[1] == "ps"


def test_podman_compose_command_mock(mock_subprocess_run, allowed_tmp_path):
    from src.tools.podman_compose import run_podman_compose

    mock_subprocess_run.return_value.stdout = "Container started\n"
    output, returncode = run_podman_compose("up", str(allowed_tmp_path))
    assert returncode == 0
    assert "Container started" in output
    mock_subprocess_run.assert_called_once()
    args = mock_subprocess_run.call_args[0][0]
    assert args[0].endswith("podman-compose")
    assert args[1] == "up"
    assert args[2] == "-d"


def test_podman_stop_with_timeout(mock_subprocess_run, allowed_tmp_path):
    from src.tools.podman import run_podman

    mock_subprocess_run.return_value.stdout = "test\n"
    output, returncode = run_podman("stop", name="test", timeout=1)
    assert returncode == 0
    args = mock_subprocess_run.call_args[0][0]
    assert args[0].endswith("podman")
    assert args[1] == "stop"
    assert args[2] == "test"
    assert args[3] == "-t"
    assert args[4] == "1"


def test_podman_stop_timeout_over_10(mock_subprocess_run, allowed_tmp_path):
    from src.tools.podman import run_podman

    mock_subprocess_run.return_value.stdout = "test\n"
    output, returncode = run_podman("stop", name="test", timeout=15)
    assert returncode == 0
    args = mock_subprocess_run.call_args[0][0]
    assert "-t" not in args


def test_podman_compose_up_no_detached(mock_subprocess_run, allowed_tmp_path):
    from src.tools.podman_compose import run_podman_compose

    mock_subprocess_run.return_value.stdout = "Container started\n"
    output, returncode = run_podman_compose("up", str(allowed_tmp_path), detached=False)
    assert returncode == 0
    args = mock_subprocess_run.call_args[0][0]
    assert args[0].endswith("podman-compose")
    assert args[1] == "up"
    assert "-d" not in args


def test_podman_compose_down_with_timeout(mock_subprocess_run, allowed_tmp_path):
    from src.tools.podman_compose import run_podman_compose

    mock_subprocess_run.return_value.stdout = "Container stopped\n"
    output, returncode = run_podman_compose("down", str(allowed_tmp_path), timeout=5)
    assert returncode == 0
    args = mock_subprocess_run.call_args[0][0]
    assert args[0].endswith("podman-compose")
    assert args[1] == "down"
    assert args[2] == "-t"
    assert args[3] == "5"


def test_podman_run_image_safe_chars(mock_subprocess_run):
    from src.tools.podman import run_podman

    mock_subprocess_run.return_value.stdout = "Container started\n"
    output, returncode = run_podman("run", image="docker.io/library/nginx:latest", name="test")
    assert returncode == 0
    args = mock_subprocess_run.call_args[0][0]
    assert "docker.io/library/nginx:latest" in args


def test_podman_run_image_rejects_special_chars():
    from src.tools.podman import run_podman

    with pytest.raises(CommandExecutionError, match="Invalid image name"):
        run_podman("run", image="nginx; rm -rf /")


def test_podman_run_image_rejects_path_traversal():
    from src.tools.podman import run_podman

    with pytest.raises(CommandExecutionError, match="Invalid image name"):
        run_podman("run", image="../../etc/passwd")


def test_podman_name_safe_chars(mock_subprocess_run):
    from src.tools.podman import run_podman

    mock_subprocess_run.return_value.stdout = "test\n"
    output, returncode = run_podman("stop", name="my-container_01")
    assert returncode == 0
    args = mock_subprocess_run.call_args[0][0]
    assert args[2] == "my-container_01"


def test_podman_name_rejects_special_chars():
    from src.tools.podman import run_podman

    with pytest.raises(CommandExecutionError, match="Invalid container name"):
        run_podman("stop", name="test; rm -rf /")


def test_podman_name_rejects_path_traversal():
    from src.tools.podman import run_podman

    with pytest.raises(CommandExecutionError, match="Invalid container name"):
        run_podman("stop", name="../../etc/passwd")


@pytest.mark.parametrize("branch", ["main", "master"])
def test_git_pull_mock(mock_subprocess_run, allowed_tmp_path, branch: str):
    from src.tools.git import run_git

    repo = allowed_tmp_path / "repo"
    repo.mkdir()
    (repo / ".git").mkdir()

    mock_subprocess_run.return_value.stdout = "Already up to date.\n"
    output, returncode = run_git("pull", str(repo), branch)
    assert returncode == 0
    assert "Already up to date" in output
    mock_subprocess_run.assert_called_once()
    args = mock_subprocess_run.call_args[0][0]
    assert args == ["/usr/bin/git", "pull", "origin", branch]


def test_git_pull_branch_rejected(allowed_tmp_path):
    repo = allowed_tmp_path / "repo"
    repo.mkdir()
    (repo / ".git").mkdir()

    with pytest.raises(CommandExecutionError, match="Pull branch not allowed"):
        run_git("pull", str(repo), "feature-branch")


def test_git_pull_missing_git_dir(allowed_tmp_path):
    repo = allowed_tmp_path / "repo"
    repo.mkdir()

    with pytest.raises(CommandExecutionError, match="Not a git repository"):
        run_git("status", str(repo))


def test_git_env_sanitized(mock_subprocess_run, allowed_tmp_path):
    """Verify GIT_DIR/GIT_WORK_TREE env vars are stripped to prevent repo escape."""
    repo = allowed_tmp_path / "repo"
    repo.mkdir()
    (repo / ".git").mkdir()

    old_git_dir = os.environ.get("GIT_DIR")
    old_git_work_tree = os.environ.get("GIT_WORK_TREE")
    os.environ["GIT_DIR"] = "/tmp/evil/.git"
    os.environ["GIT_WORK_TREE"] = "/tmp/evil"
    try:
        run_git("status", str(repo))
    finally:
        if old_git_dir is not None:
            os.environ["GIT_DIR"] = old_git_dir
        else:
            os.environ.pop("GIT_DIR", None)
        if old_git_work_tree is not None:
            os.environ["GIT_WORK_TREE"] = old_git_work_tree
        else:
            os.environ.pop("GIT_WORK_TREE", None)

    mock_subprocess_run.assert_called_once()
    call_kwargs = mock_subprocess_run.call_args[1]
    env = call_kwargs.get("env", {})
    assert "GIT_DIR" not in env
    assert "GIT_WORK_TREE" not in env


def test_resolve_folder():
    from src.config import config

    assert config.resolve_folder("project") == "/workspace/project/**"
    assert config.resolve_folder("nonexistent") is None


@pytest.mark.asyncio
async def test_list_allowed_folders_tool():
    from src.tools.ls import mcp as ls_mcp

    async with Client(ls_mcp) as client:
        result = await client.call_tool("list_allowed_folders", {})
        assert result.structured_content is not None
        content = result.structured_content.get("result", "")
        assert "project:" in content
        assert "/workspace/project/**" in content


@pytest.mark.asyncio
async def test_list_folder_by_name(allowed_tmp_path):
    (allowed_tmp_path / "test.txt").write_text("hello world")

    from src.tools.ls import mcp as ls_mcp

    async with Client(ls_mcp) as client:
        result = await client.call_tool("list_folder", {"path": str(allowed_tmp_path)})
        assert result.structured_content is not None
        content = result.structured_content.get("result", "")
        assert "test.txt" in content
