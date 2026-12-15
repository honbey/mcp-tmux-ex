# AGENTS.md

## Project

`mcp-tmux-ex` — Rust MCP server. It executes only the command templates declared in
`config.yml`, inside a dedicated tmux session, and returns bounded output. The design
rationale lives in `DESIGN.md`; user-facing docs in `README.md`.

Tmux is the execution carrier (persistence, async polling, Ctrl-C). It is not an
isolation boundary: commands run with the full privileges of the invoking user.

## Commands

```bash
cargo build --release
cargo test                      # unit + config validation + real-tmux end-to-end
cargo clippy --all-targets
./target/release/mcp-tmux-ex -c config.yml --check-config
./target/release/mcp-tmux-ex -c config.yml
```

Cross-compile / static: `cargo build --release --target x86_64-unknown-linux-musl`.

## Release

- `main` is the only release branch; releases are annotated `vX.Y.Z` tags on commits
  reachable from `origin/main` (or a `release/*` branch) and matching `Cargo.toml`'s version.
- `release.yml` re-verifies the tag (fmt, clippy, tests on tmux 3.5a, version + ancestry),
  builds musl and gnu archives with `BUILD-INFO`, attests them, and publishes them with
  `SHA256SUMS` and generated notes. `workflow_dispatch` with `dry_run=true` builds the
  dispatched ref without publishing.
- Released tags are never moved or deleted; ship a new patch instead. See `RELEASING.md`.

## Layout

```
src/main.rs           CLI, root check, startup, SIGHUP + watcher reload
src/config/mod.rs     serde models (deny_unknown_fields) + load
src/config/validate.rs static validation: deny list, program provenance, placeholder/param consistency
src/security.rs       built-in deny list, shell escaping, control chars, config-file integrity
src/render.rs         placeholder parsing, parameter validation, argv assembly
src/watch.rs          config file watcher (matches the -c file name)
src/tmux.rs           dedicated socket, windows, idle probe, send/capture
src/exec.rs           scheduling, per-window lock, timeout, markers, truncation, audit
src/audit.rs          JSONL writer + RFC3339 formatting
src/state.rs          key-value state file: load/save, atomic replace, owner + symlink checks
src/raw.rs            raw-mode segmentation and first-token deny check
src/mcp.rs            ten tools, stdio/http transports, loopback-aware bearer auth
```

## Invariants (do not weaken)

- Only declared templates are runnable. `podman` templates are limited to the compile-time
  allowlist of leaf subcommands, and the subcommand must be the literal first argument (no
  global flags or placeholders before it); `systemctl` arguments must start with `--user`.
- Parameter order is fixed: normalize → validate → substitute → **escape per argv element**.
  Escaping after substitution is what makes injection impossible.
- Control characters (`\x00-\x1f\x7f`) are rejected in parameters, config literals and raw commands.
- `program` must be absolute, executable, root-owned, not group/other-writable, and not
  inside a directory others can write (sticky directories aside). The canonical path is
  pinned at load time and is what runs; immediately before every send it is re-checked and
  must still resolve to itself (a swapped symlink or directory component is rejected).
- The config file must be owned by the running user, not a symlink, not group/other-writable.
- The process refuses to start as root (except `--check-config`).
- Non-loopback HTTP requires a bearer token; `X-Forwarded-For` is never trusted. Host
  validation is never disabled: a wildcard bind requires `server.allowed_hosts`, and an empty
  `server.allowed_origins` rejects every request carrying an `Origin` header.
- Window names are `cmd-<command>`, and command names may not contain `.` (tmux reads it as a
  pane separator). One window per command plus a raw window (default `cmd-raw`): same
  window ⇒ serial, different windows ⇒ parallel.
- Every state-changing call writes exactly one audit line — `ok`/`failed`/`timeout` for runs,
  `rejected`/`busy`/`cancelled` for refusals and interrupts; `poll` is read-only. The file is
  0600, a directory it creates is 0700, and a pre-existing file not owned by the running user
  (or a non-sticky world-writable directory) is refused.
- `state.path`, when set, is a key-value file written only by `state_set`/`state_delete`.
  A relative path is resolved against the config file's directory.
  Each value is capped at 8 KiB and the file at 1 MiB; keys match
  `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}`. Disk is written before the in-memory map
  changes, the file is 0600, a directory it creates is 0700, a symlink or a file not owned by
  the running user is refused, and a corrupt file fails startup/reload instead of
  loading empty. `state_list`/`state_get` are read-only; writes log one audit line
  with the key and byte count, never the value.
