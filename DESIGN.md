# mcp-tmux-ex 设计

基于 rmcp（Rust）的 MCP server。**唯一职责**：把配置中声明的命令模板（或显式开启的原始命令），翻译成 argv 精确的命令，在宿主机的 tmux 常驻会话里执行，并取回受控大小的输出。

tmux 是执行载体（提供持久会话、异步轮询、中断能力）。agent 知道命令在 tmux 窗口中执行，也能在返回里看到窗口名，但**不能管理会话或窗口**——所有会话/窗口的创建、复用、销毁由 server 自己决定。

## 1. 目标与非目标

### 目标

- 只允许执行配置中逐条声明的命令模板；未声明的子命令、参数位置在物理上不可能出现。
- 参数来自配置定义的"值组"，可按类型/正则/枚举/具名校验函数约束。
- 保留一个显式开关的 raw 入口，用于"临时开放某条完整命令"而不必写模板。
- 在真实宿主机上运行，以普通用户身份，绝不 root。
- 配置热重载；改坏的配置被拒绝并保留旧配置。
- 每次调用留一条审计（结局与字段见 §10）。

### 非目标

- 模板路径不做通用 shell：不支持管道、重定向、多步组合（一次调用 = 一条命令）；唯一例外是显式开启的 raw 模式。
- 不向 agent 提供 tmux 会话/窗口管理 API（窗口名是只读信息，不是操作对象）。
- 不允许配置注入自定义校验逻辑（校验函数是编译期固定注册表）。
- 不实现远端 registry 查询、镜像 digest 比对。

## 2. 威胁模型

| 威胁 | 处置 |
|---|---|
| agent 执行任意 shell | 只接受模板名 + 结构化参数；参数不进入 shell 解析（先校验、后转义、逐元素拼装） |
| 参数注入（换行变成回车、引号逃逸） | 参数值拒绝 `\x00-\x1f\x7f`；每个 argv 元素单独单引号转义 |
| shell 的 alias/function 劫持 | 窗口用 `--noprofile --norc` 起 shell；程序一律绝对路径 |
| 命令敲进正在运行的程序（如 `vim`、交互式 prompt） | 命令↔窗口一对一 + 执行前从 `/proc/<pane_pid>/stat` 判断窗格 shell 是否为前台进程组，不向窗格输入探测字符 |
| 提权 | 启动即拒绝 root；内置黑名单含 sudo/su/doas/pkexec |
| 配置被他人篡改 | 配置必须属主 == 运行用户、非符号链接、非 group/other 可写；不满足则拒绝启动/拒绝重载 |
| 远程调用 | 非回环必须 bearer token；不信任 `X-Forwarded-For` |
| 上下文污染 | 输出按字符上限截断（默认 10000），保留尾部 |

### 2.1 保证与不保证

**保证**：命令集合封闭、参数不可注入、提权路径关闭、配置篡改可发现、每次调用留审计（对应上表）。

**不保证**

- 不保证被允许命令的副作用：`podman pull` 会占磁盘，`systemctl --user restart` 会中断服务。这些是"效果有界"，不是"无副作用"。
- 不隔离 OS 资源：没有 namespace / cgroup / seccomp，命令以运行用户的完整权限执行，能读写该用户能读写的一切。
- 不防资源耗尽与竞争：同模板串行，但跨模板并发没有内存/CPU 上限；两个命令同时写同一目录可能互相干扰。
- raw 模式无语义分析（细节见 §3.6）：`base64 -d | sh` 之类无法识别。
- 不保证 tmux 历史完整：scrollback 是内存态、按窗口、可被覆盖，只作排障参考；审计才是记录。

结论：这是**能力收口（capability gating）**，不是沙箱。安全边界由"配置是否可信 + 运行用户权限是否最小"决定，内核不兜底。

## 3. 核心模型

### 3.1 值组（groups）

一组具名条目。条目是"部署单元"，除 `name` 外可带任意派生字段，被多个模板共享引用。

