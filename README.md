# mcp-tmux-ex

用 Rust 写的 MCP server：把 `config.yml` 里**逐条声明**的命令，翻译成 argv 精确的 shell 行，在专用 tmux 会话中执行，并取回受控大小的输出。

它不是通用 shell，也不是沙箱——它是**能力收口**：AI 只能执行你在配置里写下的命令；raw 入口默认关闭，只有显式开启后才会放开整条 shell 命令。

## 为什么是 tmux

- 命令的寿命长于 MCP 进程：`podman pull` 跑着，MCP 可以重启。
- 天然支持异步：`wait=false` 立即返回，之后 `poll`。
- 一个会话、每个命令一个窗口，输出可人工 `tmux -L mcp-tmux-ex attach` 复查。

## 构建与运行

```bash
cargo build --release
cp config.example.yml config.yml            # 与二进制同目录，或 -c 指定
./target/release/mcp-tmux-ex -c config.yml --check-config   # 只校验并打印摘要
./target/release/mcp-tmux-ex -c config.yml                  # http，默认 127.0.0.1:8000/mcp
```

首次运行不会自动生成配置：找不到 `config.yml` 直接报错并提示 `-c`。

## 预编译二进制

GitHub Release 提供 `x86_64-unknown-linux-musl`（全静态）和 `x86_64-unknown-linux-gnu` 两种包：

```bash
TAG=v0.2.0
REPO=<owner>/mcp-tmux-ex
TARGET=x86_64-unknown-linux-musl
mkdir -p /tmp/mcp-tmux-ex-release
gh release download "$TAG" -R "$REPO" -D /tmp/mcp-tmux-ex-release
(cd /tmp/mcp-tmux-ex-release && sha256sum -c SHA256SUMS)
gh attestation verify \
  "/tmp/mcp-tmux-ex-release/mcp-tmux-ex-${TAG}-${TARGET}.tar.gz" -R "$REPO"
tar -xzf "/tmp/mcp-tmux-ex-release/mcp-tmux-ex-${TAG}-${TARGET}.tar.gz" -C /tmp/mcp-tmux-ex-release
```

包内含二进制、`README.md`、`DESIGN.md`、`config.example.yml`、`LICENSE` 和 `BUILD-INFO`（源码提交、workflow run、`rustc -vV`）。`SHA256SUMS` 与 attestation 从首个按当前流程发布的版本开始提供；发布与部署校验流程见 `RELEASING.md`。

## 配置要点

完整示例见 `config.example.yml`，设计说明见 `DESIGN.md`。

```yaml
groups:
  containers:
    - {name: app-one, image: docker.io/acme/app-one, tag: latest}

commands:
  - name: image_pull
    program: /usr/bin/podman
    args: ["pull", "${name.image}:${name.tag}"]
    params:
      name: {group: containers}
    timeout_seconds: 600
```

