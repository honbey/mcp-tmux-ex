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
        meipass = Path(sys._MEIPASS)  # pyright: ignore[reportAttributeAccessIssue]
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
class ToolCommandConfig:
    name: str
    command: str


@dataclass
class FolderConfig:
    name: str
    folder: str


@dataclass
class CommandConfig:
    path: str
    description: str
    default_args: list[str]
    allowed_subcommands: list[str] | None = None
    allowed_commands: list[ToolCommandConfig] | None = None
    allowed_branches: list[str] | None = None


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
    tools: dict[str, CommandConfig]
    allowed_folders: list[FolderConfig]
    execution: ExecutionConfig

    @classmethod
    def load(cls, path: str) -> "Config":
        with open(path, "r", encoding="utf-8") as f:
            raw: dict[str, Any] = yaml.safe_load(f)

        server = ServerConfig(**raw["server"])
        execution = ExecutionConfig(**raw["execution"])

        tools: dict[str, CommandConfig] = {}
        for name, cfg in raw["tools"].items():
            tool_cfg = CommandConfig(
                path=cfg["path"],
                description=cfg.get("description", ""),
                default_args=cfg.get("default_args", []),
                allowed_subcommands=cfg.get("allowed_subcommands"),
                allowed_branches=cfg.get("allowed_branches"),
            )
            allowed_commands_raw = cfg.get("allowed_commands")
            if allowed_commands_raw:
                tool_cfg.allowed_commands = [
                    ToolCommandConfig(name=entry["name"], command=entry["command"])
                    for entry in allowed_commands_raw
                ]
            tools[name] = tool_cfg

        allowed_folders: list[FolderConfig] = []
        for entry in raw["allowed_folders"]:
            if isinstance(entry, dict):
                allowed_folders.append(
                    FolderConfig(name=entry["name"], folder=entry["folder"])
                )
            else:
                allowed_folders.append(FolderConfig(name=entry, folder=entry))

        return cls(
            server=server,
            tools=tools,
            allowed_folders=allowed_folders,
            execution=execution,
        )

    def is_command_allowed(self, command: str) -> bool:
        return command in self.tools

    def get_command_config(self, command: str) -> CommandConfig | None:
        return self.tools.get(command)

    def is_path_allowed(self, path: str) -> bool:
        real = Path(path).resolve().as_posix()
        for fc in self.allowed_folders:
            if _match_allowed_folder(real, fc.folder):
                return True
        return False

    def is_command_executable(self, command: str) -> bool:
        cmd_config = self.get_command_config(command)
        if cmd_config is None:
            return False
        return os.path.isfile(cmd_config.path) and os.access(cmd_config.path, os.X_OK)

    def get_tool_allowed_commands(self, tool: str) -> list[ToolCommandConfig] | None:
        cfg = self.tools.get(tool)
        return cfg.allowed_commands if cfg else None

    def get_tool_allowed_branches(self, tool: str) -> list[str] | None:
        cfg = self.tools.get(tool)
        return cfg.allowed_branches if cfg else None

    def resolve_folder(self, name: str) -> str | None:
        for fc in self.allowed_folders:
            if fc.name == name:
                return fc.folder
        return None


_config_path = _find_config_path()
config = Config.load(_config_path)