```yaml
groups:
  containers:
    - {name: a, image: docker.io/acme/a, tag: latest}
    - {name: b, image: docker.io/acme/b, tag: main}
    - {name: c, image: docker.io/acme/c, tag: 1.2.3}
```

- 自动派生 `unit = <name>.service`，可用 `unit` 字段显式覆写。
- `tag` 是"当前部署版本"的基线：浮标 tag 原样用于 pull；语义版本 tag 用作 `check_version` 和 `tag_increasing` 的基线。它属于配置，只有操作者改。
- 需要跨会话记住的东西（已拉取的 tag、上次检查时间等）放在 `state.path` 指向的键值文件里，由 `state_*` 工具读写，而不是让 server 改写 `config.yml`。`tag_increasing` 不读这个文件：调用方想按"已拉取版本"判断，就用 `state_get` 自己取。

### 3.2 占位符

- `${name}` → 取参数值；`${name.unit}` → 取该组条目的字段。
- 一个组参数可以列多个组（`groups: [a, b]`）：条目名先在 `a` 再在 `b` 里查找，找不到才报错；`${name.<field>}` 要求所列组的每个条目都有该字段。
- 一个模板最多有一个组参数：它先解析，其他参数的 `default` 也只能引用它。
- 参数可省略并由 `default:` 补齐；默认值在组参数解析之后替换，只允许引用该组参数（因此 `default: "${name.tag}"` 可以直接取条目字段），省略后仍走同一套校验。`default` 里的 `${name.<field>}` 同样要求所列组的每个条目都有该字段；不含占位符的默认值在加载期就按 normalize/enum/type/match/max_len 检查。
- 占位符周围的字面量原样保留：`"docker.io/acme/${name}:${name.tag}"` 合法。
- 未声明的占位符、声明但未使用的参数，加载期报错。
- 选用 `${...}` 是因为它与 Go template（`{{.Config.Image}}`）和 shell 都不冲突。

### 3.3 模板（commands）

```yaml
commands:
  - name: image_pull
    description: |
      Pull the configured tag of a container image (floating tags only).
      耗时操作，可能数分钟；建议 wait=false 后 poll。拉取后需重启对应 unit 才生效。
    program: /usr/bin/podman
    args: ["pull", "${name.image}:${name.tag}"]
    params:
      name: {group: containers}
    timeout_seconds: 600
    cwd: ""                 # 可选，默认 = 二进制目录
```

### 3.4 参数校验顺序（固定）

1. **归一化**：`strip_suffix:<s>` / `lowercase` / `trim`（只允许这三个内置动作）。
2. **类型/来源校验**：`group`/`groups` 成员、`enum`、`match`（正则 `is_match`；要全串匹配需自己写 `\A...\z`）、`max_len`、`integer` 的 `min`/`max`。省略的参数先用 `default` 补齐再走这一步。
3. **具名校验函数**（`validators`，编译期注册表）：v1 仅 `tag_increasing`。
4. **渲染**：替换占位符 → 逐元素单引号转义 → 拼接。

归一化必须在组校验之前，否则 `A.service` 无法匹配 `A`。

### 3.5 校验函数注册表

- 配置只能引用名字，不能定义逻辑；未知名字 → 加载失败（不静默跳过）。
- v1：`tag_increasing`
  - 挂在**版本参数**上（不挂在组参数上）；该模板必须有且仅有一个组参数，由它选出条目。
  - 基线 = 被选中条目的 `tag` 字段；条目没有 `tag` 时跳过检查。
  - 可选 `v` 前缀；按 `.` 拆数字逐位比较，缺位补 0；相等或更新都放行；`-` 后缀不参与比较（`13.3.2-slim` 按 `13.3.2` 排序）。
  - 非数字 tag（`latest`/`main`/`stable`/`master`）跳过单调检查；`check_version` 会把"当前 tag 本身不是数字"报成 `floating`，把"仅 candidate 不是数字"报成 `incomparable`。

### 3.6 原始命令模式（raw）

给"不想写模板、临时开放某条完整命令"的场景留的口子。它不是模板，不走占位符、不做参数校验，**只能靠配置开关 + 内置硬拒 + 审计**兜底。

