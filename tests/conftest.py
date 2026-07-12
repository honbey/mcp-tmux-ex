import os
import shutil
import subprocess
import uuid
from pathlib import Path
from typing import Any, Generator
from unittest.mock import MagicMock, patch

import pytest


@pytest.fixture
def mock_subprocess_run():
    with patch("subprocess.run") as mock:
        mock.return_value = MagicMock(stdout="", stderr="", returncode=0)
        yield mock


@pytest.fixture
def temp_git_repo(allowed_tmp_path) -> Path:
    repo = allowed_tmp_path / "repo"
    repo.mkdir()
    os.chdir(repo)
    subprocess.run(["git", "init"], capture_output=True)
    subprocess.run(["git", "config", "user.email", "test@test.com"], capture_output=True)
    subprocess.run(["git", "config", "user.name", "Test"], capture_output=True)
    (repo / "file.txt").write_text("hello")
    subprocess.run(["git", "add", "."], capture_output=True)
    subprocess.run(["git", "commit", "-m", "init"], capture_output=True)
    return repo


@pytest.fixture
def allowed_tmp_path() -> Generator[Path, Any, None]:
    base = Path("/workspace/project")
    base.mkdir(parents=True, exist_ok=True)
    d = base / f"pytest-{uuid.uuid4().hex[:8]}"
    d.mkdir()
    yield d
    shutil.rmtree(d, ignore_errors=True)
