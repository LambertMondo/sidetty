# sidetty — "Agents" panel and agent registration protocol

Status: **version 1**. French version: [agents.fr.md](agents.fr.md).

## 1. Goal

See at a glance which AI agents are working for the active project (Claude Code sub-agents,
background AI CLIs such as `agy`, `codex exec`, `claude -p`…) and, with one click, watch them
work live.

Principles:
- **Zero-cooperation detection** for the most common case (Claude Code sub-agents, read right where
  Claude Code already writes them).
- **Open, minimal protocol** for everything else: plain files in a directory, nothing else (no
  server, no socket, no extra dependency), usable from any tool.
- **A launcher provided by sidetty** so AI tools only have one rule to follow: prefix their
  commands. They never hand-craft the format.
- **Strict parity**: both flavours read the same sources with the same rules and ship the same
  launcher.
- **Lightweight**: one directory scan per second, incremental log reading, nothing running in the
  background when no agent is active.

## 2. Interface

### 2.1 The panel

- Location: in the sidebar, **between "Projects" and "Git"**, in both flavours.
- Visible **only when the active project has at least one active agent** (defined in §5). It
  disappears after a **30 s** grace period once the last active agent stops, so you can see the
  final status (`✓` / `✗`) and still click it.
- While visible, it also lists project agents that finished less than 10 minutes ago.
- One row per agent: status, name, tool, duration.
  ```
  ╭ Agents (2) ─────────────────────────╮
  │ ⠹ Parser review         codex 12 min │
  │ ⠼ Security review       claude 3 min │
  │ ✓ Read README           claude  40 s │
  ╰──────────────────────────────────────╯
  ```
  States: animated spinner = running; `✓` = succeeded; `✗` = failed; `■` = stopped by user;
  `?` = interrupted or no updates (§5). Order: running first, then newest to oldest.
- Height: one row per agent, **5 rows maximum**, scrolling beyond that.
- Keyboard (TUI): the section joins the sidebar `Tab` cycle (Projects → Agents → Git → Graph;
  skipped when hidden); `↑ ↓` to move, `Enter` to open. Mouse: click a row. GTK: click a row.
  One command-palette entry `"Agents: …"` per visible agent.
- Shortcut **`Alt+Shift+A`** (both flavours): jumps to the Agents panel (TUI: focuses the section;
  GTK: focuses the list); when no agent is visible, opens the project history (§2.4).

### 2.2 Watching an agent work (discussion view)

- Clicking an agent opens (or brings to the front) a **`◆ <name>`** tab, just like diff tabs.
- The tab tails the log **live**: new entries appear at the bottom; auto-scroll pauses when you
  scroll up and resumes when you return to the bottom.
- On open, only the **last 2 MiB** of the log are read; afterwards, incremental reads continue from
  the last byte offset (every 250–500 ms, only for open tabs). Each read handles up to 2 MiB.
  The viewer marks lines longer than 2 MiB and skips to the next newline. The log on disk
  stays intact. If the tailed file shrinks
  (rewritten), the view resets and re-detects from the start. Beyond 5,000 kept entries in a tab,
  the oldest entries are pruned back down to 4,000.
- The tab stays open when the agent finishes; a final entry shows the outcome
  (`✓ Finished in 12 min`, `✗ Exit code 1`, `? No updates for 20 min`).
- **Common entry model** (identical in both flavours): the tailer emits width-independent typed
  entries (`prompt`, `thinking`, `text`, `tool`, `result`, `error`, `plain`, `end`), which each
  frontend renders in its native style:
  - **Prompt (`prompt`)**: `▶ Prompt` header (accent, bold) followed by the prompt rendered as
    Markdown. Collapsed by default to the **first 8 source lines** with a muted
    `… (N more lines · e: show all)` line. Pressing **`e`** (or clicking the toolbar toggle button in
    GTK) expands or collapses all prompts in the tab.
  - **Thinking (`thinking`)**: muted italic `· thinking` when empty, otherwise muted italic text
    indented by 2 columns.
  - **Responses (`text`)**: full Markdown rendering (headings, lists, task lists, code blocks,
    blockquotes, tables) using the shared Markdown engine (proportional font in GTK).
  - **Tool calls (`tool`)**: `⚙ <tool>` in bold + summary (amber/yellow, monospace in GTK), with
    whitespace runs collapsed and length capped at 200 characters. Task-list tools (`TodoWrite`,
    `update_steps`) render as task lists (`✓`, `▸`, `○`, up to 30 tasks then `… (N more tasks)`).
  - **Tool results (`result` / `error`)**: `↳ ` + first 12 cleaned lines (leading `Created At:` /
    `Completed At:` headers and ANSI sequences stripped), then `… (N more lines)`; grey, or red on
    error; monospace in GTK.
  - **Plain text (`plain`)**: raw line with ANSI sequences stripped, `\r` handled, capped at 4,000
    characters (monospace in GTK).
  - Long lines wrap while preserving indentation; a blank line precedes `prompt`, `thinking`,
    `text`, and `end` entries (except at the top).