```yaml
raw:
  enabled: false          # 默认关闭；关闭时 run_raw 仍然注册，但每次调用都返回 rejected
  timeout_seconds: 60
  window: cmd-raw         # 专用窗口
```

- 入口：`run_raw(command: string)`，整条字符串原样交给 shell。
- 硬拒仍生效：按 `;` `&&` `||` `|` 切分后取每段首个 token，basename 命中内置黑名单即拒绝（`foo; reboot`、`x && sudo y`、`reboot -f` 都能拦）。`env`/`timeout`/`nice`/`stdbuf`/`exec`/`xargs`/`busybox` 等包装器会继续向内解析，且按各自的选项表跳过取值：`env -u FOO reboot`、`timeout -s KILL 5 reboot`、`exec -a x reboot`、`stdbuf -o L reboot` 都会被拦。`env -S`/`--split-string` 的值不是普通选项值，而是另一条命令行，会作为独立 segment 继续检查（支持 `-S 值`、`--split-string=值`、`-S值` 与嵌套；载荷总量有上限，超限直接拒绝）。
- 词首 `#`（会被 shell 当注释、吞掉完成标记）、行尾 `\`（续行）、行尾 `|`/`&`/`;`/`>`/`<`（不完整语句）和未闭合引号在发送前直接拒绝；`#` 在 `;`/`&&`/`|`/`>` 等元字符之后同样算词首，引号内或 `\#` 不受影响。对 `)`/反引号采取 fail-closed：`echo $(date)#x` 会被误拒，但 `( … )#b`、`` `#x` `` 确实会吞掉 epilogue，不做完整解析无法区分。
- raw 与模板一样包在子 shell 里：`cd`/`export`/`exec` 不会污染窗口，`run_raw "exec sleep 100"` 不再永久占住窗口。
- `find … -exec reboot {} \;` 这类载荷也会被检查（`-exec`/`-execdir`/`-ok`/`-okdir` 之后的整段用同一套解析，所以 `-exec env -u FOO reboot` 也能看穿）。
- 空命令直接拒绝：拼出来的 `( cd … &&  )` 是语法错误，不会产生完成标记，否则只能等超时。
- 固有限制：`base64 -d | sh`、`eval "$(...)"` 这类拦不住——raw 模式不做语义分析，暴露面靠 `enabled` 开关控制。
- 含控制字符（`\x00-\x1f\x7f`）的字符串直接拒绝。
- 只读写自己的 `cmd-raw` 窗口，与模板窗口互不干扰，可并行；raw 自身串行。
- 审计记 `command: "raw"`、`argv` 为原始字符串，`result` 与其他调用一致。
- `list_commands` 返回 `raw: {enabled, window, timeout_seconds}`，让 agent 知道入口存在及其上限。

## 4. 内置硬拒（编译期固化，配置只能追加）

按"能让机器失联 / 提权 / 持久化"筛：

- 电源与内核：`shutdown` `reboot` `poweroff` `halt` `kexec` `init` `telinit`
- 提权与命名空间：`sudo` `su` `doas` `pkexec` `setcap` `chroot` `unshare` `nsenter` `systemd-run`
- 存储与分区：`mkfs.*` `dd` `fdisk` `sfdisk` `parted` `sgdisk` `wipefs` `mount` `umount` `swapoff`
- 内核模块与网络：`modprobe` `insmod` `rmmod` `iptables` `ip6tables` `nft` `ufw` `firewall-cmd` `sysctl`
- 账户与持久化：`useradd` `userdel` `usermod` `passwd` `chpasswd` `crontab` `at`

附加程序级规则：

- `systemctl` 的 `args` 必须以 `--user` 开头。
- `podman` 模板只允许 `security.rs` 中的叶子子命令 allowlist（`pull`/`logs`/`inspect`/`ps`/`images` 等）；子命令必须是 `args[0]` 的字面量，全局 flag 或占位符出现在它之前 → 拒绝。这样 `podman compose up`、`podman --log-level warn ${sub}` 之类的路径都不会漏过。
- 程序规则按配置名与 realpath 两个 basename 判定，符号链接改名（`podctl -> systemctl`）无效。

