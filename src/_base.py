import os
import re
from pathlib import Path

from .config import config

_SESSION_RE = re.compile(r"^[a-zA-Z0-9][a-zA-Z0-9_.-]*$")
_IMAGE_RE = re.compile(r"^[a-zA-Z0-9][a-zA-Z0-9./:_-]*$")
_NAME_RE = re.compile(r"^[a-zA-Z0-9][a-zA-Z0-9._-]*$")


class CommandExecutionError(Exception):
    pass


def _is_safe_identifier(value: str, allowed_re: re.Pattern) -> bool:
    if not value or ".." in value:
        return False
    return bool(allowed_re.match(value))


def _validate_path(path: str) -> str:
    # Try to resolve as a named folder first
    resolved = config.resolve_folder(path)
    if resolved is not None:
        if resolved.endswith("/**"):
            base = resolved[:-3]
            real = os.path.realpath(base)
        else:
            real = os.path.realpath(resolved)
        if not config.is_path_allowed(real):
            raise CommandExecutionError(f"Path not allowed: {path}")
        return real
    # Fallback to direct path validation
    real = os.path.realpath(path)
    if not config.is_path_allowed(real):
        raise CommandExecutionError(f"Path not allowed: {path}")
    return real


def _truncate_output(output: str) -> str:
    max_bytes = config.execution.max_output_bytes
    encoded = output.encode("utf-8")
    if len(encoded) > max_bytes:
        truncated = encoded[:max_bytes].decode("utf-8", errors="replace")
        return truncated + "\n... [output truncated]\n"
    return output
