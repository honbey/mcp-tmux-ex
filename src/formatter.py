def format_ls_output(output: str, returncode: int, path: str) -> str:
    lines = output.strip().split("\n")
    dirs = 0
    files = 0
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith("total"):
            continue
        parts = stripped.split(None, 8)
        if len(parts) < 9:
            continue
        filename = parts[8]
        if filename in (".", ".."):
            continue
        if parts[0].startswith("d"):
            dirs += 1
        else:
            files += 1

    result = f"## ls {path}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
    result += "```\n"
    result += output
    result += "\n```\n\n"
    result += f"> {dirs} dirs · {files} files\n"
    return result


def _parse_git_log(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    current: dict[str, str] = {}
    for line in raw.split("\n"):
        if line.startswith("commit "):
            if current:
                entries.append(current)
            current = {"hash": line[7:14], "author": "", "date": "", "message": ""}
        elif line.startswith("Author:"):
            current["author"] = line[8:].strip()
        elif line.startswith("Date:"):
            current["date"] = line[5:].strip()
        elif line.startswith("    ") and current:
            current["message"] = line.strip()
            entries.append(current)
            current = {}
    if current:
        entries.append(current)
    return entries[:10]


def _parse_git_status(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    for line in raw.split("\n"):
        line = line.strip()
        if not line:
            continue
        if line.startswith("On branch"):
            continue
        if line.startswith("Changes to be committed"):
            continue
        if line.startswith("Changes not staged for commit"):
            continue
        if line.startswith("Untracked files"):
            continue
        if line.startswith("no changes added"):
            continue
        if line.startswith("("):
            continue
        if ":" in line:
            parts = line.split(":", 1)
            status = parts[0].strip()
            filepath = parts[1].strip()
            if status and filepath:
                entries.append({"status": status, "file": filepath})
    return entries


def _parse_git_diff_stats(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    for line in raw.split("\n"):
        if " | " in line and ("+" in line or "-" in line):
            parts = line.split(" | ", 1)
            filepath = parts[0].strip()
            stats = parts[1].strip()
            additions = stats.count("+")
            deletions = stats.count("-")
            entries.append(
                {
                    "file": filepath,
                    "additions": str(additions),
                    "deletions": str(deletions),
                }
            )
    return entries


def _parse_git_branch(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    for line in raw.split("\n"):
        line = line.strip()
        if not line:
            continue
        current = line.startswith("*")
        name = line.lstrip("* ").strip()
        entries.append({"name": name, "current": str(current)})
    return entries


def _parse_git_shortlog(raw: str) -> list[dict[str, str]]:
    entries: list[dict[str, str]] = []
    for line in raw.split("\n"):
        line = line.strip()
        if not line:
            continue
        parts = line.split("\t", 1)
        if len(parts) == 2:
            entries.append({"count": parts[0].strip(), "author": parts[1].strip()})
    return entries


def format_git_output(subcommand: str, output: str, returncode: int, path: str) -> str:
    result = f"## git {subcommand} {path}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"

    if subcommand == "log":
        entries = _parse_git_log(output)
        if not entries:
            result += "_no commits_\n"
        else:
            result += "| Hash | Author | Date | Message |\n"
            result += "|------|--------|------|---------|\n"
            for entry in entries[:10]:
                msg = entry.get("message", "")
                author = entry.get("author", "")
                date = entry.get("date", "")
                result += f"| {entry.get('hash', '')} | {author} | {date} | {msg} |\n"
            if len(entries) > 10:
                result += f"\n> {len(entries)} commits total, showing last 10\n"

    elif subcommand == "status":
        entries = _parse_git_status(output)
        if entries:
            result += "| Status | File |\n"
            result += "|--------|------|\n"
            for entry in entries:
                result += f"| {entry['status']} | {entry['file']} |\n"
        else:
            result += "```\n"
            result += output
            result += "\n```\n"

    elif subcommand == "diff":
        stats = _parse_git_diff_stats(output)
        if stats:
            result += "| File | Additions | Deletions |\n"
            result += "|------|-----------|-----------|\n"
            for stat in stats:
                result += (
                    f"| {stat['file']} | {stat['additions']} | {stat['deletions']} |\n"
                )
        else:
            result += "```\n"
            result += output
            result += "\n```\n"

    elif subcommand == "branch":
        branches = _parse_git_branch(output)
        if branches:
            result += "| Branch | Current |\n"
            result += "|--------|---------|\n"
            for b in branches:
                marker = "✓" if b["current"] == "True" else ""
                result += f"| {b['name']} | {marker} |\n"
        else:
            result += "_no branches_\n"

    elif subcommand == "shortlog":
        entries = _parse_git_shortlog(output)
        if entries:
            result += "| Commits | Author |\n"
            result += "|---------|--------|\n"
            for entry in entries[:10]:
                result += f"| {entry['count']} | {entry['author']} |\n"
        else:
            result += "_no commits_\n"

    elif subcommand == "pull":
        result += "```\n"
        result += output
        result += "\n```\n"

    return result


def _parse_podman_ps(raw: str) -> list[dict[str, str]]:
    lines = raw.strip().split("\n")
    entries: list[dict[str, str]] = []
    header_idx = None
    header_names = [
        "CONTAINER ID",
        "IMAGE",
        "COMMAND",
        "CREATED",
        "STATUS",
        "PORTS",
        "NAMES",
    ]

    for i, line in enumerate(lines):
        if line.startswith("CONTAINER ID"):
            header_idx = i
            break

    if header_idx is None:
        return entries

    header = lines[header_idx]
    col_starts: list[int] = []
    for name in header_names:
        pos = header.find(name)
        if pos >= 0:
            col_starts.append(pos)

    col_names = ["ID", "Image", "Command", "Created", "Status", "Ports", "Names"]
    for line in lines[header_idx + 1 :]:
        if not line.strip():
            continue
        entry: dict[str, str] = {}
        for i, col_name in enumerate(col_names):
            start = col_starts[i]
            end = col_starts[i + 1] if i + 1 < len(col_starts) else len(line)
            entry[col_name] = line[start:end].strip()
        entries.append(entry)

    return entries


def format_podman_output(subcommand: str, output: str, returncode: int) -> str:
    result = f"## podman {subcommand}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"

    if subcommand == "ps":
        entries = _parse_podman_ps(output)
        if not entries:
            result += "_no containers_\n"
        else:
            col_names = ["ID", "Image", "Command", "Created", "Status", "Ports", "Names"]
            widths = {col: len(col) for col in col_names}
            for entry in entries:
                for col in col_names:
                    widths[col] = max(widths[col], len(entry.get(col, "")))

            def _cell(value: str, width: int) -> str:
                return f" {value} " + " " * (width - len(value))

            result += "|" + "|".join(_cell(col, widths[col]) for col in col_names) + "|\n"
            result += "|" + "|".join("-" * (widths[col] + 2) for col in col_names) + "|\n"
            for entry in entries:
                result += (
                    "|"
                    + "|".join(
                        _cell(entry.get(col, ""), widths[col]) for col in col_names
                    )
                    + "|\n"
                )
    else:
        result += "```\n"
        result += output
        result += "\n```\n"

    return result


def format_podman_compose_output(subcommand: str, output: str, returncode: int, path: str) -> str:
    result = f"## podman-compose {subcommand} {path}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
    result += "```\n"
    result += output
    result += "\n```\n"
    return result


def format_cmake_output(output: str, returncode: int, path: str) -> str:
    result = f"## cmake {path}\n\n"
    if returncode == 0:
        result += "- Execution status: [✓ Success]\n"
    else:
        result += f"- Execution status: [✗ Failed] Return code: {returncode}\n"
    result += "```\n"
    result += output
    result += "\n```\n"
    return result
