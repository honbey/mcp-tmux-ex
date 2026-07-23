# AGENTS.md

## Project

`mcp-mytools` — 基于 FastMCP 的自定义 MCP server，在 `allowed_folders` 白名单内执行受限命令。入口：`src/server.py:run()` 或 `main.py`。

## Commands

```bash
# 运行（首次运行若无 config.yaml 会从 config.example.yaml 生成）
uv run python main.py

# 测试
uv run pytest                           # 全量
uv run pytest tests/test_server.py -k podman -v  # 单文件/关键词

# 类型检查
npx pyright

# 构建独立二进制
pyinstaller --onefile --name mcp-mytools --add-data "config.example.yaml:." --collect-all fastmcp main.py
```

## Config

- `config.yaml` — 用户实际编辑的配置文件，gitignored。
- `config.example.yaml` — 配置说明/示例，tracked in git，展示所有可配项及格式。
- 首次运行时，若 `config.yaml` 不存在，代码会自动从 `config.example.yaml` 复制一份作为初始化。
- 日常修改直接改 `config.yaml`，不需要同步回 example。example 只在你新增/调整配置项时作为参考更新。

## Security Model

- 所有工具命令通过 `allowed_subcommands` 白名单控制。
- `git pull` 受 `allowed_branches` 限制。
- 启动时执行 `config_audit`，若有发现则交互确认（非交互模式跳过）。
- `git diff` 强制 `--stat`，只返回改动统计，不暴露文件内容。

## Testing

- `pytest.ini_options`: `testpaths=["tests"]`, `asyncio_mode="auto"`, integration marker。
- `tests/conftest.py` 提供 `mock_subprocess_run`、`allowed_tmp_path`、`temp_git_repo` fixtures。
- 集成测试（`@pytest.mark.integration`）需要真实二进制：`tmux`、`podman`、`git`。
- `tests/test_tmux.py` 包含真实 tmux 集成测试，需要 tmux server 运行。

## Build / Artifacts

- 构建命令：`pyinstaller --onefile --name mcp-mytools --add-data "config.example.yaml:." --collect-all fastmcp main.py`
- 输出目录：`build/`、`dist/`，均 gitignored。
- 打包后首次运行在 exe 同目录生成 `config.yaml`。

## Git Workflow

- `main`：稳定分支，合入前需测试通过。
- `dev`：功能分支，开发完成后 squash merge 到 main。
- Commit 格式：`type: description`，type 包括 `feat`、`fix`、`chore`。

## Quirks

- `config` 模块在导入时即加载配置（`config = Config.load(_config_path)`），修改配置后需要重新启动进程才能生效。
- `podman-compose` 的镜像由 compose 文件自行管理，MCP 不干预。
- `tmux send` 可执行 `allowed_commands` 中配置的任意命令，安全由用户负责。
