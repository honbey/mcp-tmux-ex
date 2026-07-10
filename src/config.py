import os
import shutil
import sys
from dataclasses import dataclass
from pathlib import Path
from fnmatch import fnmatch
from typing import Any, Literal

import yaml


def _match_allowed_folder(real_path: str, pattern: str) -> bool:
    if real_path == pattern:
        return True
    if pattern.endswith("/**"):
        prefix = pattern[:-3]
        if real_path == prefix or real_path.startswith(prefix + "/"):
            return True
    return fnmatch(real_path, pattern)


def _find_config_path() -> str:
    cwd_config = Path.cwd() / "config.yaml"
    if cwd_config.is_file():
        return str(cwd_config)

    if getattr(sys, "frozen", False):
        exe_dir = Path(sys.executable).parent
        meipass = Path(sys._MEIPASS)
    else:
        exe_dir = Path(__file__).resolve().parent.parent
        meipass = exe_dir

    exe_config = exe_dir / "config.yaml"
    if exe_config.is_file():
        return str(exe_config)

    example_path = meipass / "config.example.yaml"
    if example_path.is_file():
        exe_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(example_path, exe_config)
        return str(exe_config)

    raise FileNotFoundError(
        "config.yaml not found and no config.example.yaml to generate from"
    )


@dataclass
class CommandConfig:
    path: str
    description: str
    default_args: list[str]
    allowed_subcommands: list[str] | None = None


@dataclass
class ExecutionConfig:
    timeout_seconds: int
    max_output_bytes: int


@dataclass
class ServerConfig:
    name: str
    transport: Literal["stdio", "http", "sse", "streamable-http"]
    host: str
    port: int


@dataclass
class Config:
    server: ServerConfig
    allowed_commands: dict[str, CommandConfig]
    allowed_folders: list[str]
    execution: ExecutionConfig

    @classmethod
    def load(cls, path: str) -> "Config":
        with open(path, "r", encoding="utf-8") as f:
            raw: dict[str, Any] = yaml.safe_load(f)

        server = ServerConfig(**raw["server"])
        execution = ExecutionConfig(**raw["execution"])

        allowed_commands: dict[str, CommandConfig] = {}
        for cmd, cfg in raw["allowed_commands"].items():
            allowed_commands[cmd] = CommandConfig(**cfg)

        allowed_folders = raw["allowed_folders"]

        return cls(
            server=server,
            allowed_commands=allowed_commands,
            allowed_folders=allowed_folders,
            execution=execution,
        )

    def is_command_allowed(self, command: str) -> bool:
        return command in self.allowed_commands

    def get_command_config(self, command: str) -> CommandConfig | None:
        return self.allowed_commands.get(command)

    def is_path_allowed(self, path: str) -> bool:
        real = Path(path).resolve().as_posix()
        for pattern in self.allowed_folders:
            if _match_allowed_folder(real, pattern):
                return True
        return False

    def is_command_executable(self, command: str) -> bool:
        cmd_config = self.get_command_config(command)
        if cmd_config is None:
            return False
        return os.path.isfile(cmd_config.path) and os.access(cmd_config.path, os.X_OK)


_config_path = _find_config_path()
config = Config.load(_config_path)
