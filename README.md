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

## Run

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
(cd crates/web && trunk build --release)
cargo run -p thekdar-server        # http://127.0.0.1:4747
```

`THEKDAR_ADDR` and `THEKDAR_DIST` override the bind address and the web build directory. For UI work run
`cargo run -p thekdar-server` and `trunk serve` in `crates/web` (port 4748, proxies `/api` to 4747).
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

The composer sends a follow-up to the selected agent with `opencode run -s <session>`. The endpoint starts an
agent that can run tools, so it only accepts same-origin POSTs and binds to localhost by default. Do not expose it
beyond localhost without adding authentication.

## Not built yet

Messaging the Claude orchestrator, and the two-way mailbox (task, wait, progress, question, result) with MCP
servers for Claude Code and OpenCode.
