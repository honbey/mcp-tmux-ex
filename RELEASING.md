# Releasing

## Model

- `main` is the only long-lived branch and is always releasable. Changes land through
  short-lived branches squashed into `main`.
- A release is an annotated tag `vX.Y.Z` on a commit reachable from `origin/main` (or from a
  `release/*` maintenance branch). The tag must match `Cargo.toml`'s `version`; the release
  workflow enforces both.
- Versions follow SemVer. While 0.y.z: `fix:` bumps patch, `feat:` and breaking changes
  (`feat!:` / `BREAKING CHANGE`) bump minor.
- Tags are immutable: once pushed, a tag is never moved or deleted. If something is wrong
  after a tag is pushed, publish the fix as the next version.
- There are no pre-release tags. Smoke-testing before tagging uses a dry run (below).

## Branches

| Branch | Lifetime | Purpose |
|---|---|---|
| `main` | permanent | release line; tags are cut from its HEAD |
| `feat/*`, `fix/*`, `chore/*`, `ci/*`, `docs/*` | days | one change; squash-merged into `main` |
| `release/vX.Y.Z` | hours | version bump only (`Cargo.toml` + `Cargo.lock`); merged, then tagged |
| `release/<major>.<minor>` | as needed | maintenance line for an older release; branch off the released tag, accept `fix:` only |

- Branch names never start with `v` (it would collide with tag names).
- Commits and PR titles stay in Conventional Commits form: release notes are generated from
  them by `--generate-notes`.
- `main` is protected: pull requests with the `lint`, `msrv`, and `test` checks are required,
  force pushes and deletions are blocked. `v*` tags are protected against updates and deletions.

## Workflows

- `.github/workflows/ci.yml` runs `lint`, `msrv` (1.91), and `test` (real tmux 3.5a) on PRs
  and pushes to `main`.
- `.github/workflows/release.yml`:
  - triggers on a pushed `v*` tag or on `workflow_dispatch`
  - `verify` checks the tag format `vX.Y.Z`, that the tag matches `Cargo.toml`, that the
    release commit is reachable from `origin/main` or `release/*`, then runs fmt, clippy,
    and the test suite on tmux 3.5a
  - `build` builds `x86_64-unknown-linux-musl` and `x86_64-unknown-linux-gnu` with Rust 1.91,
    packages `mcp-tmux-ex-<tag>-<target>.tar.gz` with `BUILD-INFO`, writes a per-archive
    `.sha256`, and attests the archives
  - `publish` uploads the archives and a `SHA256SUMS` file to a GitHub Release with
    generated notes; if the release already exists the job exits without touching it
  - `workflow_dispatch` with `dry_run=true` verifies, builds, and packages the dispatched ref
    (and skips the tag checks) without publishing

## Runbook

1. `main` is green and clean; pull latest.

   ```bash
   git switch main && git pull --ff-only
   ```

2. Create the release branch, bump the version in `Cargo.toml`, sync `Cargo.lock`, and commit.

   ```bash
   git switch -c release/vX.Y.Z
   # edit version = "X.Y.Z" in Cargo.toml
   cargo check
   git diff -- Cargo.lock
   git add Cargo.toml Cargo.lock
   git commit -m "chore(release): vX.Y.Z"
   git push -u origin release/vX.Y.Z
   ```

3. Open a PR, wait for `lint`, `msrv`, and `test`, then squash-merge into `main`.

4. Optionally smoke-test on the host. Recommended when the release changes workflow or
   dependencies.

   ```bash
   gh workflow run release.yml --ref main -f dry_run=true
   gh run list --workflow release.yml --limit 1
   gh run download <run-id> -n x86_64-unknown-linux-gnu -D /tmp/dryrun
   ```

   Unpack the `mcp-tmux-ex-dryrun-*` archive, check `--version`, run it on the host, and
   confirm `list_commands`/`get_info` over MCP. The artifact is attested like a release one.

5. Tag the same `main` commit and push the tag.

   ```bash
   git switch main && git pull --ff-only
   git tag -a vX.Y.Z -m "mcp-tmux-ex X.Y.Z"
   git push origin vX.Y.Z
   ```

6. Wait for the release workflow (`gh run watch <run-id>`) and check the release.

   ```bash
   gh release view vX.Y.Z
   ```

## Deploying a release

```bash
TAG=vX.Y.Z
REPO=<owner>/mcp-tmux-ex
TARGET=x86_64-unknown-linux-musl
mkdir -p /tmp/mcp-tmux-ex-release
gh release download "$TAG" -R "$REPO" -D /tmp/mcp-tmux-ex-release
(cd /tmp/mcp-tmux-ex-release && sha256sum -c SHA256SUMS)
gh attestation verify \
  "/tmp/mcp-tmux-ex-release/mcp-tmux-ex-${TAG}-${TARGET}.tar.gz" -R "$REPO"
tar -xzf "/tmp/mcp-tmux-ex-release/mcp-tmux-ex-${TAG}-${TARGET}.tar.gz" \
  -C /tmp/mcp-tmux-ex-release
"/tmp/mcp-tmux-ex-release/mcp-tmux-ex-${TAG}-${TARGET}/mcp-tmux-ex" --version
```

Then replace the installed binary, restart the service that runs `mcp-tmux-ex`
(`systemctl --user restart <unit>`), and confirm `list_commands`/`get_info` over MCP.
`BUILD-INFO` inside the archive records the source commit, workflow run, and `rustc -vV`.

## Failures

- The release workflow fails before `publish`: fix the cause on `main`, bump to the next
  patch version, and tag that commit. Do not move or delete the tag that failed.
- The release is published but broken: roll the host back to the previous binary, then fix on
  `main` and release the next patch.
- Host configuration problems are not releases: edit `config.yml`, then reload or restart.