加载期检查 `program`：绝对路径、存在、可执行、root 所有、group/other 不可写、所在目录链不可被他人写入（sticky 除外）、realpath 不在黑名单；加载时解析为 canonical 路径并固定，校验和运行都用该路径；执行前复核属主/权限/deny list，且该路径仍解析到自身，防符号链接或目录组件被替换。

## 5. 执行模型

- **一个常驻会话**（`tmux.session`，默认 `mcp-tmux-ex`），由 server 创建与维护；不存在时自动重建。
- **命令 ↔ 窗口一对一**：窗口名 `cmd-<command>`，懒创建；重载时为新增模板建窗口，删除的模板等窗口空闲后再关（§9）。raw 使用独立窗口（默认 `cmd-raw`）。
- **同一模板串行**：窗口即锁，冲突立即返回 `busy`（附持有者的 invocation_id），不排队。不同模板（以及 raw）之间并行。
- **每次执行包在子 shell 中**，隔离 `cd`/`export`/`exec` 副作用：

  ```
  printf '\n__MCP_START_<nonce>__\n'; ( cd -- <cwd> && <escaped argv> ); st=$?; printf '\n__MCP_DONE_<nonce>__%d\n' "$st"
  ```

- **起止标记**：起始标记把抓取范围限定在本次执行（窗口里留着旧输出也不会算进来）；完成标记是权威信号，输出超过 `capture_lines` 把起始标记顶出窗口时，仍能从它取到退出码（§7）。
- **空闲探测**：发送前读 `#{pane_pid}`，再从 `/proc/<pane_pid>/stat` 取 `comm`、`pgrp`、`tpgid`；`comm` 必须等于配置的 shell（`bash`），且 `tpgid == pgrp`——终端的 foreground process group 就是 pane shell 自己的组，子 bash 会夺取前台组因此不满足。不使用 `#{pane_current_command}`：tmux 3.6 对刚建的窗格返回 `tmux`。新建窗格从 fork 到 exec 之间也还不是 shell，所以发送前的探测最多重试 500ms 才判定 `busy`。不向窗格输入任何字符，避免把探测文本敲进正在运行的程序。发送用 `send-keys -l --`（避免 tmux 把字符串当键名），回车单独发送。
- **超时**：达到 `timeout_seconds` 先补一次捕获；完成标记已出现就按真实退出码上报，否则发 `C-c` 并记 `timeout`。
- **取消**：`cancel(invocation_id)` → `C-c`。
- **输出清洗**：去掉 ANSI 转义；把 `\r` 覆盖式进度行压成最后状态；剥离起止标记行。

### 5.1 Shell 与 tmux server

```yaml
tmux:
  path: /usr/bin/tmux
  socket: mcp-tmux-ex
  server_config: /dev/null
  session: mcp-tmux-ex
  shell: /bin/bash
  shell_args: ["--noprofile", "--norc"]
  history_limit: 2000
  env_path: /usr/local/bin:/usr/bin:/bin
  env_passthrough: [HOME, XDG_RUNTIME_DIR, DBUS_SESSION_BUS_ADDRESS, LANG]
```

- **专用 server**：`-L <socket>` + `-f /dev/null`，宿主的 `~/.tmux.conf`、键绑定、插件、`default-shell` 都不生效，也不并入用户会话。
- **固定 bash、跳过 rc**：`SHELL` 钉成 bash，窗口以 `--noprofile --norc` 启动；`BASH_ENV`/`ENV` 不在白名单，非交互 bash 也读不到启动脚本。宿主 zsh 的 `.zshenv` 与 bash 无交集。代价是看不到宿主的变量与别名——这正是环境确定性的来源。
- **环境白名单**：只透传 `env_passthrough` 列出的变量，`PATH` 取 `env_path`（不继承宿主）；`LD_PRELOAD`、`LD_LIBRARY_PATH`、`SHELLOPTS`、`BASHOPTS`、`CDPATH`、`TMUX*` 一律剔除。
- **systemd user 依赖**：`systemctl --user` 需要 `XDG_RUNTIME_DIR` / `DBUS_SESSION_BUS_ADDRESS`；默认 `env_passthrough` 已包含这两项，从 systemd unit 启动时由 systemd 注入，缺失时由 `systemctl` 自身报错。
- **scrollback**：`history-limit 2000`，每窗口独立；`capture` 只取尾部，人工 `tmux -L <socket> attach` 可看全量。

