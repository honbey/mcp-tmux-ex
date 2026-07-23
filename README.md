# mcp-mytools

基于 [FastMCP](https://github.com/PrefectHQ/fastmcp) 的自定义 MCP server，在 `allowed_folders` 白名单内执行受限命令。

## Features

- 命令白名单（`allowed_subcommands`）
- 路径白名单（`allowed_folders`，支持 `/**` 递归）
- 分支白名单（`allowed_branches`，用于 git pull）
- 启动时配置审计（`config_audit`）+ 交互确认
- 可构建为独立二进制（PyInstaller）

## Quick start

```bash
git clone <repo-url>
cd mcp-mytools
cp config.example.yaml config.yaml   # 编辑配置，见下方 Configuration
uv run python main.py
# Optional
pyinstaller --onefile --name mcp-mytools --add-data "config.example.yaml:." --collect-all fastmcp main.py
./dist/mcp-mytools
```

## Configuration

`config.yaml` 是实际生效的配置文件（gitignored）。`config.example.yaml` 是配置说明/示例，展示所有可配项及格式。

```yaml
server:
  name: mcp-mytools
  transport: http          # stdio / http / sse / streamable-http
  host: 127.0.0.1
  port: 8000

tools:
  ls:
    path: /bin/ls
    description: "List directory contents"
    default_args: ["-la"]

  git:
    path: /usr/bin/git
    allowed_subcommands: [status, diff, log, branch, shortlog, show, pull]
    allowed_branches: [main, master]

  podman:
    path: /usr/bin/podman
    allowed_subcommands: [ps, run, start, stop]
    allowed_images:
      - name: nginx_latest
        image: docker.io/library/nginx:latest

  podman-compose:
    path: /usr/bin/podman-compose
    allowed_subcommands: [up, down, start, stop]

  tmux:
    path: /usr/bin/tmux
    allowed_commands:
      - name: echo_test
        command: echo hello

allowed_folders:
  - name: project
    folder: /workspace/project/**

execution:
  timeout_seconds: 30
  max_output_bytes: 10240
```

关键配置项：

- `allowed_folders` — 全局路径白名单，支持 `/**` 表示递归。`name` 可在 MCP 工具中直接用。
- `allowed_subcommands` — 每个工具允许执行的子命令列表。
- `allowed_branches` — git pull 允许拉取的分支。
- `allowed_commands` — tmux send 允许执行的命令。

## Available MCP tools

| Tool | Subcommands | Key params |
|------|-------------|------------|
| `list_folder` | — | `path` |
| `list_allowed_folders` | — | — |
| `git_command` | status, diff, log, branch, shortlog, show, pull | `path`, `branch` |
| `podman_command` | ps, run, start, stop | `image`, `name`, `all` |
| `podman_compose_command` | up, down, start, stop | `path`, `detached`, `timeout` |
| `tmux_command` | create, send, ctrl_c, kill, list, create_window, kill_window, list_window, capture | `name`, `path`, `command`, `window`, `lines` |

## Security model

- `config.yaml` 文件本身以及配置的安全性由用户负责。
- 所有命令通过白名单控制，未在 `allowed_subcommands` 中的子命令直接拒绝。
- 启动时执行 `config_audit`，检查文件权限、可执行文件、敏感配置等，若有发现会提示确认（非交互模式跳过）。

## Testing

```bash
uv run pytest                           # 全量
uv run pytest tests/test_server.py -k podman -v  # 单文件/关键词
npx pyright                            # 类型检查
```

集成测试（`@pytest.mark.integration`）需要真实二进制：`tmux`、`podman`、`git`。

## License

MIT