- Raw commands are rejected when a segment's first token (after wrappers, skipping each
  wrapper's option values; `env -S` values are parsed as their own command line) or an
  `-exec`/`-ok` payload is on the deny list, when the string is empty, has a word-initial
  `#` (after whitespace, `;|&()<>`, or a backtick), ends with `\`/`|`/`&`/`;`/`>`/`<`, or has
  an unbalanced quote.

## Tmux quirks

- A private socket (`-L <socket> -f /dev/null`) keeps `~/.tmux.conf` and the user's sessions
  out of the picture. A server with no sessions exits immediately (`exit-empty`), so the
  first `new-session` both starts the server and creates the session; options follow.
- `SHELL` is pinned to bash, so tmux's initial `default-shell` is never the user's zsh
  (which would source `.zshenv`).
- Every run is wrapped in a subshell with `__MCP_START_<nonce>__` /
  `__MCP_DONE_<nonce>__<code>`. The start marker bounds the capture to that run; the
  completion marker is authoritative, because output beyond `capture_lines` pushes the start
  marker out of the window — extraction then degrades to "everything before the completion
  marker" but still reports `exit_code`. Lines mentioning `__MCP_` are filtered, which also
  drops the terminal echo of the typed line.
- Idle detection reads `#{pane_pid}` and then `comm`/`pgrp`/`tpgid` from
  `/proc/<pid>/stat`: `comm` must be the configured shell and its own process group must be
  the terminal's foreground group (`tpgid == pgrp`), which a child shell cannot satisfy.
  `#{pane_current_command}` is not used (tmux 3.6 reports `tmux` for a fresh pane). A pane
  that is still forking its shell is retried for up to 500ms before it counts as busy. It
  never types a probe into a possibly busy program.
- Reload never kills a busy window; it waits for the holder to clear, and closes windows on
  the pre-reload tmux instance (a disabled or renamed raw window is included).

## Config quirks

- Config is loaded once at startup; hot reload swaps an `Arc<Runtime>` atomically. On failure
  the old config stays and `config_warning` is exposed via `list_commands`. An unchanged file
  is never re-processed, including a broken one, but a reload still re-reads the bearer token.
- Reload applies `audit.*` (the `AuditLog` is swapped too) and rotates `server.auth`. A change
  to `server.transport`/`host`/`port`/`allowed_hosts`/`allowed_origins` is rejected with a
  restart hint: those are baked into the running listener.
- `server.name` is the MCP server name returned by `initialize`; `get_info` reads it from the
  current runtime, so a reloaded name reaches the next session.
- Load-time rules beyond serde: `type` is `string` or `integer`, `enum` is non-empty, group
  `unit`/`tag` and `cwd`/enum values reject control characters, `tmux.path`/`tmux.shell` must
  be executable, `tmux.env_passthrough` may not override `PATH`/`SHELL`/`TERM`, and an entry
  name may appear in only one group (`check_version` looks it up by name alone).
- The watcher matches the config file's **actual name** (from `-c`), not `config.yml`.
- The bearer token lives in `App::auth_token` and is rotated on reload, including SIGHUP when
  the config text is unchanged.
- `Scalar` keeps `tag: 1.20` as `"1.20"` (YAML would otherwise make it 1.2).
- Group entries accept arbitrary string fields addressable as `${name.<field>}`;
  `name`/`unit`/`tag` are reserved.
- `allowed_folders` constrains only an explicit `cwd`; the binary directory is always allowed.
  Entries are canonicalised at load; a plain entry matches that directory only, `/**` opts
  into the subtree.
- A parameter may draw from several groups (`groups: [a, b]`) instead of one; entry names
  must still be unique across all groups. A template may have **at most one** group-backed
  parameter. An omitted parameter may fall back to `default`, which is substituted after that
  parameter and may only reference it (`${name.tag}`); a default without placeholders is
  checked at load time for normalize/enum/type/match/max_len, and its `${name.<field>}`
  references must resolve on every entry.
- `tag_increasing` belongs on the version parameter, never on the group parameter; its
  baseline is the `tag` of the entry selected by the template's single group parameter.
- `execution.timeout_seconds` fills templates that omit `timeout_seconds` after validation,
  so an explicit `0` still fails; read timeouts through `CommandTemplate::timeout(cfg)`.

## Testing

- Unit tests live next to the code; `tests/config_validation.rs` covers load-time rules.
- `tests/reload.rs` guards the watcher filename rule.
- `tests/tmux_flow.rs` starts a real tmux server on a random socket and is skipped when
  `/usr/bin/tmux` is missing. It runs as the current user; the binary's root check is only
  in `main`, so tests work even as root.