- **Tab navigation and actions**:
  - **`e`** (toolbar toggle button in GTK): expands or collapses long prompts.
  - **`c`** (toolbar toggle button in GTK): **compact mode** (per tab, not persisted). Hides
    `result` entries while keeping everything else (prompt, thinking, responses, tool calls, and
    `error` entries). Appends `· compact` to the tab header and anchors the top visible entry.
  - **`n` / `N`**: jumps to the next / previous **landmark** (`prompt`, `text`, `error`) and places
    it at the top of the viewport. Jumping upward pauses auto-follow; reaching the bottom resumes it.
  - **`x`** (`process-stop-symbolic` button in GTK, shown only when the agent is stoppable):
    requests stopping the agent (§2.5).
- **Automatic detection and decoders**:
  - **Claude Code sub-agents** (source A, `.jsonl`): first `user` text message → `prompt`
    (subsequent ones → `text`); `thinking` blocks (content displayed), `text`, `tool_use` (`Bash` →
    command, `Read`/`Edit`/`Write` → path, `Grep`/`Glob` → pattern, `WebFetch` → URL, `Agent` →
    description, `TodoWrite` → task list, others → sorted compact JSON) and `tool_result`;
    `attachment`, `api-request*`, and unknown types ignored.
  - **Generic agents** (`output.log`): the format is **auto-detected** from the first event
    recognised among the first 50 non-empty lines (at most 1 MiB) — the `log_format` hint is no
    longer needed for formatting. A CLI may print warnings before its stream starts: they are shown
    as plain text while nothing else has arrived, then the view restarts with the right decoder:
    - `{"type": "system", "subtype": "init", …}` → **`claude -p --output-format stream-json
      --verbose` stream**: same `assistant`/`user` decoding as Claude Code, model read from `init`,
      `result` events handled (errors, or fallback `text` if the last emitted entry is not `text`),
      prompt extracted from `command` in `agent.json`;
    - `{"event": "init", "conversation_id": "…", …}` → **`agy --output-format stream-json` agent**:
      model read from `init.model`. If a transcript exists under
      `~/.gemini/antigravity-cli/brain/<conversation_id>/.system_generated/logs/`
      (`transcript_full.jsonl`, else `transcript.jsonl`), the tab reads it read-only (`USER_INPUT`
      prompt, `PLANNER_RESPONSE` thinking/text/tool calls, `GENERIC` results, `ERROR_MESSAGE`
      errors); otherwise, after 10 s or once the agent finishes, it falls back to `output.log`
      (prompt from `command`, `text_delta` accumulation, tools and results). In both cases, when the
      agent fails, the reason carried by the final `result` event of `output.log` (credits exhausted,
      network, interruption…) is shown as an `error`;
    - `{"type": "thread.started", "thread_id": "…"}` → **`codex exec --json` stream**: `agent_message`
      → `text`, `reasoning` → `thinking`, `command_execution` (shell wrapper removed), `file_change`,
      `mcp_tool_call`, `collab_tool_call`, `web_search` and `todo_list` → `tool`, their output →
      `result` / `error`, `error` and `turn.failed` → `error`; prompt extracted from `command`;
    - anything else → **plain text** (`plain`), with prompt extracted from `command` if present.
  - The model detected from the init line is shown in the tab header when `agent.model` is absent.

### 2.3 Other projects

In the "Projects" list, an **inactive** project that has active agents displays a `⚙ N` badge.

### 2.4 History

Command-palette entry **"Agents: project history"**: the last 20 agents for the active project
(all states), letting you reopen a log even when the panel is hidden.

### 2.5 Stopping an agent

An agent can be stopped from sidetty (key **`x`** in its tab, stop button in GTK, or command-palette
entry **"Agents: stop \"…\""** for each stoppable agent of the active project) **only** when all of
the following hold:

