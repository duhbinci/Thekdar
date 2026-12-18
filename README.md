# Thekdar

*Thekdar* (ठेकेदार) is Nepali for foreman or contractor. It lets you watch a Claude Code session hand work to
OpenCode agents (DeepSeek, SubQ, …): what Claude told them, what they did, and which agents started further agents.

```
┌ Claude sessions ┐ ┌──────── thread ────────┐ ┌ agent graph ┐
│ live dot, filter│ │ Claude / agent messages │ │ Claude      │
│                 │ │ tool calls, errors      │ │  ├ agent A  │
│                 │ │ markdown composer       │ │  └ agent B  │
└─────────────────┘ └─────────────────────────┘ └─────────────┘
```

## Contributing

Install the hooks once with `pre-commit install` (https://pre-commit.com). They check file hygiene, scan for secrets with
gitleaks, and run `cargo fmt --check` and `cargo clippy -D warnings` when Rust files change.

## Platforms

The same server code runs on Windows (native, not WSL), macOS and Linux.

- **tmux** is required on every platform. Thekdar opens, resumes, types into and stops Claude sessions inside tmux, so
  they outlive the browser and SSH. Without it you can still read transcripts, but nothing can be started or messaged.
  On Windows use psmux (`marlocarlo.psmux` from winget), which provides a `tmux` command.
- Data lives in `~/.local/share/thekdar` on Linux and macOS (`$XDG_DATA_HOME/thekdar` if set), and in
  `%LOCALAPPDATA%\thekdar` on Windows.

## Requirements

- **tmux** (or psmux on Windows), required — see [Install](#install).
- **At least one agent CLI** on the server's `PATH`:
  - [`claude`](https://claude.com/claude-code) (Claude Code), for sessions, new chats, and the model and effort pickers;
  - [`opencode`](https://opencode.ai), for the agents Claude starts, their conversations, and messaging them.

  Either alone works; with both you get the full thread and agent graph. Support for `agy` and `codex` is planned.
- **Rust** with the `wasm32-unknown-unknown` target and [`trunk`](https://trunkrs.dev), to build — see [Install](#install).
- Optional: `adb` for the phone panel (see [Install](#install)), and `systemd-run --user` (Linux only) so tmux survives
  restarting Thekdar.

## Install

Run the block for your platform, then [build and run](#build-and-run).

### Arch Linux

```sh
sudo pacman -S --needed base-devel git curl tmux rustup android-tools  # android-tools = optional adb
rustup default stable
rustup target add wasm32-unknown-unknown
export PATH="$HOME/.cargo/bin:$PATH"
cargo install trunk --locked
curl -fsSL https://claude.ai/install.sh | bash
curl -fsSL https://opencode.ai/v2/install | bash
```

### Ubuntu / Debian

```sh
sudo apt update
sudo apt install -y build-essential curl git tmux adb  # adb = optional
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
curl -fsSL https://claude.ai/install.sh | bash
curl -fsSL https://opencode.ai/v2/install | bash
```

Fedora (dnf), one line: `sudo dnf install -y gcc gcc-c++ make curl git tmux rustup android-tools && rustup default stable`
— then run the remaining Ubuntu commands from `rustup target add` onward (with `~/.cargo/bin` on `PATH`).

### macOS

```sh
brew install rustup tmux
brew install --cask android-platform-tools  # optional adb
export PATH="$(brew --prefix rustup)/bin:$PATH"
rustup default stable
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
brew install --cask claude-code
brew install anomalyco/tap/opencode-v2
```

### Windows

```powershell
winget install --id Rustlang.Rustup --exact
winget install --id marlocarlo.psmux --exact
winget install Anthropic.ClaudeCode
winget install --id Google.PlatformTools --exact  # optional adb
# OpenCode has no Windows package manager; see https://opencode.ai/docs (download the Windows x64 binary)
# Open a new PowerShell window so cargo and the new commands are on PATH, then:
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
```

## Build and run

On Linux and macOS:

```sh
(cd crates/web && trunk build --release)
cargo run -p thekdar-server        # http://127.0.0.1:4747
```

On Windows (PowerShell):

```powershell
Push-Location crates\web
trunk build --release
Pop-Location
cargo run -p thekdar-server
```

`THEKDAR_ADDR` and `THEKDAR_DIST` override the bind address and the web build directory:

```sh
export THEKDAR_ADDR="127.0.0.1:4747"
export THEKDAR_DIST="crates/web/dist"
```

```powershell
$env:THEKDAR_ADDR = "127.0.0.1:4747"
$env:THEKDAR_DIST = "crates\web\dist"
```

For UI work run `cargo run -p thekdar-server` and `trunk serve` in `crates/web` (port 4748, proxies `/api` to 4747).
A session can be opened directly with `http://127.0.0.1:4747/#<claude-session-id>`.

## How it finds agents

No bridge is required for the first version. The server reads:

1. the Claude transcript `~/.claude/projects/*/<session-id>.jsonl` for `opencode run` (and legacy `paseo run/send`)
   calls, taking the title, model and prompt from each;
2. `opencode session list` / `opencode session export` to find the matching session and its full conversation;
3. each agent's own shell tool calls, using the same parser, to find agents it started (recursively, depth 4).

Sessions are matched on title and start time, so two agents started with identical titles at nearly the same time
can be mixed up.

## Remote access

The server binds to `127.0.0.1` on purpose and has no login of its own; SSH is the login. From another machine:

```sh
ssh -N -L 4747:127.0.0.1:4747 <host>      # then open http://localhost:4747
```

Or put `LocalForward 4747 127.0.0.1:4747` under the host in `~/.ssh/config` and run `ssh -N <host>`.
Do not bind it to a LAN address or put it behind a proxy without adding authentication.

## Sending

Enter sends and Shift+Enter adds a line. Messages queue and go out oldest first; one for an agent waits until that
agent finishes its turn, because two `opencode run` calls on one session would overlap.

- **To an agent:** `opencode run -s <session>` runs the follow-up. The endpoint starts an agent that can run tools, so
  it only accepts same-origin POSTs and binds to localhost by default. Do not expose it beyond localhost without
  adding authentication.
- **To Claude (main thread):** appended to `~/.local/share/thekdar/inbox/<session-id>.jsonl` (owner-only
  permissions). Claude Code only sees it if something tails that file, for example a `Monitor` running
  `tail -n0 -F <file> | jq -r --unbuffered '.text'` inside that session.
- **Slash commands:** typing `/` lists your skills (`~/.claude/skills`, the project's `.claude/skills`), a few bundled
  ones, and the terminal built-ins (`/reload-skills`, `/reload-plugins`, `/compact`, `/clear`, `/model`, `/effort`,
  `/status`, …). Built-ins are typed into the session's tmux pane, so they work once the session is **open in tmux**.
  Without tmux they are struck through and refused, because Claude cannot run them from the inbox. Commands that open
  a menu (`/model`, `/config`, `/resume`) are answered with the Terminal view's keys. The bundled list is hardcoded
  and can drift.

## Claude in tmux

Select a session and press **Open in tmux** to resume it (`claude --resume <id>`) in a tmux session called
`thekdar-<session-id>`. **New chat** starts a fresh one in a folder you pick, with a model and permission mode.
Because it runs in tmux it survives closing the browser, SSH, and restarting Thekdar (new tmux servers start in their
own systemd scope). From a terminal: `tmux attach -t thekdar-<session-id>`.

- **Messages** from the composer are pasted into that session and Enter is pressed. Without a tmux session they go to
  the inbox file instead (see Sending).
- **Terminal** shows the last screen with buttons for the keys a prompt may need (Enter, Esc, arrows, 1-3, y, n,
  Ctrl-C). Claude asks "do you trust this folder" and permission questions there; Thekdar never answers them for you.
- **Active elsewhere:** opening is refused with a warning when the transcript changed in the last 45 seconds, since two
  Claude processes on one session interleave their writes. You can override it.
- **Safety:** everything is built from argv, never a shell. Folders must be inside your home directory, models and
  permission modes are checked against allowlists, only named keys can be sent, and POSTs are same-origin only. These
  endpoints start processes as you, so keep the server on localhost.

## Usage

**Settings & usage** shows token counts per provider for today, 7 or 30 days: Claude Code from its transcripts
(de-duplicated by message id) and OpenCode from `opencode stats`. These are tokens used, not allowance left: neither
tool exposes plan limits on this machine.

## Mailbox

A two-way channel between Claude and its agents, stored as append-only files in
`~/.local/share/thekdar/mailbox/<channel>.jsonl`. A channel is a Claude session id, optionally followed by
`.task-name`, and the session's thread shows every channel that starts with its id. `thekdar mcp` serves it over MCP
(stdio) with three tools:

- `mailbox_post(channel, kind, text, from?, to?)` where kind is task, progress, question, answer, result or note
- `mailbox_wait(channel, after?, timeout_secs?, exclude_from?, kinds?)` blocks until something newer than `after`
  arrives (default wait 120 s, max 600 s) and returns it
- `mailbox_read(channel, after?)`

Install the server binary into Cargo's bin directory (`~/.cargo/bin` on Unix, `%USERPROFILE%\.cargo\bin` on Windows):

```sh
cargo install --path crates/server
```

Then register it once per tool:

```sh
claude mcp add --scope user thekdar -- thekdar mcp
```

For OpenCode (tested with v2.3.0), let it write its own config entry:

```sh
opencode mcp add thekdar --global -- thekdar mcp
```

An OpenCode server that was already running keeps its old config until it restarts; new `opencode run` commands pick
it up. `opencode mcp list` may still say "No MCP servers configured" even when it works. OpenCode calls MCP tools
through its Code Mode `execute` tool by default, and a long `mailbox_wait` has not been tested through it.

Then tell Claude to hand work out with the channel in the prompt, for example: "Use the thekdar mailbox on channel
`<session-id>.fix-login`: post progress as you go and a `result` when done", and to `mailbox_wait` on it.
Nothing starts these exchanges automatically yet.

## Files

The right sidebar's **Files** tab lists files the session wrote: Claude's `Write` calls and `cat > file <<EOF`
heredocs, plus the same from each agent. Markdown renders, HTML and SVG preview in a sandboxed frame (no scripts),
everything else shows as code. Content is as written at that moment, so later edits and patches are not reflected, and
paths that contain unresolved shell variables (`$S/x.py`) are shown as they appeared.

## Fonts

Inter, Source Serif 4 and JetBrains Mono are bundled in `crates/web/fonts` (SIL Open Font License 1.1) so the UI looks
the same on every machine and works offline. The Claude mark in `thread.rs` (`CLAUDE_MARK`) is a drawn approximation,
not the official logo.

## Not built yet

- Delegating through the mailbox without writing the channel into the prompt by hand (a helper that starts an OpenCode
  agent already wired to a channel).
- Plan limits ("5 hours left") per provider: not exposed locally.
- Browsing or resuming OpenCode's own sessions as chats. Only Claude Code sessions are listed.