## 6. MCP 工具面（对 agent）

| 工具 | 说明 |
|---|---|
| `list_commands()` | 列出全部模板：名称、多行描述、参数 schema（组参数附合法值）、`timeout_seconds`、`cwd`；同时返回组条目字段（name/unit/tag/自定义）与 raw/state 状态。若上次热重载失败，返回 `config_warning` |
| `check_version(name, candidate)` | 只读。返回 `{name, group, image, current_tag, candidate, verdict, pull_enabled, commands, note}`；`note` 仅在没有拉取命令时出现，说明该条目未纳入更新 |
| `run_command(command, params, wait=true, max_chars?)` | 执行一条模板。`wait=false` 立即返回 `running` + invocation_id |
| `run_raw(command, wait=true, max_chars?)` | 执行一条原始命令；`raw.enabled: false` 时调用返回 `rejected` 并审计，在 raw 窗口（默认 `cmd-raw`） |
| `poll(invocation_id, max_chars?)` | 取回状态与输出（尾部截断） |
| `cancel(invocation_id)` | 发送 `C-c` |
| `state_list()` / `state_get(key)` | 只读。列出键（含大小）/ 读取一个值 |
| `state_set(key, value)` | 写入或替换一个键，返回旧值；键 `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}`，值 ≤ 8 KiB |
| `state_delete(key)` | 删除一个键，返回旧值；键不存在时返回 `deleted: false` |

### 返回结构

```json
{"invocation_id":"inv_3f2a...","status":"ok","exit_code":0,"window":"cmd-image_pull",
 "output":"...","truncated":{"chars":18342,"kept":10000,"lines_kept":87}}
```

`ok`/`failed` 一定带 `exit_code`；`timeout` 与发送失败不带该字段，原因见 `reason`。`systemctl --user restart` 这类无输出命令只看 `exit_code`。`status: "running"` 时 `output` 是实时尾部，不能据此判断"没有输出"。

`status ∈ ok | failed | timeout | running | busy | rejected | not_found`。

已完成调用只保留最近 **200 条 / 1 小时**（`poll` 旧 id 超出后返回 `not_found`），避免长期运行内存线性增长。

## 7. 输出限制

- `execution.max_output_chars`（默认 10000，按 Unicode 字符计数）：硬上限，工具参数只能调低。
- `execution.capture_lines`（默认 50，硬边界 10–100）：调用 `capture-pane -J -S -N` 的行数；`-J` 把折行合并，终端回显的那条超长命令行才能被整行过滤。
- 截断保留**尾部**（结论通常在末尾），并在返回中给出被丢弃的字符数与行数。

## 8. 传输与鉴权

- `transport: http`（默认）/ `stdio`。
- `server.host` 既接受 IP 字面量也接受主机名（`localhost`）；绑定前解析。
- 回环对端免鉴权——同机其他用户也能驱动本服务，多用户主机应把服务跑在独立用户/命名空间；非回环必须 `Authorization: Bearer <token>`（`auth.bearer_token_env` 或 `auth.bearer_token_file`），比较为常量时间。
- bind 非回环且未配置 token → **拒绝启动**。
- 不信任 `X-Forwarded-For`；跨机访问走 SSH 隧道。
- Host 白名单永不放空：绑定 `0.0.0.0` / `::` 时必须在 `server.allowed_hosts` 里列出客户端使用的主机名/IP，否则**拒绝加载**。原因是 DNS rebinding：攻击页面把域名解析到 `127.0.0.1` 后，peer 是回环、连接会被免鉴权放行，唯一能拦住它的是 `Host` 校验。
- `server.allowed_origins` 为空时，任何带 `Origin` 头的请求都被拒绝（MCP 客户端不发这个头，浏览器必发）；需要浏览器前端时显式列出 origin。