- **generic** source (Claude Code sub-agents do not expose a usable PID);
- state is `running`;
- both `pid` and `pid_start` are present in `agent.json`, with `2 <= pid <= 2^31 - 1` and different
  from sidetty's own PID;
- the process still exists and field 22 (`starttime`) of `/proc/<pid>/stat` still matches
  `pid_start` (checked right before sending the signal to guard against PID reuse).

The signal is always sent to that single PID, never to a process group, and always after
confirmation:

1. First request: confirmation then **`SIGTERM`**. The `agent` launcher observes the terminated
   command and records `cancelled` ("■ Stopped by user").
2. Repeat request within **5 s**: toast indicating that a stop was already requested.
3. Repeat request after **5 s** or more while still alive: confirmation to force-stop with
   **`SIGKILL`**.

## 3. Source A — Claude Code sub-agents (read-only, zero cooperation)

Observed on real installations (recent Claude Code):

- Root directory: `$CLAUDE_CONFIG_DIR` if set, otherwise `~/.claude`.
- Per session: `<root>/projects/<encoded path>/<session id>/subagents/` contains, for each
  sub-agent, `agent-<id>.meta.json` and `agent-<id>.jsonl`.
- `<encoded path>`: Claude Code's working directory where every non-alphanumeric character becomes
  `-` (`/home/a/.config/x` → `-home-a--config-x`). **This encoding is ambiguous** (both `/` and
  `.` become `-`): it is used only for pre-selection, while the `cwd` field inside the log is
  authoritative.
- `meta.json` (observed fields): `agentType` (e.g. `code-reviewer`, `web-fetch`, `fork`),
  `description` (short text, ideal for the display name), `requestShape` (`foreground` /
  `background`), `model` or `pickedEffortModel`, `toolUseId`, `spawnDepth`, `isFork`, and once
  finished `finished: true` (plus `stoppedByUser: true` if stopped by the user). **`finished` is
  absent while the sub-agent is running**, and also if the session was killed — hence the
  freshness rule in §5.
- `.jsonl`: one JSON line per event, appended as work progresses; each line carries `type`,
  `timestamp`, `cwd`, `sessionId`, `agentId`, and `message.content` (string or list of `text` /
  `thinking` / `tool_use` / `tool_result` blocks).

Matching to a sidetty project `P`:
1. pre-selection: subdirectories of `<root>/projects/` whose name starts with `encode(P)` (covers
   sessions started inside a subdirectory of `P`);
2. only sessions modified within the last 24 hours are inspected;
3. verification: the `cwd` from the first log entry is `P` or a path inside `P` (compared by path
   components, never by raw string prefix);
4. if several open projects match (nested projects), the deepest one wins.

Mapping to the common model: name = `description`; tool = `claude` (+ `agentType` in tooltip or
subtitle); model = `model` / `pickedEffortModel`; start = `timestamp` of the first entry; end =
mtime of `.meta.json` when `finished` is true.

*This format is not a public Claude Code interface: the reader must be tolerant (missing fields
and unknown types ignored) and isolated in a dedicated module so it is easy to adapt.*

## 4. Source B — sidetty generic protocol, version 1

### 4.1 Location

- Directory: `$SIDETTY_AGENTS_DIR` if set, else `$XDG_STATE_HOME/sidetty/agents`, else
  `~/.local/state/sidetty/agents`. Created with mode `0700`; files with mode `0600`.
- One subdirectory per agent, named after its ID: `YYYYMMDDTHHMMSSZ-<6 random hex chars>`
  (e.g. `20261127T201530Z-4f3a9c`): unique and chronologically sorted.
- Contents of the subdirectory:
  - `agent.json`: metadata record (required);
  - `output.log`: append-only log (required, may be empty).

### 4.2 Record `agent.json`

```json
{
  "protocol": 1,
  "id": "20261127T201530Z-4f3a9c",
  "name": "Parser review",
  "tool": "codex",
  "model": "example-model",
  "project": "/home/user/projects/sidetty",
  "cwd": "/home/user/projects/sidetty",
  "command": ["codex", "exec", "…"],
  "pid": 123456,
  "pid_start": 98765432,
  "started_at": "2026-11-27T20:15:30Z",
  "state": "running",
  "ended_at": null,
  "exit_code": null,
  "log": "output.log",
  "log_format": "text",
  "parent": { "tool": "claude-code", "session": "cecb2f0c-…" }
}
```

