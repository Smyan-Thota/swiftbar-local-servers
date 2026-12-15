# local-servers

See what is listening on your Mac, who left it running, and stop it.

`local-servers` is a small macOS command line tool and [SwiftBar](https://swiftbar.app) menu bar
plugin. It answers the question that comes up every time a port is taken or the fans spin up:
*what is still running on this machine, and where did it come from?*

```
⚠ 2
────────────────────────────────────────────────────────────────────
DEV SERVERS (2)
:3000   next · storefront · 3h 12m · via Ghostty
:3005   vite · admin · 4d 0h · via Claude Code   [open to network, old]
LEFTOVERS WITH NO PORT (1)
cursor-agent · scratch · 5d 14h · via Cursor   [old]
AGENTS AND TOOLS (2)
:5037   adb · mobile · 3d 1h
:11434  ollama · 6h 2m
Apps and system (4)                                                ▸
```

Each item opens a submenu with the pid, start time, working directory, bind addresses, parent
process and full command line, plus **Stop**, **Force stop**, **Show folder in Finder** and, for
dev servers, **Open in browser**.

## Why

Dev servers outlive the terminal tab that started them. Coding agents start servers and helper
processes and do not always clean up. A package upgrade deletes the binary a four-day-old process
is still running from. None of this is visible until something breaks.

Generic port listers show a port and a pid. This shows what you need to decide whether to kill it:

- **What it really is.** `vite`, `next` or `http.server`, not `node` and `python3`.
- **Which project.** The working directory of the process.
- **Who started it.** Claude Code, Codex, Cursor or Grok, or else the terminal or editor it was
  launched from.
- **Whether it is a problem.** Open to the network, running from a deleted binary, or simply old.
- **Things with no port at all.** Orphaned agent workers and MCP servers, which a port lister
  never sees.

## Install

With a [Rust toolchain](https://rustup.rs) (1.88+), on Apple silicon or Intel:

```sh
cargo install --locked --git https://github.com/Smyan-Thota/swiftbar-local-servers
```

Without Rust, on Apple silicon, download the binary from the
[latest release](https://github.com/Smyan-Thota/swiftbar-local-servers/releases/latest) and move
it to a directory on your `PATH`:

```sh
curl -fsSL https://github.com/Smyan-Thota/swiftbar-local-servers/releases/latest/download/local-servers-aarch64-apple-darwin.tar.gz | tar -xz
sudo mkdir -p /usr/local/bin && sudo mv local-servers /usr/local/bin/
```

The binary is not notarized. Fetched with `curl` as above it runs as is; if you download it with a
browser instead, clear the quarantine flag with `xattr -d com.apple.quarantine local-servers`.

For the menu bar item, install [SwiftBar](https://swiftbar.app) (`brew install --cask swiftbar`),
open it once to choose a plugin folder, then:

```sh
local-servers install                    # refreshes every 30 seconds
local-servers install --interval 10s     # or pick your own interval
```

The menu also refreshes each time you open it, so what you see is current.

## Use

### Menu bar

The number is how many dev servers are running. The icon turns into a warning triangle when a dev
server or leftover is flagged, or when any tool is running from a deleted binary.

### Command line

```sh
local-servers                 # dev servers, leftovers and tools
local-servers list --all      # also listeners that belong to macOS and installed apps
local-servers list --json     # for scripts
local-servers stop 4242       # SIGTERM the process and everything it started
local-servers stop 4242 -f    # SIGKILL instead
```

```
DEV SERVERS
  PORT   NAME          PID    AGE     STARTED BY   FOLDER             FLAGS
  :3000  next          51203  3h 12m  Ghostty      ~/code/storefront
  :3005  vite          4242   4d 0h   Claude Code  ~/code/admin       open to network, old

LEFTOVERS WITH NO PORT
  PORT   NAME          PID    AGE     STARTED BY   FOLDER             FLAGS
  -      cursor-agent  19307  5d 14h  Cursor       ~/scratch          old
```

Find everything a particular agent left behind, or every server reachable from the network:

```sh
local-servers list --json | jq -r '.processes[] | select(.launcher == "Codex") | "\(.pid)\t\(.name)"'
local-servers list --json | jq '.processes[] | select(.flags | index("open-to-network"))'
```

`stop` exits with `0` when everything exited, `2` when something was still running after
`--timeout` (default `5s`), and `1` on any other error.

Stopping by pid alone is racy, because the kernel reuses pids. Pass the `start_token` from the JSON
output and `stop` will refuse to touch a process that is not the one you looked up. The menu always
does this:

```sh
local-servers stop 4242 --started 1765400556.000123
```

## What the output means

| Section | What is in it |
| --- | --- |
| **Dev servers** | Listening on a TCP port and running a language runtime, web server or database (`node`, `python`, `bun`, `deno`, `ruby`, `java`, `postgres`, `nginx`, ...). |
| **Leftovers with no port** | Not listening, has no parent, is not a launchd job, and looks like dev tooling: a runtime, a coding agent, a package runner, or anything with `mcp` in its command line. |
| **Agents and tools** | Any other listener: agent CLIs, `adb`, tunnels, local model servers. |
| **Apps and system** | Listeners that belong to macOS or an application in `/Applications`, including helpers an app runs under its own name. |

| Flag | Meaning |
| --- | --- |
| `open to network` | Bound to something other than loopback, so other machines can connect. |
| `binary deleted` | The executable was removed while the process kept running, usually by an upgrade. The process works until it needs something from disk, then fails in confusing ways. Restart it. |
| `old` | A dev server or leftover that has been running longer than `--old-after` (default `24h`). Not applied to launchd jobs or tools, which are meant to stay up. |

### JSON fields

| Field | |
| --- | --- |
| `pid`, `ppid`, `uid`, `parent` | Process ids, owner, and the parent's name. |
| `name` | The friendly name. |
| `category` | `dev-server`, `leftover`, `tool` or `system`. |
| `listeners` | `address`, `port` and whether the socket is `exposed` beyond loopback. |
| `cwd`, `exe`, `command` | Working directory, executable, and argument list. |
| `started_at`, `age_seconds` | Start time in Unix seconds, and age. |
| `start_token` | Start time to the microsecond, for `stop --started`. |
| `launcher` | What started it, when recognised. |
| `launchd_label` | The launchd job that owns it, if any. |
| `flags` | `open-to-network`, `binary-deleted`, `old`. |

## How it works

There are no subprocesses and no parsing of `lsof` or `ps` output. The tool reads the same kernel
interfaces those programs are built on:

- `proc_listpids` and `proc_pidinfo` for the process table, parent, owner and start time;
- `proc_pidfdinfo` for each socket's protocol, state, address and port;
- `proc_pidpath` and `PROC_PIDVNODEPATHINFO` for the executable and working directory;
- `sysctl(KERN_PROCARGS2)` for arguments and environment.

A full scan of about 800 processes takes roughly 6 ms on an Apple silicon laptop, so refreshing
every few seconds costs nothing noticeable.

The test suite runs the real binary against real processes, and one test compares the result
against `lsof` socket for socket.

### How "who started it" works, and what is read

Coding agents export marker variables to the commands they run (`CLAUDECODE`, `CODEX_THREAD_ID`,
`CURSOR_AGENT`, ...), and terminals set `TERM_PROGRAM`. The tool looks at the *names* of a
process's environment variables to find those markers.

Only two values are ever read: `TERM_PROGRAM` and `XPC_SERVICE_NAME` (the launchd job label).
Nothing else from the environment is stored, printed or logged, and a test asserts that a secret
placed in a process's environment does not appear in any output. Nothing leaves your machine; the
tool makes no network connections.

Command lines are shown as-is, the same way `ps` shows them.

## Limits

- **Your processes only.** Without root, macOS does not reveal other users' sockets. Run
  `sudo local-servers list --all` to see everything.
- **TCP listeners only.** UDP and Unix sockets are not shown.
- **In-place upgrades are not flagged.** `binary deleted` catches a removed file, which is what
  Homebrew's versioned directories produce. A binary overwritten at the same path looks normal.
- **Launcher detection is best effort.** It depends on the launcher leaving a marker, and only
  shows the innermost agent when agents are nested.
- **macOS only.**

## Uninstall

```sh
local-servers uninstall
cargo uninstall local-servers
```

`uninstall` removes only the plugin file this tool created.

## Development

```sh
cargo test                    # unit and end-to-end tests
cargo test -- --ignored       # also compare against lsof on the live system
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

All `unsafe` code lives in [`src/sys.rs`](src/sys.rs); the rest of the crate denies it. The rules
for naming, grouping and flagging processes are pure functions in
[`src/classify.rs`](src/classify.rs), each with tests.

## License

[MIT](LICENSE)
