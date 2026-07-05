def format_ls_output(raw: str, path: str) -> str:
    lines = raw.strip().split("\n")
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
    result += "```\n"
    result += raw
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


def format_git_output(subcommand: str, raw: str, path: str) -> str:
    result = f"## git {subcommand} {path}\n\n"

    if subcommand == "log":
        entries = _parse_git_log(raw)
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
        entries = _parse_git_status(raw)
        if entries:
            result += "| Status | File |\n"
            result += "|--------|------|\n"
            for entry in entries:
                result += f"| {entry['status']} | {entry['file']} |\n"
        else:
            result += "```\n"
            result += raw
            result += "\n```\n"

    elif subcommand == "diff":
        stats = _parse_git_diff_stats(raw)
        if stats:
            result += "| File | Additions | Deletions |\n"
            result += "|------|-----------|-----------|\n"
            for stat in stats:
                result += (
                    f"| {stat['file']} | {stat['additions']} | {stat['deletions']} |\n"
                )
        else:
            result += "```\n"
            result += raw
            result += "\n```\n"

    elif subcommand == "branch":
        branches = _parse_git_branch(raw)
        if branches:
            result += "| Branch | Current |\n"
            result += "|--------|---------|\n"
            for b in branches:
                marker = "✓" if b["current"] == "True" else ""
                result += f"| {b['name']} | {marker} |\n"
        else:
            result += "_no branches_\n"

    elif subcommand == "shortlog":
        entries = _parse_git_shortlog(raw)
        if entries:
            result += "| Commits | Author |\n"
            result += "|---------|--------|\n"
            for entry in entries[:10]:
                result += f"| {entry['count']} | {entry['author']} |\n"
        else:
            result += "_no commits_\n"

    else:
        result += "```\n"
        result += raw
        result += "\n```\n"

    return result