| Field | Required | Meaning |
|---|---|---|
| `protocol` | yes | `1`. Readers ignore records with a newer major version. |
| `id` | yes | Same as the subdirectory name. |
| `name` | yes | Short (≤ 60 displayed chars), describes **what** the agent is doing. |
| `project` | yes | Absolute project path (matched with the same rules as §3, steps 3 and 4). |
| `started_at` | yes | UTC RFC 3339 timestamp (`Z`). |
| `state` | yes | `running`, `succeeded`, `failed` or `cancelled`. |
| `log` | yes | Filename **inside** the subdirectory (no `/`, no `..`). |
| `tool`, `model` | no | Program and model, for display. |
| `cwd`, `command` | no | Working directory and argv (truncated to 20 args / 2,000 chars). |
| `pid` | no* | Process to monitor. *Strongly recommended when `state = running`. |
| `pid_start` | no | Field 22 of `/proc/<pid>/stat` at launch: prevents false positives on PID reuse. |
| `ended_at`, `exit_code` | no | Populated on completion. |
| `log_format` | no | `text` (default) or `stream-json` (kept for compatibility: format is auto-detected from the log). |
| `parent` | no | Who launched the agent (tool, session), informational. |

Write rules:
- Always **atomic**: write `agent.json.tmp` then rename to `agent.json`.
- Never drop unknown fields on update (read, modify, rewrite).
- The log is **append-only**; never truncate or rewrite it.

Read rules:
- Unreadable or incomplete record (write in progress) → skipped on this pass, retried on the next.
- Unknown fields ignored; wrong-typed values → treated as absent.
- Displayed strings sanitised: control characters removed, length bounded.
- sidetty never executes anything coming from these files and only reads files located inside the
  agent's own subdirectory. **Documented exception**: when a generic log is recognised as an `agy`
  stream with a `conversation_id` strictly matching `^[0-9A-Za-z-]{1,64}$`, sidetty may read
  `transcript_full.jsonl` (or `transcript.jsonl`) read-only at the constructed path
  `~/.gemini/antigravity-cli/brain/<conversation_id>/.system_generated/logs/`, provided its
  canonical path stays within the canonical `brain` directory (symlinks escaping it are rejected)
  and with the same read bounds (last 2 MiB then incremental reads).

### 4.3 Cleanup

sidetty deletes subdirectories of finished (or interrupted) agents older than
`agents_retention_days` days (default **7**), at startup and once every hour. It never deletes a
running agent whose process is still alive. Multiple instances (GTK and TUI open at the same time)
can clean up concurrently: errors (directory already removed) are ignored.

## 5. "Active" state

| Source | Active when… | Otherwise shown as |
|---|---|---|
| Claude Code | no `finished: true` **and** log or metadata modified within the last **15 min** | `?` "no updates for …" |
| Generic | `state = running` **and** process `pid` exists (and `pid_start` matches, if given) | `?` "interrupted" |
| Generic without `pid` | `state = running` **and** log or record modified within the last 15 min | `?` "no updates for …" |

The 15-minute threshold accommodates long silent commands (tests, builds) run by an agent; it is
identical in both flavours.

## 6. The `agent` launcher

Provided by both flavours with the exact same options and behaviour:
`sidetty-tui agent …` and `sidetty agent …`.

```
agent [run] [--name NAME] [--tool TOOL] [--model MODEL] [--project DIR]
            [--format text|stream-json] -- COMMAND [ARGS…]
agent start --name NAME [--tool …] [--model …] [--project …] [--format …] [--pid PID]
agent finish ID [--exit-code N] [--state succeeded|failed|cancelled]
agent instructions
```

### 6.1 `agent [run] … -- COMMAND`

1. Resolves the agents directory (§4.1) and creates the subdirectory; defaults: `name` = program
   basename; `project` = `$SIDETTY_PROJECT`, else git root of the current directory, else the
   current directory; `tool` = program basename.
2. Spawns the command: stdin **inherited**; stdout and stderr piped; the child receives `SIGTERM`
   if the launcher dies (`PR_SET_PDEATHSIG`).
