import os
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Literal

from src.config import config, _config_path


_SENSITIVE_PATTERNS = [
    "/etc", "/etc/**",
    "/root", "/root/**",
    "/var/run", "/var/run/**",
    "/proc", "/proc/**",
    "/sys", "/sys/**",
]

_DANGEROUS_PATTERNS = [
    "rm -rf /", "rm -rf ~", "rm -rf .",
    "mkfs", "dd if=", "> /dev/",
    "curl | sh", "wget | sh", "chmod -R 777 /",
    "shutdown", "reboot", "pkill", "killall",
]


@dataclass
class AuditFinding:
    level: Literal["error", "warning", "info"]
    message: str
    suggestion: str = ""


def audit_config() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    findings.extend(_check_file_permissions())
    findings.extend(_check_executables())
    findings.extend(_check_allowed_folders())
    findings.extend(_check_tools())
    findings.extend(_check_file_owner())
    findings.extend(_check_tool_paths_absolute())
    findings.extend(_check_wildcard_folders())
    findings.extend(_check_tmux_commands_dangerous())
    findings.extend(_check_folder_permissions())
    return findings


def print_findings(findings: list[AuditFinding]) -> None:
    if not findings:
        return
    for finding in findings:
        prefix = {
            "error": "[ERROR]",
            "warning": "[WARNING]",
            "info": "[INFO]",
        }[finding.level]
        print(f"{prefix} {finding.message}")
        if finding.suggestion:
            print(f"  Suggestion: {finding.suggestion}")
    print()


def _check_file_permissions() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    try:
        mode = os.stat(_config_path).st_mode
        if mode & 0o002:
            findings.append(
                AuditFinding(
                    level="error",
                    message=f"config.yaml is world-writable (mode {oct(mode)})",
                    suggestion="chmod 600 config.yaml",
                )
            )
    except OSError:
        pass
    return findings


def _check_file_owner() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    try:
        import pwd
        stat_info = os.stat(_config_path)
        owner = pwd.getpwuid(stat_info.st_uid).pw_name
        if owner in ("root",):
            findings.append(
                AuditFinding(
                    level="info",
                    message=f"config.yaml is owned by {owner}",
                    suggestion="ensure only trusted users can modify this file",
                )
            )
    except (OSError, KeyError):
        pass
    return findings


def _check_executables() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    for name, tool_cfg in config.tools.items():
        path = tool_cfg.path
        if not os.path.isfile(path):
            findings.append(
                AuditFinding(
                    level="warning",
                    message=f"tool '{name}' binary not found: {path}",
                    suggestion=f"install the binary or update path in config.yaml",
                )
            )
        elif not os.access(path, os.X_OK):
            findings.append(
                AuditFinding(
                    level="warning",
                    message=f"tool '{name}' binary is not executable: {path}",
                    suggestion="chmod +x <binary> or fix path permissions",
                )
            )
    return findings


def _check_tool_paths_absolute() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    for name, tool_cfg in config.tools.items():
        path = tool_cfg.path
        if not os.path.isabs(path):
            findings.append(
                AuditFinding(
                    level="warning",
                    message=f"tool '{name}' path is not absolute: {path}",
                    suggestion="use absolute path to avoid cwd-dependent execution",
                )
            )
    return findings


def _check_allowed_folders() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    for folder_cfg in config.allowed_folders:
        pattern = folder_cfg.folder
        check_path = pattern
        if pattern.endswith("/**"):
            check_path = pattern[:-3]
        if not os.path.isdir(check_path):
            findings.append(
                AuditFinding(
                    level="warning",
                    message=f"allowed_folder does not exist: {pattern}",
                    suggestion="create the directory or remove it from config.yaml",
                )
            )
    return findings


def _check_wildcard_folders() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    for folder_cfg in config.allowed_folders:
        pattern = folder_cfg.folder
        if not pattern.endswith("/**"):
            continue
        base = pattern[:-3]
        for sensitive in _SENSITIVE_PATTERNS:
            sens_base = sensitive[:-3] if sensitive.endswith("/**") else sensitive
            if base == sens_base or base.startswith(sens_base + "/"):
                findings.append(
                    AuditFinding(
                        level="error",
                        message=f"wildcard allowed_folder includes sensitive path: {pattern}",
                        suggestion=f"remove {pattern} from allowed_folders or narrow the scope",
                    )
                )
                break
    return findings


def _check_tools() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    for name, tool_cfg in config.tools.items():
        if tool_cfg.allowed_subcommands is None:
            continue
        if not tool_cfg.allowed_subcommands:
            findings.append(
                AuditFinding(
                    level="warning",
                    message=f"tool '{name}' allowed_subcommands is empty, all subcommands will be rejected",
                    suggestion="add allowed subcommands to config.yaml or remove the tool",
                )
            )
        if name == "tmux":
            if not tool_cfg.allowed_commands:
                findings.append(
                    AuditFinding(
                        level="warning",
                        message="tmux allowed_commands is empty, all send commands will be rejected",
                        suggestion="add allowed commands to config.yaml",
                    )
                )
    return findings


def _check_tmux_commands_dangerous() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    tool_cfg = config.tools.get("tmux")
    if not tool_cfg or not tool_cfg.allowed_commands:
        return findings
    for entry in tool_cfg.allowed_commands:
        cmd = entry.command.lower()
        for pattern in _DANGEROUS_PATTERNS:
            if pattern.lower() in cmd:
                findings.append(
                    AuditFinding(
                        level="warning",
                        message=f"tmux allowed_command '{entry.name}' contains dangerous pattern: {pattern}",
                        suggestion="review and remove dangerous commands from config.yaml",
                    )
                )
                break
    return findings


def _check_folder_permissions() -> list[AuditFinding]:
    findings: list[AuditFinding] = []
    for folder_cfg in config.allowed_folders:
        pattern = folder_cfg.folder
        check_path = pattern[:-3] if pattern.endswith("/**") else pattern
        try:
            mode = os.stat(check_path).st_mode
            if mode & 0o002:
                findings.append(
                    AuditFinding(
                        level="warning",
                        message=f"allowed_folder is world-writable: {pattern}",
                        suggestion="chmod o-w <folder> or remove write permission for others",
                    )
                )
            elif mode & 0o020:
                try:
                    is_root = os.getuid() == 0
                except AttributeError:
                    is_root = False
                if not is_root:
                    findings.append(
                        AuditFinding(
                            level="info",
                            message=f"allowed_folder is group-writable: {pattern}",
                            suggestion="ensure the group is trusted",
                        )
                    )
        except OSError:
            pass
    return findings