- **白名单粒度是"命令模板"**：`podman` 模板只接受编译期 allowlist 中的叶子子命令（`pull`/`logs`/`inspect`/`ps`/`images` 等）；子命令必须是 `args[0]` 的字面量，任何全局 flag 或占位符出现在它之前都会被拒绝。`run/create/exec/build/start` 以及 `compose`/`kube` 等未列出的子命令都不可用。
- **参数不进入 shell 解析**：先按 `group`/`enum`/`match`/`integer` 校验，再逐元素单引号转义，注入面为零。
- **值组**：`${name}` 取条目名，`${name.unit}` 取派生字段（默认 `<name>.service`），`${name.<任意字段>}` 取条目里的自定义字段。同一组可被多个模板复用；一个参数也可以跨多个组取值（`groups: [a, b]`），条目名在所有组之间必须唯一，且一个模板最多有一个组参数。
- **默认值**：参数可以省略，由 `default:` 补上；默认值里只能引用模板的组参数（如 `default: "${name.tag}"`），不能引用其他参数或自身；不含占位符的默认值在加载期就按 normalize/enum/type/match/max_len 检查。
- **归一化**：可选 `strip_suffix:.service` / `lowercase` / `trim`；例如配上 `strip_suffix:.service` 后，传 `app-one` 或 `app-one.service` 都能匹配。
- **校验器**：`validators: [tag_increasing]` 挂在**版本参数**上（不是组参数），基线取同模板中唯一组参数所选中条目的 `tag`，拒绝更旧的值；非数字 tag（`latest`/`main`）跳过比较，相等放行。
- **状态文件**：`state.path` 是可选的键值文件（相对路径按 `config.yml` 所在目录解析），只通过 `state_*` 工具读写，不参与参数渲染；写入先落盘再更新内存，文件 `0600`、目录创建时 `0700`、拒绝符号链接和非运行用户所有，原子替换；坏文件在启动/重载时直接拒绝。
- **raw 模式**：`run_raw` 始终在工具列表里；`raw.enabled: false` 时调用直接返回 `rejected`（stdio 只构建一次服务器，按启动配置裁剪工具会让重载失真）。开启后独占一个窗口：按 `;`/`&&`/`||`/`|` 切段检查首个非包装器 token（含 `-exec`/`-ok` 后的整段载荷），并按下述包装器自己的选项表跳过取值——`env -u FOO reboot`、`timeout -s KILL 5 reboot`、`exec -a x reboot`、`stdbuf -o L reboot`、`xargs -n 1 reboot` 都会被拦；`env -S 'reboot -f'` 的值会作为独立命令行再检查。词首 `#`（`;`/`&&`/`>` 等元字符之后同样算）、行尾 `\`/`|`/`&`/`;`/`>`/`<`、未闭合引号、空命令直接拒绝（都会吞掉完成标记或造成语法错误）。它拦不住 `base64 -d | sh`，这是操作者自负风险的口子。
- **加载期校验**：`type` 只能是 `string`/`integer`；`enum` 不能为空；`unit`/`tag`/`cwd`/`enum` 值不得含控制字符；`tmux.path`/`tmux.shell` 必须可执行；`tmux.env_passthrough` 不得覆盖 `PATH`/`SHELL`/`TERM`；同名条目不能同时出现在两个 group（`check_version` 只按名字查找）。

## MCP 工具

| 工具 | 说明 |
|---|---|
| `list_commands` | 列出所有模板（参数、合法取值、窗口、超时）、组条目字段（name/unit/tag/自定义）以及 raw/state 是否开启；参数省略时 `default` 生效，若默认值是模板表达式（如 `${name.tag}`）不要把它当值回传；配置热重载后立即反映 |
| `check_version` | 只读比较 candidate 与组里的 `tag`：`newer`/`same`/`older`/`floating`/`incomparable` |
| `run_command` | 执行一条模板；同模板串行，冲突返回 `busy` |
| `run_raw` | 执行原始命令（`raw.enabled` 关闭时返回 `rejected`） |
| `poll` | 取回异步调用的状态与输出尾部 |
| `cancel` | 向窗口发送 `C-c` |
| `state_list` / `state_get` | 只读：列出键（含大小）/ 读取一个值 |
| `state_set` / `state_delete` | 维护 `state.path` 指向的键值文件（键 `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}`，值 ≤ 8 KiB） |

工具描述和返回值里会出现 tmux 窗口名（便于人工排障），但没有任何创建/销毁/切换会话或窗口的参数。

输出默认上限 10000 个字符（`execution.max_output_chars`，按 Unicode 字符计，调用方只能调低），截断保留尾部并回报丢弃量。

**退出码**：`ok`/`failed` 一定带 `exit_code`；`timeout` 与发送失败不带该字段，原因见 `reason`。`systemctl --user restart` 这类无输出命令用 `exit_code == 0` 判断成功；`status == "running"` 时 `output` 是实时尾部，不代表没有输出。

## 安全模型

**保证**：命令集合封闭、参数不可注入、root 启动直接退出、配置被篡改可发现、每次状态变更（含拒绝/忙碌/取消）留一条审计。

**不保证**：命令本身的副作用、OS 级隔离（无 namespace/cgroup/seccomp）、跨模板并发的资源竞争、raw 的语义分析、tmux 历史完整。

配置侧的执行环境：

- 专用 tmux server（`-L mcp-tmux-ex -f /dev/null`），不加载 `~/.tmux.conf`，不并入你的会话。
- pane 固定为 `bash --noprofile --norc`；`SHELL` 被钉成 bash，宿主的 zsh 与 `.zshenv` 不参与。
- 环境白名单：`HOME`、`XDG_RUNTIME_DIR`、`DBUS_SESSION_BUS_ADDRESS`、`LANG`；`PATH` 由 `tmux.env_path` 决定；`BASH_ENV`、`LD_PRELOAD` 等一律剔除。
- 模板程序必须是 root 所有、group/other 不可写的绝对路径，且所在目录链不可被他人写入（sticky 目录除外）；加载时固定 canonical 路径，每次执行前复核该路径仍解析到自身（符号链接或目录组件被替换会拒绝）。配置文件必须属主为运行用户、非符号链接、group/other 不可写。

HTTP：

- 回环免鉴权（同机其他用户也能调用，多用户主机请跑在专用用户下）；非回环必须 `Authorization: Bearer`，token 来自 `server.auth.bearer_token_env` 或 `bearer_token_file`。
- 非回环且未配置 token → 拒绝启动。`X-Forwarded-For` 不被信任。
- 绑定 `0.0.0.0`/`::` 时必须给出 `server.allowed_hosts`（客户端用的 IP/主机名），否则拒绝加载——Host 白名单是防 DNS rebinding 的那道锁，不能关。
- `server.host` 接受 IP 或主机名（`localhost`）；token 比较为常量时间，且随配置重载轮换：改 token 文件后发 `SIGHUP` 即可生效（配置文本不变也会重新读取），无需重启。
- `server.name` 是 MCP 客户端在 `initialize` 中看到的服务器名，重载后对新会话生效。
- 默认拒绝任何带 `Origin` 头的请求（浏览器必发、MCP 客户端不发）；需要网页前端时用 `server.allowed_origins` 显式放行。

## 热重载

保存配置（300ms 防抖，文件名以 `-c` 为准）或发 `SIGHUP`。解析、校验、原子替换；任一步失败都**保留旧配置**，错误通过 `list_commands` 的 `config_warning` 暴露，内容未变化的重复事件被忽略（但仍会重新读取 bearer token）。`audit.*` 随重载生效；`server.transport/host/port/allowed_hosts/allowed_origins` 已固化在监听器里，改动会被拒绝并提示重启（不会出现"提示成功但仍监听旧地址"）。删除模板或关闭/改名 raw 窗口不会打断在飞任务：对应窗口等它跑完（最多 10 分钟）再关，清理使用旧的 tmux 配置。

## 审计

`$XDG_STATE_HOME/mcp-tmux-ex/audit.jsonl`（未设置时 `~/.local/state/...`，可用 `audit.path` 覆盖），一行一条：

```json
{"ts":"2026-12-04T10:12:33Z","id":"inv_...","command":"image_pull","params":{"name":"app-one"},
 "argv":["/usr/bin/podman","pull","docker.io/acme/app-one:latest"],"session":"mcp-tmux-ex",
 "window":"cmd-image_pull","result":"ok","exit":0,"ms":48211,"bytes":1834,
 "config":"sha256:...","peer":"127.0.0.1:54321"}
```

`result` 覆盖 `ok`/`failed`/`timeout`/`rejected`/`busy`/`cancelled`；`busy` 与 `cancelled` 单独落行，否则"反复撞锁"和"中断他人任务"在日志里不可见；拒绝记录也会带上目标窗口名。文件 `0600`（过宽会收紧）、目录创建时 `0700`；文件属主不是运行用户、或目录 group/other 可写且无 sticky 位时拒绝写入。

## 测试

```bash
cargo test              # 单元 + 配置校验 + 真实 tmux 端到端
cargo clippy --all-targets
```

`tests/tmux_flow.rs` 使用私有 socket 起真实 tmux，未安装 tmux 时自动跳过；`tests/reload.rs` 覆盖文件监听。少数用例需要 root（用于伪造 root 所有的系统二进制），非 root 时自动跳过。

## 已知限制

- invocation 表在内存中，且只保留最近 200 条 / 1 小时：MCP 重启或超期后 `poll` 返回 `not_found`，命令本身仍在 tmux 里跑，可人工 attach 查看。
- 命令名不允许 `.`（tmux 会把它当 pane 分隔符）。
- `allowed_folders` 不带 `/**` 的项只匹配该目录本身，子目录要显式写 `/**`。