## 9. 配置与热重载

- 默认路径：`dirname(realpath(argv[0]))/config.yml`；`-c/--config` 覆盖；优先级 CLI > `MCP_TMUX_EX_CONFIG` > 默认。
- 默认路径不存在 → 报错退出，不自动生成。
- `--check-config`：加载 + 全量校验，打印结果后退出（用于保存前自查）。
- 重载触发：文件监视（300ms 防抖，按 `-c` 指定的**实际文件名**匹配）+ `SIGHUP`。
- 重载流程：解析 → 全量校验（含 program 属性、黑名单、参数一致性）→ 原子替换（`arc-swap`）。任一步失败则**保留旧配置**，错误记录并在 `list_commands` 的 `config_warning` 中暴露。
- `audit.*` 随重载生效（审计器本身可原子替换）。`server.transport`/`host`/`port`/`allowed_hosts`/`allowed_origins` 已经固化在监听器里，改动会让重载失败并提示重启，而不是报告成功后仍监听旧地址；`server.auth` 与 `server.name` 可热更新（后者作用于新会话的 MCP `initialize`）。
- `state.path` 同样随重载重新读取；读不出来时整次重载失败并保留旧运行时（旧内容仍在），不会被当成空文件。相对路径按配置文件所在目录解析，因此 `config.yml` 和 `state.yml` 可以放在同一目录。
- 加载期额外约束：`type` 只能是 `string`/`integer`；`enum` 不能为空；`unit`/`tag`/`cwd`/`enum` 值不得含控制字符；`tmux.path`/`tmux.shell` 必须可执行；`tmux.env_passthrough` 不得覆盖 `PATH`/`SHELL`/`TERM`；条目名在 group 之间也必须唯一（`check_version` 只按名字查找，重名会静默选错）。
- 在飞命令持有旧配置快照，不受影响：被删除模板对应的窗口**不会**立即 `kill-window`，而是等该窗口的 holder 清空（最多 10 分钟）后再关闭；仍在跑就保持打开并打印警告。清理使用旧 tmux 配置；raw 窗口在关闭或改名时也走同一流程。
- 配置文件只打开一次：`open` → 对 fd `fstat` 校验属主/权限 → 从同一 fd 读内容并算摘要，避免"读到的内容"与"校验过的文件"不是同一个 inode。
- 配置安全：属主 == 运行用户、非符号链接、非 group/other 可写；否则拒绝启动/拒绝重载。
- 内容未变化的重复事件（包括反复写入同一份坏配置）按摘要忽略，不会反复校验与告警；但仍会重新读取 bearer token。
- 重载同时刷新 bearer token；即使配置文本未变，SIGHUP 也会重新读取 token 文件（`bearer_token_file` 轮换无需重启）。
- `allowed_folders` 只约束模板显式声明的 `cwd`；二进制所在目录是隐式默认值，始终允许。配置值在加载时 `canonicalize`；不带 `/**` 的项只匹配该目录本身，子目录需显式 `/**`。

## 10. 审计

默认 `$XDG_STATE_HOME/mcp-tmux-ex/audit.jsonl`（未设置时 `~/.local/state/...`），可用 `audit.path` 覆盖，`audit.enabled: false` 关闭。JSONL 追加写，一行一条：

```json
{"ts":"2026-12-04T10:12:33Z","id":"inv_3f2a...","command":"image_pull",
 "params":{"name":"a"},"argv":["/usr/bin/podman","pull","docker.io/acme/a:latest"],
 "session":"mcp-tmux-ex","window":"cmd-image_pull","result":"ok","exit":0,
 "ms":48211,"bytes":1834,"config":"sha256:9f2c...","peer":"127.0.0.1:54321"}
```