3. Writes `agent.json` (`state = running`, child `pid` and `pid_start`).
4. **Tees output**: forwards child stdout to its own stdout **and** to `output.log`; forwards
   child stderr to its own stderr **and** to `output.log`. The log only receives whole lines: while
   one stream is in the middle of a line, the other stream's lines wait for it to end, so a stdout
   line and a stderr line never get mixed. A line longer than 64 KiB is written in pieces, and the
   other stream still waits until it ends. A last line without a newline gets one when the stream
   closes. The caller (e.g. an AI tool's Bash tool) receives output as usual.
5. Relays `SIGINT`, `SIGTERM` and `SIGHUP` to the child.
6. On exit: `state` = `succeeded` (exit 0), `failed` (non-zero) or `cancelled` (killed by
   `SIGINT`/`SIGTERM`/`SIGHUP`); records `ended_at` and `exit_code`; then **exits with the same
   code** as the child (`128 + signal` if killed by a signal).
7. If registration fails (unwritable directory, etc.), the launcher prints the error once to stderr
   and **still runs the command**: visibility must never block work.

### 6.2 `agent start` / `agent finish`

For tools that cannot be wrapped (an agent running inside an existing process):
- `start` creates the record (`state = running`, `pid` = `--pid` if provided) and prints
  `ID<TAB><absolute path to output.log>` on stdout; the tool appends to the log itself;
- `finish ID` updates the record (state inferred from `--exit-code` if `--state` is omitted).

### 6.3 `agent instructions`

Prints the AI instructions snippet (§8) to stdout.

## 7. Environment variables set by sidetty in its terminals

| Variable | Value |
|---|---|
| `SIDETTY` | sidetty version (e.g. `0.1.0`): indicates you are running inside sidetty |
| `SIDETTY_PROJECT` | path of the project owning the terminal |
| `SIDETTY_AGENTS_DIR` | agents directory (§4.1) |
| `SIDETTY_AGENT_CMD` | ready-to-use launcher command: absolute path to the running flavour's executable followed by ` agent` |

These variables are added to the shell environment; existing cleanup of inherited variables
(`CLAUDECODE`, `VSCODE_*`…) is unchanged.

## 8. Instructions for AI tools

Snippet (in English, intended for LLMs), wrapped in HTML comment markers so it can be updated or
removed without touching the rest of the file:

```markdown
<!-- sidetty:agents:start -->
## Agents visible in sidetty

When the environment variable `SIDETTY_AGENT_CMD` is set, you are running inside sidetty.
Launch every long-running or background agent (another AI CLI in print mode, a sub-agent
script, a long autonomous task) through it, so the user can watch it work:

    $SIDETTY_AGENT_CMD --name "<what it does, max 40 chars>" -- <command> <args…>

The user reads the agent's output live in a tab. sidetty turns these event streams into a
readable conversation, so always launch these CLIs with exactly these output options:

    claude -p "<task>" --output-format stream-json --verbose
    codex exec --json "<task>"
    agy --print "<task>" --output-format stream-json

Other formats leave the tab empty until the end, or fill it with raw JSON. Any other program
should print plain text as it works. Launch one agent per call, directly: a script that runs
several agents, or filters or hides their output, breaks the display. If the stream is too
long for you, redirect the launcher's own output (`… -- agy … > run.jsonl 2>&1`) and read the
end of the file: the tab still shows everything.

Output still reaches you as usual and the exit code is preserved. Do not use it for short
commands (builds, tests, git). Claude Code sub-agents are detected automatically: no wrapper
needed for them.
<!-- sidetty:agents:end -->
```

Distribution — **never automatic**:
- command-palette entry **"Agents: instructions for AI tools"**: shows the snippet with two
  actions, *Copy* and *Add to…*;
- *Add to…* lists known existing **user-level** instruction files:
  `~/.claude/CLAUDE.md` (Claude Code), `~/.codex/AGENTS.md` (Codex), `~/.gemini/GEMINI.md`
  (Gemini CLI), `~/.gemini/config/GEMINI.md` (Antigravity CLI, `agy`); nothing is written without confirmation; if the markers already exist, the block
  is replaced in place, otherwise it is appended at the end;
- `agent instructions` (§6.3) for manual setup.

## 9. Settings (`config.toml`, both flavours)

```toml
agents = true                 # false: no panel, no scanning, no agent environment variables
agents_retention_days = 7     # cleanup threshold for finished agents
```

## 10. Design decisions

1. **30 s** grace period before hiding the panel when the last active agent stops.
2. **`⚙ N`** badge on inactive projects that have active agents (§2.3).
3. Project **history** in the command palette (§2.4).
4. **15 min** inactivity threshold before marking an agent as stale (§5).
5. **`agent`** launcher (subcommand of both executables) and **`SIDETTY_AGENT_CMD`** variable.
6. **7-day** retention (`agents_retention_days`).
7. **`Alt+Shift+A`** shortcut in both flavours (§2.1).