拒绝示例：`"result":"rejected","reason":"parameter 'name': 'x' is not in group 'containers'"`。拒绝与 `busy` 记录会带上目标 `window`（命令名本身未知时为空）。`peer` 为对端地址，stdio 传输时为 `"stdio"`。

`result` 覆盖 `ok`/`failed`/`timeout`/`rejected`/`busy`/`cancelled`。`busy` 与 `cancelled` 不经过 `execute`，仍须单独落行，否则反复撞锁和中断他人任务不可见；`poll` 只读，不记。

日志 `0600`（已有文件的过宽权限会被收紧）；目录只在创建时用 `0700`，已存在的目录若 group/other 可写且无 sticky 位则拒绝写入。`params` 可能含内部主机名或镜像名，所以日志不属于公开文件；已存在的日志文件属主必须是运行用户（否则记录会写进别人的文件）。

写失败不得中断执行，但要在 stderr 告警。

## 11. 实现结构

```
Cargo.toml
src/main.rs          CLI、root 检查、启动校验、信号处理
src/config/mod.rs    结构体 + serde（deny_unknown_fields）+ 加载
src/config/validate.rs  静态校验：program 属性、黑名单、占位符/参数一致性
src/security.rs      硬拒清单、路径校验、字符校验、shell 转义
src/render.rs        占位符替换 + argv 拼装
src/tmux.rs          会话/窗口管理、空闲探测、发送、捕获
src/exec.rs          调度：锁、超时、标记解析、输出清洗、并发控制
src/audit.rs         JSONL 审计
src/state.rs         键值状态文件（读写、原子替换、权限校验）
src/mcp.rs           rmcp 服务、10 个工具、传输与鉴权中间件
src/raw.rs           raw 模式的切段、包装器/-exec 扫描与黑名单检查
tests/               单元测试 + 真实 tmux 端到端（无 tmux 时跳过）
```

依赖方向：`mcp → exec → tmux/render/security → config`。

主要依赖：`rmcp`（server / transport-io / transport-streamable-http-server）、`tokio`、`serde`、`serde_yaml_ng`、`regex`、`arc-swap`、`notify`、`clap`、`rustix`（geteuid）。RFC3339 由 `audit.rs` 自行换算，没有日期库。

构建：`cargo build --release`；可选 `x86_64-unknown-linux-musl` 全静态。

## 12. 验收要点

加载期：未知字段拒绝；未声明占位符拒绝；声明未使用参数拒绝；program 非绝对/不可执行/非 root 所有拒绝；黑名单程序拒绝；`systemctl` 缺 `--user` 拒绝；podman 禁用子命令（含 flag 后置、占位符、符号链接别名）拒绝；未知 validator 拒绝。

运行期：参数不在组内拒绝并审计；含控制字符拒绝；同模板并发返回 `busy`；跨模板并行正常；超时触发 `C-c` 且状态为 `timeout`；会话被杀后自动重建；输出按尾部截断且字符数正确；每次状态变更恰好一条审计（含 `busy`/`cancelled`）。

raw：`enabled: false` 时 `run_raw` 仍在工具列表，但调用返回 `rejected`；开启后可在 `cmd-raw` 执行（工具列表固定，因为 stdio 只构建一次服务器）；`foo; reboot`、`x && sudo y` 被拒绝并审计；raw 与模板并行、raw 自身串行；超时触发 `C-c`。

安全：以 root 启动直接退出；非回环无 token 拒绝启动；回环免 token 可执行；伪造 `X-Forwarded-For` 不能绕过；配置权限/属主不符拒绝启动；修改配置后热重载生效，改坏配置保留旧值。

## 13. 后续（不在 v1）

- 语义版本 tag 的拉取模板（引擎已支持 `tag_increasing`，只需在配置里加一条模板）。
- 只读探针（`podman inspect` 等）自动维护当前部署版本，替代手工维护 `tag` 字段。
- 沙箱执行（bwrap / podman）。
- raw 模式的结构化前缀校验（如只允许 `podman`/`systemctl` 开头）。
