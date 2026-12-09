# Agent CLI adapter notes

Captured on this machine for parser authors. Versions below are the installed CLIs. Claims marked **from docs, unverified locally** were not exercised here. OpenCode and Pi were not given a prompt. Their help text is in `tests/fixtures/`. A claim in those two sections is marked **proven by help text** or **from official docs, not run locally**.

## Decisions

- OpenCode 2.4.2 and Pi 1.7.0 were installed only into throwaway directories, for `--version` and `--help`. No prompt was sent.
- Live runs, each in a fresh empty temp directory, never inside a repo:
  - Claude Code, 2 runs, both exit 0. Flags below. `--strict-mcp-config` with no `--mcp-config`, so user MCP config was not added for the run. User `SessionStart` hooks still ran.
  - Codex text, attempt 1: `codex exec ... -a never` rejected (`-a` is not an `exec` flag). Exit 2. One retry without `-a`, exit 0.
  - Codex tool run: exit 0, using `--dangerously-bypass-approvals-and-sandbox`.
- Did not pass `--model`, a system prompt, or an MCP server on any live run. Those mechanisms are from help text or docs only.
- Did not resume a session (that would be another live run). Resume flags are from help; the id field is from the fixtures.
- Codex runs used `--ephemeral` and `--ignore-user-config`, so they did not load `~/.codex/config.toml` and did not write a resumable session file (help text). Auth still uses `CODEX_HOME`.
- Redacted absolute home paths in the Claude JSONL to `<redacted-home>`. Codex streams had none. Session ids are unchanged.

## What a tool call's `summary` holds

A `tool_call` event's `summary` is what the app's "What happened" turns into a sentence (`plan/07` §3), so it holds the one argument that says what the call does, on one line (cut at 300 characters): the file (`file_path`, `filePath`, `path`, `notebook_path`), the command, the pattern or query, the address, a sub-agent's description, and for zerohead's own tools the page, the query, the status or the title. `summary::tool_input` does this for Claude Code, OpenCode, Pi and Cursor, and for Codex's MCP calls; Codex's `command_execution` keeps its command, its `web_search` its query, and a `file_change` lists the paths of its changes. A tool the table does not know, or a known one without its argument, keeps the whole input as one line, as before. Secrets configured on the agent are still replaced in every summary before it is stored. Tool results keep their own summary of the output; the app never says it.

The parsers' output for the captured and documented fixtures is stored as JSON in `web/src/lib/fixtures/events/`, and a test in each parser (`the_web_app_reads_what_this_parser_says_of_the_fixtures`) fails when a file is out of date; `ZEROHEAD_UPDATE_FIXTURES=1 cargo test -p zerohead-runner` rewrites them. The app's tests say those events in words.

## Proxy settings of the child

Every child process an adapter starts (Claude Code, Codex, OpenCode, Cursor, Pi and `process`) inherits the server's environment, including `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY`, so the agent's own traffic to its model provider still uses the owner's proxy. Because the agent calls zerohead's `/mcp` on loopback with the per-run token, `platform::command` sets `NO_PROXY` and `no_proxy` to whatever the server's `NO_PROXY` and `no_proxy` list plus `127.0.0.1`, `localhost` and `::1` (each once), so that request is never proxied. The agent's `env` setting is applied after this, so an owner can replace `NO_PROXY` on purpose. Proven with the fake agent for all six adapters that start a program; whether each real CLI honours `NO_PROXY` is its own behaviour and is unverified.

## The zerohead CLI's variables

Every adapter here that starts a program and has a tool endpoint sets two more variables on the child, last, after its own (`src/agent_session.rs`; `plan/05` §5, "The zerohead CLI inside a run"):

| Adapter | `ZEROHEAD_AGENT_SESSION` | `ZEROHEAD_BIN` | The token also in |
|---|---|---|---|
| `claude_code` | yes | yes | the `--mcp-config` file only |
| `codex` | yes | yes | `ZEROHEAD_MCP_TOKEN` (as before) |
| `opencode` | yes | yes | `ZEROHEAD_MCP_TOKEN` (as before) |
| `pi` | yes | yes | `ZEROHEAD_MCP_TOKEN` (as before) |
| `cursor` | yes | yes | `ZEROHEAD_MCP_TOKEN` (as before); nothing new in `~/.cursor` |
| `process` | yes | yes | the `ZEROHEAD_MCP_TOKEN_FILE` file only |
| `http` | no (no program) | no | the request body (as before) |

The session file is `{"url", "token"}` in a private folder of the user's temporary folder, removed when the run ends. Codex's default `--sandbox workspace-write` restricts the network of its shell commands (the recorded rollout says "network restricted"), so `zerohead agent` may not reach the endpoint there; `danger-full-access` or `bypass_approvals_and_sandbox` lets it. Tests: `tests/agent_session.rs`.

## Claude Code 2.1.332

Binary help: `tests/fixtures/claude/help/help.txt`. `claude -p --help` is the same option list with the subcommand section removed (`tests/fixtures/claude/help/print-help.txt`).

### Command

Text fixture `tests/fixtures/claude/stream/text.jsonl` (17 lines, exit 0, empty stderr). Working directory was the empty temp dir (there is no `--cd` flag):

```
claude -p \
  --output-format stream-json \
  --verbose \
  --max-turns 1 \
  --tools "" \
  --permission-mode dontAsk \
  --permission-prompts none \
  --strict-mcp-config \
  "Reply with exactly: ok"
```

Tool fixture `tests/fixtures/claude/stream/tool.jsonl` (19 lines, exit 0, empty stderr):

```
claude -p \
  --output-format stream-json \
  --verbose \
  --permission-mode bypassPermissions \
  --permission-prompts none \
  --allowedTools Bash \
  --max-turns 3 \
  --strict-mcp-config \
  'Run the shell command "echo hi" once, then reply with exactly: done'
```

`--output-format stream-json` is real-time JSONL and only works with `--print` / `-p` (help.txt lines 145–149, 170–174). These runs also passed `--verbose`. Help only says that flag overrides the verbose setting (help.txt line 259). The headless docs say to pair it with `stream-json` (**from docs, unverified locally** whether the flag is required). These fixtures do not include `--include-partial-messages`, so there are no `stream_event` lines. Help says that flag emits partial chunks and only works with `--print` and `stream-json` (help.txt lines 119–121).

### Working directory, model, system prompt

- Working directory is the process cwd. Text init `cwd` and `original_cwd` are the temp dir (`text.jsonl` line 13). `--add-dir` adds more directories (help.txt line 10). No cwd flag.
- Model: `--model <model>` (help.txt lines 134–137). Not passed. Init `model` was `claude-sonnet-5-5` (text.jsonl line 13).
- System prompt replacement: `--system-prompt <prompt>` (help.txt line 233). Addition: `--append-system-prompt <prompt>` (help.txt lines 25–26). Neither was passed. Not visible as its own event in these streams.

### MCP for one run

Per-run flag is `--mcp-config <configs...>` (JSON files or strings) plus `--strict-mcp-config` to ignore every other MCP config (help.txt lines 132–133 and 231–232).

HTTP bearer shape, **from docs, unverified locally** (https://code.claude.com/docs/en/mcp): a `--mcp-config` value is `{"mcpServers":{"name":{"type":"http","url":"https://example.com/mcp","headers":{"Authorization":"Bearer <token>"}}}}`. Docs say a `url` without `type` is skipped and reported on the init event's `mcp_server_errors` field. Not present in these fixtures.

The persistent form, proven by help, is not per-run: `claude mcp add --transport http <name> <url> --header "Authorization: Bearer ..."` (`tests/fixtures/claude/help/mcp-add-help.txt` lines 7–10).

Observed: text run (`--tools ""`) has `mcp_servers: []` (text.jsonl line 13). Tool run still connected a plugin server despite `--strict-mcp-config`: `mcp_servers` contains `{name: a plugin MCP server, status: connected, source: plugin}` (tool.jsonl line 13). Plugin tools also appear in `tools` (`mcp__a plugin MCP server__plan`).

### Permissions

Help (`--permission-mode`, help.txt lines 150–153): `acceptEdits`, `auto`, `bypassPermissions`, `manual`, `dontAsk`, `plan`.

- Text run used `dontAsk` and `--permission-prompts none` (help.txt lines 154–160: `none` denies anything that would prompt). Init `permissionMode` is `dontAsk`, `tools` is `[]` because `--tools ""` (help.txt lines 256–258: `""` means no built-in tools). No tool call in the fixture.
- Tool run used `bypassPermissions` and `--allowedTools Bash`. Init `permissionMode` is `bypassPermissions` and `sandbox_enabled` is false (tool.jsonl line 13). The Bash call ran. `tool_result_meta` records `permission_decision.decision: accept`, `source: config`, `reason_type: mode` (tool.jsonl line 16).
- `--dangerously-skip-permissions` is the other unattended bypass (help.txt lines 70–72). Not used.
- Help says non-interactive mode skips the workspace trust dialog (help.txt lines 170–174). No trust prompt was observed.

### Resume and session id

`--resume [session id or name]` (help.txt lines 210–212). Also `-c` / `--continue` for the most recent conversation in the current directory (help.txt lines 68–69), `--session-id <uuid>` to choose the id up front (help.txt lines 225–226), `--fork-session` to resume under a new id (help.txt lines 103–105). `--no-session-persistence` (print only) disables resume (help.txt lines 143–144). Not passed, so these sessions were persisted. Resume itself was not run.

The id is `session_id` on every event in both fixtures, including init (text.jsonl line 13, `ebfa163b-7a3d-4cc4-a767-ed15ab0febda`).

### Turn and time limits

- `--max-turns` is **not** in the captured `--help` text. It is accepted: the text command included `--max-turns 1` and the result says `num_turns: 1` (text.jsonl line 17). The model also finished in one turn, so this run does not prove a cutoff. The tool command used `--max-turns 3` and finished with `num_turns: 2` (tool.jsonl line 19). No `error_max_turns` event was observed.
- `--max-budget-usd` is help-documented and print-only (help.txt lines 131–132). Not used.
- No wall-clock limit flag in the captured help.

### Events

One JSON object per line. Ignore unknown `system` subtypes. User hooks made the text stream large: `commands_changed` on text.jsonl line 14 is a full slash-command catalog.

| What | Where in the fixtures |
| --- | --- |
| Session start | `type: system`, `subtype: init` (text.jsonl line 13, tool.jsonl line 13). Fields used above: `session_id`, `cwd`, `original_cwd`, `model`, `permissionMode`, `tools`, `mcp_servers`, `sandbox_enabled`, `claude_code_version`. |
| Hook noise | `system` / `hook_started` then `hook_response` (text.jsonl lines 1–12, same pattern on the tool run). `hook_started` keys: `hook_id`, `hook_name`, `hook_event`, `session_id`, `uuid`. `hook_response` adds `exit_code`, `outcome`, `output`, `stdout`, `stderr`. These runs had six `SessionStart:startup` hooks. `--bare` skips user hooks (help.txt lines 40–59); not used. |
| Assistant text | `type: assistant`. Text is `message.content[]` entries with `type: text` and `text`. Text run line 15 is `ok`. Tool run line 17 is `done`. Also `message.model`, `message.id`, `message.usage`, `message.role`. `message.stop_reason` was null; the turn stop is on the result. |
| Tool call | `type: assistant`, `message.content[]` entry `type: tool_use` with `id`, `name`, `input` (tool.jsonl line 14). Observed `name: Bash`, `input.command: "echo hi"`, `input.description`. Top-level `wire_tool_inputs` maps that tool id to the same input object. |
| Tool result | `type: user`, `message.role: user`, `message.content[]` entry `type: tool_result` with `tool_use_id`, `content`, `is_error` (tool.jsonl line 16). Observed `content: "hi"`, `is_error: false`. Sibling fields: `tool_use_result` (`stdout`, `stderr`, `interrupted`, `isImage`, `noOutputExpected`) and `tool_result_meta` (permission decision). |
| Final result | `type: result`, `subtype: success` (text.jsonl line 17, tool.jsonl line 19). `result` is the final text (`ok` / `done`). Also `is_error: false`, `num_turns`, `stop_reason: end_turn`, `terminal_reason: completed`, `duration_ms`, `duration_api_ms`, `permission_denials: []`. |
| Token usage | On each `assistant.message.usage` and on `result.usage` (`input_tokens`, `output_tokens`, `cache_creation_input_tokens`, `cache_read_input_tokens`, plus cache and server-tool details). Per-model rollup: `result.modelUsage.<model>` with `inputTokens`, `outputTokens`, `cacheReadInputTokens`, `cacheCreationInputTokens`, `contextWindow`, `costUSD`. The tool result includes a `claude-haiku-5-5` entry as well as `claude-sonnet-5-5`. |
| Cost | `result.total_cost_usd` (text 0.0299439, tool 0.1393071) and `result.modelUsage.<model>.costUSD`. |
| Rate limit | `type: rate_limit_event`, `rate_limit_info` (text.jsonl line 16; tool.jsonl lines 15 and 18). Observed `status: allowed`, `rateLimitType: five_hour`, `resetsAt` (unix seconds), `isUsingOverage`, `overageStatus`, `overageDisabledReason`, and `unifiedWindows.five_hour` / `seven_day` each with `utilization`, `resetsAt`, `status`. Utilization was about 0.19 / 0.02 on the text run. This is not an error event. |
| Errors | No error event in these fixtures. `result.is_error` was false and `subtype` was `success`. |

`session_id` is also on `assistant`, `user`, `rate_limit_event`, and `result`.

### Exit codes

Both successful runs exited 0. No model-error exit was observed.

## Codex CLI 0.172.0

Top-level help: `tests/fixtures/codex/help/help.txt`. Headless command is `codex exec` (alias `e`), help in `tests/fixtures/codex/help/exec-help.txt`.

### Command

`--json` prints JSONL on stdout (exec-help.txt lines 118–119). Use `--color never`.

Text fixture `tests/fixtures/codex/stream/text.jsonl` (4 lines, exit 0):

```
codex exec --json --color never --skip-git-repo-check --ephemeral \
  --ignore-user-config -s read-only -C <empty-temp> \
  "Reply with exactly: ok"
```

The attempt that added `-a never` exited 2 with stderr `error: unexpected argument '-a' found`. `--ask-for-approval` is on the top-level command (help.txt lines 113–119), not on `codex exec`.

Tool fixture `tests/fixtures/codex/stream/tool.jsonl` (6 lines, exit 0):

```
codex exec --json --color never --skip-git-repo-check --ephemeral \
  --ignore-user-config --dangerously-bypass-approvals-and-sandbox \
  -C <empty-temp> \
  'Run the shell command "echo hi" once, then reply with exactly: done' \
  </dev/null
```

Both successful runs wrote this exact line to stderr: `Reading additional input from stdin...`. It still happened when stdin was `/dev/null`. Help (exec-help.txt lines 14–16): if the prompt is omitted or is `-`, the prompt is read from stdin; if stdin is piped **and** a prompt argument is set, stdin is appended as a `<stdin>` block. A control plane should close stdin. These fixtures have no stdin block (stdin was empty).

### Working directory, model, system prompt

- Working directory: `-C` / `--cd <DIR>` (exec-help.txt lines 75–76). Both runs passed `-C` pointed at the empty temp dir. `--add-dir` adds writable dirs (exec-help.txt lines 81–82). Outside a git repo, `--skip-git-repo-check` was required (exec-help.txt lines 93–94); both runs passed it and were accepted.
- Model: `-m` / `--model` (exec-help.txt lines 46–47). Not passed. **The JSONL has no model field.**
- No system-prompt flag in `codex exec --help`. **From docs, unverified locally** (config reference): `model_instructions_file` replaces built-in instructions. Set it for one run with `-c`, which help says overrides `~/.codex/config.toml` using a dotted TOML path (exec-help.txt lines 19–25): `-c 'model_instructions_file="/path/to/instructions.txt"'`. `AGENTS.md` is the other documented instruction channel, not a CLI flag. These runs also passed `--ignore-user-config`, which skips that file (exec-help.txt lines 103–104).

### MCP for one run

Persistent registration, from `codex mcp add --help` (`tests/fixtures/codex/help/mcp-add-help.txt`):

```
codex mcp add <name> --url <https-url> --bearer-token-env-var <ENV_VAR>
```

`--url` is the streamable HTTP server (lines 25–26). `--bearer-token-env-var` is the env var read for a bearer token and is valid only with `--url` (lines 28–30). This writes config; it is not limited to one run.

Per-run override is `-c` (exec-help.txt lines 19–25). **From docs, unverified locally** (config sample and the advanced-config note that `-c` uses dotted keys such as `mcp_servers.context7.enabled=false`):

```
-c 'mcp_servers.example.url="https://example.com/mcp"' \
-c 'mcp_servers.example.bearer_token_env_var="MCP_TOKEN"'
```

Docs say the env var's value is sent as `Authorization: Bearer <token>`. Static headers are `http_headers`; headers taken from env vars are `env_http_headers`. A raw `bearer_token` config field is rejected by the binary string `uses unsupported bearer_token; set bearer_token_env_var` (seen in the installed binary, not in a live run). These runs did not start an MCP server. `--ignore-user-config` means user `mcp_servers` were not loaded.

### Permissions

`codex exec` sandbox flag `-s` / `--sandbox`: `read-only`, `workspace-write`, `danger-full-access` (exec-help.txt lines 59–62). The text run passed `-s read-only` and made no command, so the sandbox was not shown denying anything.

Unattended execution that skips prompts and the sandbox: `--dangerously-bypass-approvals-and-sandbox` (exec-help.txt lines 67–69). The tool run used it. The shell item ran `/usr/bin/zsh -lc 'echo hi'` with `exit_code: 0` and `aggregated_output: "hi\n"` (tool.jsonl lines 3–4).

There is no `-a never` on `exec`. **From docs, unverified locally**: config key `approval_policy` (`on-request` or `never`, matching top-level help.txt lines 116–119) can be set with `-c 'approval_policy="never"'`. Not tried. Top-level `--approve-for-me` is also absent from `exec` help.

### Resume and session id

`codex exec resume [SESSION_ID] [PROMPT]` with `--json` (`tests/fixtures/codex/help/exec-resume-help.txt` lines 1–11 and 89–90). `--last` resumes the newest recorded session (line 22–23). The id is a UUID or a thread name (lines 6–8).

In the stream the id is `thread_id` on the first event only: `type: thread.started` (text.jsonl line 1, `01a22387-9cae-7472-86d2-42f40765f76d`; tool.jsonl line 1). Later events do not repeat it.

`--ephemeral` does not persist session files (exec-help.txt lines 100–101). These runs used it, so `exec resume` of these ids was not attempted and should be assumed to fail. Interactive `codex resume` is a separate command (`tests/fixtures/codex/help/resume-help.txt`) and has `--include-non-interactive`; `exec resume` help does not.

### Turn and time limits

No turn-limit or wall-clock flag in `codex exec --help`. None observed in the streams.

### Events

| What | Where |
| --- | --- |
| Session start | `{"type":"thread.started","thread_id":"..."}` (line 1 of each fixture). |
| Turn start | `{"type":"turn.started"}` (line 2). No other fields. |
| Assistant text | `type: item.completed`, `item.type: agent_message`, `item.text` (text.jsonl line 3 is `ok`; tool.jsonl line 5 is `done`). Also `item.id` (`item_0`, `item_1`). |
| Tool call and result | One `command_execution` item, first `item.started` then `item.completed` (tool.jsonl lines 3–4). Fields: `id`, `command`, `aggregated_output`, `exit_code`, `status`. Started as `status: in_progress`, `exit_code: null`, empty output. Completed as `status: completed`, `exit_code: 0`, `aggregated_output: "hi\n"`. No separate tool-result event. |
| Final result | No dedicated result event. The last assistant text is the `agent_message` item. Then `type: turn.completed` (text.jsonl line 4, tool.jsonl line 6). |
| Token usage | `turn.completed.usage`: `input_tokens`, `cached_input_tokens`, `cache_write_input_tokens`, `output_tokens`, `reasoning_output_tokens`. Text run: input 18181, cached 10752, output 5. Tool run: input 36435, cached 28800, output 47. |
| Cost | Not in these streams. |
| Rate limit / usage window | Not in these streams. |
| Errors | Not in these streams. The only failure observed was the flag parse error on stderr, exit 2, empty stdout. |

### Exit codes

Successful JSON runs: 0. Rejected flag (`-a` on `exec`): 2. No model-error exit was observed.

## OpenCode 2.4.2

Version string is `opencode v2.4.2` (`tests/fixtures/opencode/help/version.txt`). Help files are under `tests/fixtures/opencode/help/`. No prompt was sent, so there is no captured stream and no `tests/fixtures/opencode/stream/`. The v2.4.2 CLI docs publish no example JSON lines for `opencode run --format json`.

Documentation claims below are the files at tag `v2.4.2` in https://github.com/anomalyco/opencode. The same pages are published on https://opencode.ai/docs. Each docs citation uses the tag file.

- Commands: https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/cli/commands.mdx
- CLI intro: https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/cli/index.mdx
- Provider auth: https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/cli/providers.mdx
- Config: https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/config.mdx
- MCP: https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/mcp-servers.mdx
- Permissions: https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/permissions.mdx
- Agents: https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/agents.mdx
- Instructions: https://github.com/anomalyco/opencode/blob/v2.4.2/services/site/src/docs/content/instructions.mdx

### Command

**Proven by help text** (`run-help.txt` lines 5 and 17): `opencode run` takes the message as arguments, and `--format` accepts `default` or `json`. **From official docs, not run locally** (commands.mdx): `--format json` emits newline-delimited JSON. The page shows the command and does not show an object, a field name, or which stream receives the lines. This command was not executed:

```
opencode run --standalone --format json --model <provider/model> --auto "<prompt>"
```

`--standalone` runs a private server instead of the background service (`run-help.txt` line 31, **proven by help text**). **From official docs, not run locally** (cli/index.mdx): the default is one shared background server that owns sessions, configuration, integrations, permissions, and tool execution. Use `--standalone` when this process must see the environment and the working directory's config. `--server <url>` connects to an existing server instead (`run-help.txt` line 32).

`opencode serve` exists (`serve-help.txt`). It is a server, not the one-shot JSON path. Its captured help lists `--hostname`, `--port`, `--service`, and `--stdio` with empty descriptions, and `--cors` as an extra CORS origin. It was not started. `opencode acp` is an Agent Client Protocol server (`acp-help.txt`). **From official docs, not run locally** (commands.mdx): it speaks ACP on stdin and stdout until the client closes the connection. It is not `run --format json`.

### Working directory, model, provider, system prompt

- Working directory for a headless run is the process cwd. **Proven by help text:** the root usage is `opencode <subcommand> [flags] [<directory>]` and describes `directory` as "Directory to start OpenCode in" (`help.txt` lines 5 and 8). `opencode run --help` does not list a directory flag; its only positional is the message (`run-help.txt` lines 5–8). There is no `--dir` or `-C` in either help file. **From official docs, not run locally** (cli/index.mdx): `opencode <directory>` is how the interactive CLI opens another project. Whether that positional applies in front of `run` was not tested. `--worktree` / `-w` starts a new session in a new git worktree (`run-help.txt` line 14); that is not a cwd flag.
- Model: `--model` / `-m`, format `provider/model#variant` (`run-help.txt` line 15, **proven by help text**). The provider is the part before `/`. There is no separate `--provider` flag on `run`. **From official docs, not run locally** (config.mdx): the config key `model` is `provider/model` and does not keep a `#variant`; an agent's model reference can.
- System prompt: `run --help` has no system-prompt flag (**proven by help text**, `run-help.txt` lines 10–22). **From official docs, not run locally:** an agent's `system` string replaces that agent's provider base prompt, and project instructions are still added (agents.mdx). The Markdown body of `.opencode/agents/<name>.md`, or `~/.config/opencode/agents/<name>.md`, is that system prompt. Select it with `--agent` (`run-help.txt` line 16, **proven by help text**). Additive guidance is `AGENTS.md` plus the config `instructions` array of files, globs, or URLs (instructions.mdx). `OPENCODE_DISABLE_PROJECT_CONFIG=1` skips project `AGENTS.md` and keeps the global file. There is no `--append-system-prompt`.

### MCP for one run

There is no `run` flag that attaches an HTTP MCP server for one process. **Proven by help text:** `opencode mcp add` writes configuration (`mcp-add-help.txt` lines 2 and 12–15): `--url` for a remote server, repeatable `--header key=value`, `--env key=value` for a local server, and `--global` to write the global config instead of the project config. That command persists a config change. It was not run.

**From official docs, not run locally** (mcp-servers.mdx and config.mdx), the closest one-run mechanism is a config file that exists only in the working directory, loaded by `--standalone`:

```jsonc
{
  "mcp": {
    "servers": {
      "example": {
        "type": "remote",
        "url": "https://example.com/mcp",
        "oauth": false,
        "headers": { "Authorization": "Bearer {env:MCP_API_KEY}" }
      }
    }
  }
}
```

V2 puts servers under `mcp.servers`, not directly under `mcp`. `oauth: false` is required when the only credential is a header. The token stays in the environment variable named by `{env:MCP_API_KEY}`; an unset variable becomes an empty string (config.mdx). Remote servers use OAuth unless `oauth` is false.

File locations, lowest precedence first in the docs' example: `~/.config/opencode/opencode.json(c)`, then direct `opencode.json(c)` files from the directory walk, then `.opencode/opencode.json(c)` files (those override every direct file), then the system file. On Linux the system directory is `/etc/opencode`, and it overrides project and global files. Search starts at the current directory. A throwaway directory with its own `opencode.jsonc` is the one-run file. `opencode mcp add --global` would write `~/.config/opencode` instead, which is not one-run.

### Permissions

**Proven by help text** (`run-help.txt` line 22): `--auto` auto-approves permissions that are not explicitly denied. The captured `run` help has no `--dangerously-skip-permissions`.

**From official docs, not run locally** (permissions.mdx): rules are ordered `{action, resource, effect}` with effect `allow`, `deny`, or `ask`. The last match wins. If nothing matches, the effect is `ask`. Configured `deny` always remains. A policy can hard-deny after the rules and cannot grant access. Non-interactive clients must decide how to handle `ask`. The shipped default asks before reading `*.env` and `*.env.*`. For an unattended run, pass `--auto` and put explicit `deny` rules in the same one-run `opencode.jsonc`, or select an agent whose `permissions` deny the tools you want blocked (agents.mdx). What `run` does with a pending `ask` when `--auto` is absent was not run.

### Resume and session id

**Proven by help text** (`run-help.txt` lines 11–13 and 20): `--continue` / `-c` continues the last session. `--session` / `-s` is "Session ID to continue, or to create if it does not exist." `--fork` forks the session before continuing. `--archived` creates the session archived so it stays out of session lists. `opencode session list` lists top-level sessions for the current project, newest first, and `--format` accepts `table` or `json` (`session-list-help.txt` lines 2 and 9). `opencode session export [session]` writes session data as JSON (`session-export-help.txt`). None of these were run, so the list and export JSON shapes were not captured.

**From official docs, not run locally** (commands.mdx): a session id in the examples looks like `ses_4f2a1c`, passed to `--session`. The same page says an archived session still exists and `opencode session list` includes it, which is narrower than the help line "stays out of session lists." The field that prints a newly created id inside `--format json` is not on that page.

### Turn and time limits

**Proven by help text:** `run --help` has no turn-limit flag and no wall-clock flag (`run-help.txt` lines 10–22).

**From official docs, not run locally:** `steps` on an agent is a positive maximum number of model steps (agents.mdx). On the final step, tools are removed and the model is asked to summarize. New user input resets the allowance. That is config, selected with `--agent`, not a CLI flag. `mcp.timeout` and each server's `timeout` override MCP timeouts (config.mdx). `compaction.auto`, `compaction.keep.tokens`, and `compaction.buffer` bound context, not a run's wall clock. No run-level time limit is documented on the pages read.

### Events

**Proven by help text:** `--format json` is an output format (`run-help.txt` line 17). The help text does not name an event type or a field.

**From official docs, not run locally** (commands.mdx): the format is newline-delimited JSON. The page has no sample line. These stream fields are unpublished in the v2.4.2 help and in the docs listed above. Do not fill them from older writeups.

| What | Where |
| --- | --- |
| Session start | Not published. |
| Assistant text | Not published. |
| Tool call | Not published. |
| Tool result | Not published. |
| Final result | Not published. |
| Token usage | Not published. |
| Cost | Not published. |
| Rate limit | Not published. |
| Errors | Not published. |

### Exit codes and stdin

Not in the captured help, and not in commands.mdx. Exit status and the effect of closing stdin on `opencode run` were not run and are unpublished. Do not assume a code from an older major version.

### Authentication

Not performed. **Proven by help text:** `opencode auth login [target]` connects an integration (`auth-login-help.txt` lines 2–12), with `--method` and repeatable `--answer key=value`. `opencode auth list` lists integrations (`auth-list-help.txt`). `opencode auth export` prints stored credentials, including secrets, as JSON (`auth-help.txt` line 21). Do not run export.

**From official docs, not run locally** (cli/providers.mdx): credentials arrive as an API key, OAuth, a provider command, or an environment variable on the server process. API-key entry and pasted OAuth need an interactive terminal. For one process, set the provider's variable in the environment of `opencode --standalone`. The docs' example variable is `ANTHROPIC_API_KEY`. A saved account beats an environment connection for the same integration. `auth logout` cannot remove an environment connection. For the shared background server, `opencode service set env <NAME> <value>` stores the variable and stops the running service. Saved keys and tokens live in the server SQLite database. The usual path is `~/.local/share/opencode/opencode.db`. `XDG_DATA_HOME`, the release channel, and `OPENCODE_DB` change it. `opencode debug paths db` prints the path and does not start a server. V2 imports a legacy `auth.json` once and does not write new credentials back to that file. Amazon Bedrock also uses the AWS credential chain and `AWS_BEARER_TOKEN_BEDROCK`. Google Vertex uses Application Default Credentials and `GOOGLE_CLOUD_PROJECT`. Azure's Entra method uses `az login` before `auth login azure`.

## Pi 1.7.0

Version string is `1.7.0` (`tests/fixtures/pi/help/version.txt`). Help: `tests/fixtures/pi/help/help.txt`, `mcp-help.txt`, `auth-help.txt`. No prompt was sent. Stream files under `tests/fixtures/pi/stream/` are documentation examples. The installed package's docs match tag `v1.7.0` of https://github.com/earendil-works/pi (`packages/coding-agent/docs/`). The same pages are published under https://docs.pi.dev/latest/. Citations use the tag.

- JSON events: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/json.md
- RPC: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/rpc.md
- RPC commands: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/rpc-commands.md
- CLI: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/cli.md
- CLI integration: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/cli-integration.md
- MCP: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/mcp.md
- Sessions: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/sessions.md
- Settings: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/settings.md
- Security: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/security.md
- Configuration: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/configuration.md
- Providers: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/providers.md
- Message types: https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/message-types.md

Installed Pi 1.7.0 does support MCP. **Proven by help text:** `pi mcp` is a command (`help.txt` line 14) and `--no-mcp` disables built-in MCP for one run (`help.txt` line 46).

### Command

**Proven by help text** (`help.txt` lines 23–24): `--mode` is `text` (default), `json`, or `rpc`. `--print` / `-p` is non-interactive: process the prompt and exit.

**From official docs, not run locally** (json.md and cli-integration.md): one headless prompt with a JSONL stream is:

```
pi --mode json "<prompt>"
```

JSON mode writes a session header and then session events, then exits. It does not imply `--print`. `--print` writes the final assistant text and exits; that is text, not JSONL. Pass `--mode json` explicitly. If no mode is set, a non-TTY stdin or stdout selects print mode. Stdout is reserved for JSONL. Diagnostics go to stderr. All prompts are arguments at startup. JSON mode does not accept later commands. This command was not executed.

RPC, for a long-lived process instead of one shot (rpc.md):

```
pi --mode rpc --no-session
```

### Working directory, model, provider, system prompt

- Working directory is the process cwd. **Proven by help text:** `help.txt` has no `--cd` or `-C`. **From official docs, not run locally** (cli.md): the cwd selects project configuration, resource discovery, and session grouping. The JSON session header field `cwd` is that directory (`docs-example-session.jsonl`).
- Model and provider, **proven by help text** (`help.txt` lines 18–20): `--provider <name>` requires `--model`. `--model` accepts `provider/id` and an optional `:<thinking>` suffix. `--api-key` defaults to environment variables. **From official docs, not run locally** (cli.md): `--api-key` is a non-persistent override, it requires `--model` or `--models`, and it does not choose among providers that offer the same model.
- System prompt, **proven by help text** (`help.txt` lines 21–22): `--system-prompt` sets the system prompt. `--append-system-prompt` appends text or file contents and can be repeated. **From official docs, not run locally** (cli.md): `--system-prompt` replaces the default with text or the contents of an existing file. Saved files also exist: `<agent-dir>/SYSTEM.md` replaces the default, `<agent-dir>/APPEND_SYSTEM.md` appends, and a trusted project's `.pi/SYSTEM.md` or `.pi/APPEND_SYSTEM.md` wins over the agent-directory file of the same name (configuration.md). The CLI flags are the one-run mechanism.

### MCP for one run

MCP is supported in this version (**proven by help text**, above). There is no flag that passes an HTTP URL and a bearer token only for one process.

**Proven by help text** (`mcp-help.txt`): `pi mcp add <server> --url <url>` writes a streamable HTTP server into `mcp.json`. `--bearer-token-env-var <NAME>` sends `Authorization: Bearer ${NAME}`. `--header KEY=VALUE` is repeatable. `-l` / `--local` writes `.pi/mcp.json` in the current project instead of the global file. The default files are `~/.pi/agent/mcp.json` and, in trusted projects, `.pi/mcp.json` (`mcp-help.txt` lines 10 and 20–28). `pi mcp add` persists that file. It was not run. `--no-mcp` is the one-run switch that turns MCP off (`help.txt` line 46).

**From official docs, not run locally** (mcp.md, configuration.md, security.md), the closest one-run setup is a config file that is not the user's real agent directory:

```json
{
  "mcpServers": {
    "docs": {
      "url": "https://example.com/mcp",
      "headers": { "Authorization": "Bearer ${DOCS_TOKEN}" }
    }
  }
}
```

Put that in `<agent-dir>/mcp.json` and start with `--agent-dir <dir>` (`help.txt` line 31, **proven by help text**: the flag overrides `PI_CODING_AGENT_DIR`). That directory also holds settings and `auth.json`, so this run will not read the user's `~/.pi/agent` auth file. Environment API keys still apply. Alternatively, put the same JSON in `.pi/mcp.json` inside the working directory. Project MCP is loaded only after project trust. Print, JSON, and RPC cannot show the trust prompt. `--approve` / `-a` trusts project-local files for this run (`help.txt` line 59). `--no-approve` ignores them (`help.txt` line 60). If neither is passed, `defaultProjectTrust` of `ask` or `never` skips `.pi/mcp.json`. The bearer token is the value of the named environment variable, not a secret stored in the JSON. `type` may be `http` or `streamable-http`. Legacy SSE is rejected.

### Permissions

**Proven by help text.** There is no sandbox flag in `help.txt`. Tool limits:

- `--no-tools` / `-nt` disables built-in and extension tools (line 36).
- `--no-builtin-tools` disables built-in tools and keeps extension tools (line 37).
- `--tools` / `-t` is an allowlist. MCP tools stay unless an entry starts with `mcp__`. Entries that are only `+name` or `-name` add or remove from the defaults (lines 38–40).
- `--exclude-tools` / `-xt` is a denylist and includes MCP tools (lines 41–42).
- The read-only example in the help text is `pi --tools read,grep,find,ls -p "Review the code in src/"` (line 121). `grep`, `find`, and `ls` are off by default (lines 195–197).

**From official docs, not run locally** (security.md): Pi does not ask for approval before every tool call. `--approve` and `--no-approve` choose project trust. They are not a permission bypass. Trust does not limit what an enabled tool can do. Enabled tools use the operating-system permissions of the Pi process.

### Resume and session id

**Proven by help text** (`help.txt` lines 25–32): `--continue` / `-c` continues the most recent session for the current directory. `--session <path|id>` opens a session by path or full or partial id. `--session-id <id>` uses the current directory's session with that id, or creates it. `--resume` / `-r` picks a session. `--fork <path|id>` forks into the current directory. `--no-session` does not save the session. `--session-dir` overrides `PI_CODING_AGENT_SESSION_DIR`.

**From official docs, not run locally** (json.md, rpc-commands.md, sessions.md): in JSON mode the id is the session header `id` (`docs-example-session.jsonl`: `type` `session`, `version` 3, `id`, `timestamp`, `cwd`). RPC mode does not emit that header. `get_state` returns `sessionId` and `sessionFile`. `--resume` opens a picker, so a headless resume is `--continue` or `--session`. `--no-session` cannot be resumed after exit. Sessions are stored under `~/.pi/agent/sessions/`, grouped by working directory, unless `--session-dir` is set. `--session` resumes in the session's own working directory, which can differ from the process cwd (cli.md). If that directory no longer exists, interactive mode asks; other modes exit with an error (sessions.md).

### Turn and time limits

**Proven by help text:** `help.txt` has no turn-limit flag and no wall-clock flag.

**From official docs, not run locally** (settings.md): `retry.maxRetries` defaults to 3, `httpIdleTimeoutMs` defaults to 300000, `retry.provider.timeoutMs` defaults to that idle timeout, and `retry.provider.maxRetries` defaults to 0. Those are retry and HTTP idle settings, not a user turn cap. `auto_retry_start` carries `attempt` and `maxAttempts` for a provider retry (`docs-example-retry.jsonl`). Its example `errorMessage` is `529 overloaded`. That is not a separate rate-limit event.

### Events

**From official docs, not run locally** (json.md, message-types.md). Framing is one JSON object per line, split only on LF, with an optional CR before the LF. Do not split on Unicode line or paragraph separators. Examples are in `tests/fixtures/pi/stream/`. They are the docs' examples, including `"..."` placeholders, not a local run.

| What | Where |
| --- | --- |
| Session start | JSON mode's first record: `type` `session`, fields `version`, `id`, `timestamp`, `cwd` (`docs-example-session.jsonl`). RPC has no session header. Then `agent_start` (no fields) and `turn_start` (no fields). |
| Assistant text | Deltas: `message_update.assistantMessageEvent` with `type` `text_delta`, `contentIndex`, `delta` (`docs-example-message-update.jsonl`). Authoritative text is `message_end.message`. `text_end` carries `contentIndex` and `content`. |
| Tool call | In the assistant stream: `assistantMessageEvent` types `toolcall_start` (`contentIndex`, `id`, `toolName`), `toolcall_delta` (`delta`), `toolcall_end` (`toolCall`). Execution: `tool_execution_start` with `toolCallId`, `toolName`, `args` (`docs-example-tool.jsonl`). |
| Tool result | `tool_execution_update` adds `partialResult`. `tool_execution_end` adds `result` and `isError`. The docs table also lists `durationMs`, measured with a monotonic clock and omitted when the tool did not run. The published example object has no `durationMs`. `turn_end` carries `message` and `toolResults`. |
| Final result | `agent_end` has `messages` and `willRetry`. `agent_settled` has `aborted`. `agent_settled` means Pi will not continue automatically. `agent_end` can still be followed by retry, compaction, steering, or follow-up. Assistant `stopReason` is `pending`, `stop`, `length`, `toolUse`, `error`, `aborted`, or `deferred` (message-types.md). |
| Token usage | `message_update.usage`: `input`, `output`, `cacheRead`, `cacheWrite`, `totalTokens`, and `cost`. The `Usage` type also allows optional `cacheWrite1h` and `reasoning`. `reasoning`, when present, is already inside `output`. |
| Cost | `usage.cost`: `input`, `output`, `cacheRead`, `cacheWrite`, `total`. |
| Rate limit | No rate-limit event type. A provider limit shows up as `auto_retry_start.errorMessage` (the example is `529 overloaded`) or as `assistantMessageEvent` `type` `error` with `reason` and `error`. |
| Errors | `assistantMessageEvent.type` `error`. `auto_retry_end` uses `success: false` and `finalError` on the last failure. `agent_end.willRetry` is true when another attempt will follow. `agent_settled.aborted` is true when the run was aborted. RPC command failures are a `response` with `success: false` and `error`, which is not a session event. |

`message_update` records are deltas. They omit the cumulative message. Replace a reconstructed message with `message_end.message` when it arrives.

### Exit codes and stdin

**From official docs, not run locally** (cli-integration.md). Not observed here. The pages do not give a numeric exit code for a model run.

- Print mode: a final assistant response with stop reason `error` or `aborted` exits nonzero. Stop reason `length` still prints the partial text, writes a warning to stderr, and exits nonzero.
- JSON mode: a failed or aborted assistant response is in the event stream and does not by itself produce a nonzero exit. Pi still exits nonzero if the invocation throws. Inspect the events.
- Separate commands, **proven by help text:** `pi mcp list` exits 1 on failure (`mcp-help.txt` line 15). `pi auth check` exits 0, 1, or 2 for ready, not ready, and invalid (`auth-help.txt` line 16).

Stdin was not closed in a real run. **From official docs, not run locally:** piped stdin is prepended to the first prompt (cli.md). JSON mode does not read later commands. The docs do not add a JSON-mode rule for stdin EOF beyond that. RPC shutdown is different: close stdin and Pi finishes pending work, then exits (rpc.md). SIGTERM and SIGHUP start the same shutdown. A second signal exits at once.

### RPC mode

**From official docs, not run locally** (rpc.md, rpc-commands.md). Use this if zerohead drives Pi as a long-lived process. Start with `pi --mode rpc`. Add `--no-session` when the conversation must not be saved.

Framing matches the JSON event stream: one JSON object, then LF. Commands go to stdin. Responses and events come out on stdout. Stderr is diagnostics, not protocol. An optional string `id` on a command is copied onto its `response`. Session events usually have no `id`. A parse failure has no `id`:

```json
{"type":"response","command":"parse","success":false,"error":"Failed to parse command: Unexpected token..."}
```

That line is `docs-example-rpc.jsonl`. A response is `type` `response`, plus `command`, `success`, and either `data` or `error`.

Commands the control plane needs:

- `prompt`. `{"id":"req-1","type":"prompt","message":"Hello, world!"}`. The response `data.disposition` is `started` (a run began), `queued` (accepted while a run was active), or `handled` (an extension or input handler consumed it, so do not wait for `agent_settled`). `success: true` means accepted, not finished. Wait for `agent_settled` unless the disposition is `handled`. If the agent is already streaming, set `streamingBehavior` to `steer` or `followUp`. Without it, the command returns an error. `steer` is delivered after the current assistant turn finishes its tool calls, before the next model call. `followUp` waits until the agent stops.
- `steer`. `{"type":"steer","message":"Stop and do this instead"}`. Disposition is `queued` or `handled`. Extension slash commands are not allowed here; use `prompt` for those.
- `abort`. `{"type":"abort"}`. Pi waits until the session is idle, then responds `{"type":"response","command":"abort","success":true}` with no `data`. Queued steering and follow-up messages are not cleared by `abort`. `clear_queue` does that and returns their text.
- `get_state`. `{"type":"get_state"}`. `data` fields: `model` (the full model object, or omitted when no model is selected), `thinkingLevel`, `isStreaming`, `isCompacting`, `steeringMode`, `followUpMode`, `sessionFile`, `sessionId`, `sessionName` (omitted when unset), `autoCompactionEnabled`, `messageCount`, `pendingMessageCount`. The docs print `model` as `{...}`, which is not JSON, so that response is not in the fixtures. The command is in `docs-example-rpc-commands.jsonl`.

`set_model` is `{"type":"set_model","provider":"...","modelId":"..."}` and returns the model object or `success: false` with `error`. A prompt's `success: false` means it was rejected before acceptance. Failures after acceptance are events, not a second response for the same id.

RPC-only events: `bash_execution_update` (`id`, `delta`) for a direct `bash` command, and `extension_error` (`extensionPath`, `event`, `error`). Both are in `docs-example-rpc-events.jsonl`.

### Authentication

Not performed. **Proven by help text** (`help.txt` lines 136–187 and `auth-help.txt`): API keys are environment variables. The help text lists `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_OAUTH_TOKEN`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `XAI_API_KEY`, and the other provider variables in that block. `pi auth login <provider>` signs in and exits. Credentials are stored in `~/.pi/agent/auth.json`. `--api-key` on `login` saves an API key instead of a browser sign-in. `--no-browser` avoids opening a browser. `logout` removes stored credentials and leaves environment variables and `models.json` in place.

**From official docs, not run locally** (cli.md, providers.md): `pi auth login` requires an interactive terminal. `/login` is the same flow inside the TUI. A stored API key can be a `!command` whose whole value is a shell command; Pi runs it when the key is first needed and caches stdout for the process. Empty output, a timeout, or a nonzero status leaves the key unresolved. `--api-key` on the `pi` command itself overrides the key for that process only and is not written to `auth.json`. `--agent-dir` relocates `auth.json` with the rest of the agent directory.

## Cursor

Cursor is driven through its command-line agent, `cursor-agent` (also installed as `agent`). The TypeScript SDK in a sidecar was the first plan and is dropped: the SDK is proprietary and would have to be shipped.

**What was observed on this machine:** only `cursor-agent --help` and `cursor-agent <command> --help` (version `2026.11.22-e9042b2`, from the install folder's name), saved in `tests/fixtures/cursor-agent/help/`. **No Cursor run was ever started**, no `login`, `status`, `models`, `about`, `update` or `mcp enable`, and the owner's `~/.cursor` was not changed. A real run spends the owner's subscription and the owner has not asked for one. (`tests/fixtures/cursor/help/` is the editor launcher `cursor`, 3.32.4, which has no headless mode; it is not the agent.)

**Everything else below comes from Cursor's documentation, read on 2026-11-30, and has not been observed:**

- Headless mode, print mode, `--force`, file and shell rules: https://cursor.com/docs/cli/headless
- The streaming format (`system` `init`, `user`, `assistant`, `tool_call` `started` / `completed`, `result`; `--stream-partial-output` with `timestamp_ms` and `model_call_id`): https://cursor.com/docs/cli/reference/output-format
- `mcp.json` locations, `${env:NAME}` in `command`, `args`, `env`, `url` and `headers`, remote servers with `url` and `headers`: https://cursor.com/docs/mcp
- The CLI's MCP commands and `--approve-mcps`: https://cursor.com/docs/cli/mcp
- `cli-config.json`, `CURSOR_CONFIG_DIR`, `approvalMode`, `sandbox.*`: https://cursor.com/docs/cli/reference/configuration
- Permission tokens such as `Mcp(server:tool)`: https://cursor.com/docs/cli/reference/permissions
- Run modes: "Run Everything" runs every tool call, MCP included, with no prompt, and sandboxing is **off** in it: https://cursor.com/docs/agent/security/run-modes
- Sign-in (`agent login`, `CURSOR_API_KEY`, `--api-key`): https://cursor.com/docs/cli/reference/authentication
- A forum thread shows that MCP approvals are kept per workspace, in `~/.cursor/projects/<workspace>/mcp-approvals.json`, keyed by a value derived from the server's name, definition and the working folder: https://forum.cursor.com/t/mcp-servers-are-not-recognized-with-cursor-cli-in-a-ci-environment/138036 (community post, not Cursor documentation).

### Flags used (from the help text)

`-p/--print`, `--output-format text|json|stream-json`, `--stream-partial-output`, `--force` (`--yolo`), `--trust`, `--approve-mcps`, `--model <model>`, `--resume [chatId]`, `--continue`, `--workspace <path>`, `--add-dir`, `--sandbox enabled|disabled`, `--auto-review`, `--mode plan|ask`, `--api-key <key>`, `--worktree`. The prompt is a positional argument in the help text.

### Command line

The approval, before each run that has zerohead's tool endpoint (in the run's folder, with the run's environment, stdin closed, 20 s limit):

```
cursor-agent mcp enable zerohead
```

The approval is started as the root of its own process tree (as a run is). At the limit, and after it exits, everything it started is killed. **A cancel of the run cannot reach this step**, because the run has not started: a cancel waits for the approval to end, for at most 20 s.

The run:

```
cursor-agent -p \
  --output-format stream-json \
  --force \
  --trust \
  [--model <model>] \
  [--resume <session id>]
```

`--approve-mcps` is **never** passed: it starts every MCP server there is, a project's included.

The prompt (with `system_append` prepended, there is no system-prompt flag) is written to **stdin**, which is then closed. It is not an argument, so it cannot start a flag and is not in the process list.

**The prompt on stdin is an assumption that every run depends on.** No Cursor page says script mode reads its prompt from stdin: the help text shows a positional `[prompt...]`, and the output-format page only says print mode is *inferred* from "piped stdin". Indirect evidence: the reference system's spec (`docs/05`) lists the Cursor command as taking its prompt on stdin. If it is wrong, every run ends with Cursor's own error and nothing hangs, because stdin is closed. **The adapter must not be counted as working until the owner has run `real_cursor` once.** The fallback, not built: the prompt as the last argument after `--` (the help is Commander's, and Commander stops reading options at `--`, so a prompt starting with `-` could not become a flag). It was not chosen as the first choice because on Windows the CLI is probably started through a `.cmd` or PowerShell shim, which limits an argument's length (8191 characters through `cmd.exe`), and because the prompt would then be in the process list.

The working folder is the process's current directory (`--workspace` defaults to it). `--api-key` is never passed: a key is the agent's `CURSOR_API_KEY` environment setting, kept in the child's environment and out of every command line. `--stream-partial-output` is not passed (one `assistant` line per message).

`config` keys: `command` (default `cursor-agent`), `model`, `env`, `secrets`. There is no `args` key and no `sandbox` key. `model` must be on one line and must not start with `-` (`runner::cursor_model_problem`; the engine uses the same check when an agent is saved); a saved session id must be 1 to 128 of letters, digits, `-`, `_`, `.`, `:` and not start with `-`, else the run is refused.

### Permissions, trust and MCP approval

An unattended run cannot answer a prompt, so each is answered up front (decision 15 of the build log):

- **Permissions:** `--force`. Per the headless page, without it anything that needs approval is rejected; with it, every action runs except what the owner's `permissions.deny` and team policy block. **`--force` is Cursor's "Run Everything" mode: the agent runs commands and tools without asking, and Cursor's sandbox is off in that mode** (run-modes page), as Claude Code agents here run without permission prompts. A team policy that disables "Run Everything" makes the CLI exit with an error, which ends the run as failed.
- **Workspace trust:** `--trust`.
- **MCP approval: zerohead's server only, with the CLI's own command**, `cursor-agent mcp enable zerohead` ("Add an MCP server to the local approved list", help text). Cursor records the approval under the owner's `~/.cursor` (documented only as "the local approved list"; a community post shows per-workspace files `~/.cursor/projects/<workspace>/mcp-approvals.json`). If the command fails, the run does not start and the error says why (output redacted). **Not observed:** whether `mcp enable` contacts Cursor's service, whether it needs the server's environment variables, and whether the approval holds for the next run's different address and token (it is made before every run, so it does not have to).
- **What stays available to the agent:** MCP servers the owner has already approved in Cursor stay available, and under `--force` their tools run without asking. Servers nobody approved, including a project's own `.cursor/mcp.json`, are **expected not to start**: this is an inference from the documentation (approval is a separate step, `mcp enable`, and `--approve-mcps` is the flag that skips it), **not yet observed**.
- **A project cannot take zerohead's place or read its token.** Before anything is written or approved, the adapter reads `.cursor/mcp.json` in the run's folder and in every folder above it (the CLI also reads parent folders, per its MCP page); Cursor's own settings file is skipped. **A file that is not strict JSON stops the run** (the error names the file and says zerohead cannot tell what it defines): the documentation does not say whether Cursor accepts comments or trailing commas, and if it does, such a file could define `zerohead` where this check cannot see it. A file with nothing in it but whitespace defines nothing. For a file that parses, the decoded names and string values are walked, so a `\u` escape hides nothing: a server named `zerohead` (any case) under `mcpServers`, or any name or value that contains `ZEROHEAD_` (any case), stops the run. A file that cannot be read, or is not UTF-8, also stops it. Nested folders below the run's folder are not read.
- **Open choice for the owner, not built:** a sandboxed mode (no `--force`, `--sandbox enabled`) would need a second entry in the owner's Cursor settings, an allow rule `Mcp(zerohead:*)` in `~/.cursor/cli-config.json` (documented: print mode runs what `permissions.allow` covers and rejects the rest), and would reject commands the sandbox cannot run. Whether `--force --sandbox enabled` keeps the sandbox is not documented.
- **Anything else that could wait:** a `mcp login` OAuth flow is not triggered, because the entry uses a static bearer header. Not observed: whether a first-run update check, a telemetry notice or another prompt exists. Stdin is closed after the prompt, and the run's timeout and cancel kill the CLI and everything it started.

### How the run gets zerohead's tools

The CLI has no flag for an MCP file; it reads `~/.cursor/mcp.json` and the project's `.cursor/mcp.json`. The chosen mechanism is option 2 of the brief: **one static entry in the owner's `~/.cursor/mcp.json`** that names two environment variables, with each run supplying its own:

```json
{"mcpServers": {"zerohead": {
  "url": "${env:ZEROHEAD_MCP_URL}",
  "headers": {"Authorization": "Bearer ${env:ZEROHEAD_MCP_TOKEN}"}}}}
```

The run's child process gets `ZEROHEAD_MCP_URL` and `ZEROHEAD_MCP_TOKEN` in its environment (not an argument, not a file); for a run with no endpoint both are removed, and nothing is approved. The entry holds no secret and is the same for every run. **Assumed, not observed:** that the CLI expands `${env:NAME}` in `url` and `headers` of a remote server (the MCP page lists those fields) and accepts a remote server with no `type`.

**What the adapter does to the owner's Cursor configuration** (`runner::cursor_config`): the one `zerohead` entry in `~/.cursor/mcp.json`, and the approval that `mcp enable` records. Nothing else.

- The file is `<home>/.cursor/mcp.json`, where home is the `HOME` (`USERPROFILE` on Windows) of the run's own environment (`env` setting, then the server's), the same folder the CLI itself will read. `CURSOR_CONFIG_DIR` is documented only for `cli-config.json`; it is not followed.
- It is read first. A file that is not UTF-8 or not JSON (a comment makes it invalid), is not an object, has `mcpServers` twice or not as an object, or already has a `zerohead` entry that differs from the above is **left untouched, the run does not start**, and the error says what to do. An empty file is treated as nothing. A byte-order mark is kept. A link to a missing file is refused, saying that the target is missing.
- If the entry is already there, nothing is written (the entry is added once).
- Otherwise the entry is **inserted as text**, after the last entry of `mcpServers` (or the section is added, or the file is created with the folder if missing): the new file is the old one with one piece put in, so every other byte is as it was, in the file's own line-ending and indent style. The test checks this byte for byte.
- It is written as a temporary file in the same folder, flushed, given the mode of the old file, and renamed over it, so a crash leaves the old file or the new one, never half. A symbolic link is followed, so the link itself stays. The file is re-read just before the rename: if someone else changed it in between, the work starts again from what is there now (eight attempts).
- Runs in one server are serialised with a lock. Two zerohead servers, or the owner's editor, writing in the same instant are only covered by the re-read: a change made in the few microseconds between the re-read and the rename can still be lost. That window is the known limit.
- The reads, the lock and the fsync run on a blocking thread, not on an executor thread.
- Nothing else is written: no file in the project, no temporary file left behind, no change to the sign-in or the rest of `~/.cursor`. The CLI itself writes its own session and approval records under `~/.cursor` (chats, `projects/`); that is Cursor's own bookkeeping.
- **Tests cannot touch the real file by accident:** the runner has a feature `test-guard`, switched on only through the dev-dependencies of `runner`, `engine` and `server` (resolver 3: dev-dependency features apply only when tests are built). With it on, the adapter refuses `~/.cursor` of the real home folder unless `ZEROHEAD_REAL_AGENTS=1`.
- Visible side effect: Cursor's own editor and `agent mcp list` will show a `zerohead` server that is not connected outside a zerohead run (its variables are unset). The agent's page says so, in Cursor's notes under Runs on.

Why not the others: (1) a private location the CLI honours: the only candidate is `CURSOR_CONFIG_DIR`, documented for `cli-config.json` and, by the same logic, for the sign-in, so moving it would sign the run out; the documentation does not say `mcp.json` moves with it. (3) a private workspace folder holding the config with the project as `--add-dir`: the agent would work in the wrong folder (relative paths, git), and the owner's global `~/.cursor/mcp.json` would load anyway.

### Output (stream-json)

`runner::cursor_stream`, tests in `tests/fixtures/cursor/stream/` (written from the documentation; `docs-example.jsonl` is the output-format page's own example, the others are built from the same shapes). The first `session_id` becomes `Session`. `assistant` text parts become `Text` (`--stream-partial-output` is never passed, so every line is a whole message; no duplicate handling). `tool_call` `started` / `completed` become `ToolCall` / `ToolResult`, correlated by `call_id`: the call is named by its key without the `ToolCall` suffix (`readToolCall` is `read`), or by `function.name`, or, **assumed**, for an MCP tool `mcpToolCall` with `args.providerIdentifier` and `args.toolName`, `mcp__<server>__<tool>`. A result with `error`, `rejected` or `failure` is not ok. `result` emits `Usage` **only when the line has a `usage` object** (`inputTokens` / `outputTokens`, or snake case; **assumed**), with `cost_e7: None`. The documented result has no usage and no price, so normally nothing is reported and the engine charges its estimate (`plan/05` section 7): a made-up zero report would count every run as $0 against a budget. A price is never invented. A `result` with `is_error: true` or a subtype other than `success` fails the run with its text. A line that is not JSON, not an object, or an event or shape the parser does not know is kept as `Text` and never fails the run. A run succeeds only when a `result` line says `success` and the exit code is 0; a run that exits 0 with no such line fails with "the agent exited before it finished" (the documentation says a successful stream always ends in `result`; this is as Codex does with `turn.completed`, not as Claude Code does).

### Errors

A missing program is `could not find \`cursor-agent\`` with how to install it or set `command`. Not being signed in: the exact message is not documented; the documentation only says "Not authenticated" errors mean to run `agent login` or set the key. Any failure text that contains one of a few phrases (`not authenticated`, `not logged in`, `authentication required`, `login required`, `agent login`, `invalid api key`, ...; a bare mention of an API key does not count) gets ". Sign in to Cursor by running `cursor-agent login` ... or set CURSOR_API_KEY in this agent's environment settings" added. The phrases are guesses; a message in other words still shows as it is, with the exit code.

### Resume

`--resume <session id>`, the `session_id` of the earlier run. Matches the other adapters; not observed.

### Not verified (all of it needs a real run, which the owner has not asked for)

The streaming format as a whole; that the prompt is read from stdin; that `${env:NAME}` is expanded in `url` and `headers`; that a remote entry without `type` works; that `mcp enable zerohead` approves the entry for the run (and does not contact Cursor's service), that servers nobody approved do not start; that the MCP tool call shape and usage object are as assumed; whether `--force` lets an approved server's tools run with no further prompt; the not-signed-in message; that `NO_PROXY` is honoured (the CLI is a Node program, and Node only reads proxy variables with `NODE_USE_ENV_PROXY=1`, so loopback is probably never proxied anyway). `real_cursor` in `crates/server/tests/real_agents.rs` is the smoke test; it is ignored, and has never been run.

## Install, check and Connect (agent harnesses)

A harness is installed and connected on purpose (`plan/05` §5, "Harnesses"; code in `crates/runner/src/harness.rs`, `crates/server/src/harness.rs`). Nothing below was run for real: no vendor CLI or installer was started or downloaded while building it; tests use stand-in programs. Where a fact is "recalled", it is from the vendor's documentation as read before this build and was not fetched again.

| Harness | Install (vendor's, as the user, no sudo) | Version | Sign-in without a model run | Settings entry Connect adds |
|---|---|---|---|---|
| Claude Code | `curl -fsSL https://claude.ai/install.sh \| bash` (native installer; installs under `~/.local/bin`, recalled from https://code.claude.com/docs/en/setup; the fetch of that page returned nothing, so the URL is unverified) | `claude --version` (`2.1.332 (Claude Code)`, `tests/fixtures/claude/help/version.txt`) | `claude auth status` (`auth` is a command in `help.txt`; that it exits 1 when signed out and prints JSON with `loggedIn` is recalled) | none: runs pass `--strict-mcp-config`, so an entry in `~/.claude.json` or `.mcp.json` would never be read by a run and would show as a broken server in the owner's own sessions. Whether Claude expands `${VAR}` in a user-scope server was not confirmed |
| Codex | `curl -fsSL https://chatgpt.com/codex/install.sh \| sh` (also `npm install -g @openai/codex`, `brew install --cask codex`, GitHub releases; from https://github.com/openai/codex) | `codex --version` (`codex-cli 0.172.0`) | `codex login status` (`login` is a command in `help.txt`; `status` and its exit code are recalled) | none: runs pass `--ignore-user-config`, so `~/.codex/config.toml` is never read by a run |
| Cursor | `curl -fsS https://cursor.com/install \| bash` (recalled from cursor.com/docs/cli; the fetch returned another site's page, so unverified) | `cursor-agent --version` (assumed) | `cursor-agent status` (`status\|whoami` is in `help.txt`; its words are read for "not logged in" / "logged in") | one static `zerohead` entry in `~/.cursor/mcp.json`, the same entry the adapter has always added per run, with no secret (the run's URL and token stay in its environment) |
| OpenCode | `curl -fsSL https://opencode.ai/v2/install \| bash` (also brew and `npm install -g @opencode/cli`; from https://opencode.ai/docs/) | `opencode --version` (`opencode v2.4.2`) | none: `opencode auth list` lists integrations, but keys also come from the environment, so zerohead says "not known" | none: runs use a private `XDG_CONFIG_HOME` |
| Pi | `curl -fsSL https://pi.dev/install.sh \| bash` (also npm `@earendil-works/pi-coding-agent`; from https://github.com/earendil-works/pi) | `pi --version` (`1.7.0`) | none: `pi auth check` needs a `--provider` or `--model`, so zerohead says "not known" | none: Pi runs use `--agent-dir` |

- **Checksums.** None of the five vendors' pages that were read offers a checksum or signature for the installer script. Pi mentions a `SHA256SUMS` file for its release source archives only. So every install is "the vendor's script": the app shows the exact command first, and runs it only on a second press.
- **Install scripts, read remotely (not downloaded or run here), 2026-12-01:** Codex's (`chatgpt.com/codex/install.sh`, which serves `releases.openai.com/codex/install.sh`) reads `CODEX_NON_INTERACTIVE` (set to 1 by zerohead), `CODEX_INSTALL_DIR` (default `~/.local/bin`) and others; Claude Code's (`claude.ai/install.sh`, a bootstrap served from `downloads.claude.ai`) reads only `CLAUDE_INSTALL_ALLOW_SUDO` and `SUDO_USER` (zerohead removes the first from the installer's environment); OpenCode's (`opencode.ai/v2/install`) and Pi's (`pi.dev/install.sh`) have no switch that skips questions; Cursor's could not be read (the fetch returned the product page).
- **A check never sends a prompt.** It runs `--version`, then the sign-in command where there is one, each with a 15 s limit and its process tree killed at it. Sign-in is read only from a clear phrase ("not logged in", "logged in as/using/with", `"loggedIn": true|false`); the exit code alone is never read, so a crash, an offline machine or a command the program does not know give "not known" ("zerohead could not tell whether you are signed in"). The sign-in step is capped at 5 s. Not being signed in does not stop Connect.
- **Which program a run starts.** The connected path, unless the agent's own `command` names one. A tool the owner installed in a folder a service's `PATH` lacks (`~/.local/bin`) is found in the folders the vendor's installer uses.
- **Not verified live:** every URL and status command in the table, that the installers need no `sudo` and finish without a prompt (stdin is closed), where each installer puts the program, and `cursor-agent --version`.

## Unattended Codex MCP tools

`codex exec` cannot show an approval prompt. On Codex 0.172.0 the binary's own message for that case is `MCP tool call cancelled: interactive approval is unavailable in exec mode`. A model may paraphrase that as "approval is unavailable". The earlier zerohead smoke reached `/mcp`, tried `mcp__zerohead__task_comment`, and stopped on that refusal. Shell commands were already in the `workspace-write` sandbox.

What the installed help and the CLI itself show:

- `codex exec --help` has `--sandbox read-only|workspace-write|danger-full-access`, `--approve-for-me`, and `--dangerously-bypass-approvals-and-sandbox`. It does not have `-a` / `--ask-for-approval` (that flag is top-level only; a live `exec` run with `-a never` exited 2).
- `-c key=value` overrides `~/.codex/config.toml`. The value is parsed as TOML.
- `codex doctor` on this machine reports approval policy `OnRequest`, filesystem sandbox restricted, and ChatGPT auth with no API key. `~/.codex/config.toml` sets no model, sandbox, or MCP server.
- Strings in the 0.172.0 binary name the per-server modes `prompt`, `writes`, and `approve` (`AppToolApproval`). `approve` means pre-approve, not "ask". `writes` still asks for a tool that is not read-only. A global `approval_policy=never` does not by itself allow an unannotated MCP tool. Missing tool annotations are treated as risky.
- The config key added for this in Codex 0.122 (openai/codex PR 20750, issues 17843 and 16501) is `mcp_servers.<name>.default_tools_approval_mode`. `approve` skips review in every permission mode. Per-tool `mcp_servers.<name>.tools.<tool>.approval_mode` exists and was not needed for the smallest change.

Choice: whenever an MCP endpoint is configured, including resume, the adapter adds `-c mcp_servers.zerohead.default_tools_approval_mode="approve"`, quoted with the same TOML basic string as the URL. It does not pass `--dangerously-bypass-approvals-and-sandbox`, does not set global `approval_policy`, and does not pass `--ignore-user-config` (auth still uses `CODEX_HOME`, and a user per-tool override was not observed). `--approve-for-me` is a larger change: it routes every approval, including shell, through automatic review. Shell stays `--sandbox workspace-write` (omitted on resume, as before).

Real smoke, 1 of 8 allowed runs, Codex 0.172.0, `ZEROHEAD_REAL_AGENTS=1 cargo test -p zerohead-server --test real_agents -- --ignored --nocapture real_codex`. The process started, emitted a session id (`01a22420-a0df-7e01-90cb-543db586a9de`), and the rollout (`~/.codex/sessions/2026/11/29/rollout-2026-11-29T02-47-27-01a22420-a0df-7e01-90cb-543db586a9de.jsonl`) records `source: exec`, `cli_version: 0.172.0`, `sandbox_policy.type: workspace-write`, network restricted, and `approval_policy: never` (exec's own recorded policy; the adapter did not pass `approval_policy`). `world_state.tools` contains the key `mcp__zerohead`. The turn then ended with `usage_limit_exceeded` and no agent message: "You've hit your usage limit... try again at Dec 28th, 2026 1:02 AM." No tool was called, so this run does not prove that `approve` lets the model call zerohead. No second run: the reset is a month away, auth is the ChatGPT subscription, and the same command would fail the same way. The tool-call proof remains to be verified by a real run after the limit resets. If that run still refuses, the next step is per-tool `mcp_servers.zerohead.tools.<name>.approval_mode="approve"`, and only after that the server's `tools/list` annotations (`readOnlyHint: true` for reads; for writes both `destructiveHint: false` and `openWorldHint: false`).

## Adapter command lines

What `claude_code`, `codex`, `process`, `http`, `opencode`, and `pi` build now. The argv order is locked by tests.

### Claude Code

The prompt is written to stdin and stdin is then closed. It is not an argument. An earlier real run of this adapter finished a task end to end, which is what showed that print mode reads stdin. This fix round did not run Claude. `--verbose` is kept because the captured runs used it. `--permission-prompts` is not passed.

```
claude -p \
  --output-format stream-json \
  --verbose \
  --permission-mode <mode> \
  [--model <model>] \
  [--append-system-prompt <system_append>] \
  [--resume <session id>] \
  [--max-turns <n>] \
  [--allowedTools <allowed_tools>] \
  [--mcp-config <private file>] \
  [--setting-sources project,local] \
  [--strict-mcp-config]
```

`<mode>` defaults to `bypassPermissions`. Accepted values, from the captured help: `acceptEdits`, `auto`, `bypassPermissions`, `manual`, `dontAsk`, `plan`. Unknown config keys are rejected.

`config` keys: `command` (default `claude`), `model`, `permission_mode`, `allowed_tools`, `max_turns`, `inherit_user_mcp` (default false), `inherit_user_settings` (default false), `env`, `secrets`. There is no `args` key. A config that sets `args` is rejected with `invalid adapter config: free-form arguments are not supported; the config keys are command, model, permission_mode, allowed_tools, max_turns, inherit_user_mcp, inherit_user_settings, env, secrets`.

`--setting-sources project,local` is passed unless `inherit_user_settings` is true, so the owner's user settings, plugins, and hooks are not loaded. Project and local settings still load. **To be verified by a real run.** The earlier successful smoke loaded personal plugins because this flag was not passed.

`--strict-mcp-config` is passed unless `inherit_user_mcp` is true, including when there is no MCP endpoint. When there is one, the JSON `{"mcpServers":{"zerohead":{"type":"http","url":"<url>","headers":{"Authorization":"Bearer <token>"}}}}` is written to a file created private to the current user and `--mcp-config` receives that path, not the JSON. The config is rejected before the file is created, and the executable is resolved before that too, so a bad config or a missing command leaves nothing behind. The directory and the file come from the `tempfile` crate. On Unix the directory is created at mode `0700` and the file at mode `0600`, and the secret is written only after that. The name is `zerohead-mcp-<random>/mcp.json` under the temp dir. On Windows both are created in the per-user temp directory, and the directory gets an access list for this user alone while it is still empty, which the file inherits. The file and its directory are removed when the run ends, including failure, cancel, timeout, and when spawn fails after the file was created. The token is not an argument. **The private file is proven by the fake agent, including `/proc/<pid>/cmdline` during a hang. A real Claude run of this path is still to be verified.**

`--max-turns` is accepted by the CLI (the captured runs passed it) even though it is absent from the captured `--help`. `allowed_tools` is one string, passed as one `--allowedTools` argument.

Working directory is the process cwd. There is no cwd flag. Free-form arguments are not a config key, so there is no way to pass `--mcp-config`, `--permission-mode`, `--max-budget-usd`, or any other flag the adapter did not build itself.

A `result` line emits `Usage` only when it has a `usage` object or a price (missing token counts are then zero). A line with neither reports nothing, so the engine charges its estimate (`plan/05` section 7); a made-up zero report would count the run as $0 against a budget. A `result` line's `total_cost_usd` is converted to e7 from the raw JSON decimal text (half away from zero), not via `f64`. Absent or null is `cost_e7: None`. `rate_limit_event` `utilization` is a 0–1 fraction; `used_pct` is that fraction in percent, rounded to one decimal (`((utilization * 1000).round() / 10)`). `resetsAt` is unix seconds and is stored as milliseconds. When `unifiedWindows` is present, the top-level `rateLimitType` window is not also emitted. Windows are `five_hour` then `seven_day`.

Exit 0 with no `result` line is still success. A non-`success` subtype (`error_max_turns`) is a failure even when `is_error` is false. Non-zero exit with no result uses the stderr tail: `exited with code N: <tail>`.

### Codex

Non-resume:

```
codex exec \
  --json \
  --color never \
  --skip-git-repo-check \
  -C <cwd> \
  [-m <model>] \
  [--sandbox <mode> | --dangerously-bypass-approvals-and-sandbox] \
  [-c mcp_servers.zerohead.url="<toml basic string>"] \
  [-c mcp_servers.zerohead.bearer_token_env_var="ZEROHEAD_MCP_TOKEN"] \
  [-c mcp_servers.zerohead.default_tools_approval_mode="approve"] \
  -
```

Resume (`codex exec resume` help does not list `-C`, `--color`, or `--sandbox`; the failed `-a` run showed that unknown flags are rejected):

```
codex exec resume \
  --json \
  --skip-git-repo-check \
  [-m <model>] \
  [--dangerously-bypass-approvals-and-sandbox] \
  [-c mcp_servers.zerohead.url=...] \
  [-c mcp_servers.zerohead.bearer_token_env_var="ZEROHEAD_MCP_TOKEN"] \
  [-c mcp_servers.zerohead.default_tools_approval_mode="approve"] \
  <session id> \
  -
```

The process cwd is still the working directory on resume. There is no invented `-c sandbox=...` key. `--sandbox` is omitted on resume unless the bypass flag is set, and the bypass flag is passed because resume help lists `--dangerously-bypass-approvals-and-sandbox`.

`<mode>` defaults to `workspace-write`. Also `read-only` and `danger-full-access`. When `bypass_approvals_and_sandbox` is true it replaces `--sandbox`, even if `sandbox` is also set (the sandbox value is still validated).

The final argument is `-`. Exec help says instructions are read from stdin when the argument is omitted or is `-` (`exec-help.txt`). Resume help says the same for `-`. If a prompt argument and piped stdin are both set, stdin is appended as a `<stdin>` block, so the prompt text is never also an argument. Stdin is closed after the prompt is written.

The stderr line `Reading additional input from stdin...` is ignored. It is not a `Stderr` event and it is not the failure text.

Codex has no system-prompt flag. `system_append` is prepended to the prompt:

```
# Additional instructions

<system_append>

# Task

<prompt>
```

The bearer token is the environment variable `ZEROHEAD_MCP_TOKEN`, set on the child after the user's env so it wins. It is never an argument. The URL is a TOML basic string (`\` and `"` escaped). The three `-c` overrides are passed only when the run has an MCP endpoint, including on resume. The earlier real run connected with the URL and bearer overrides. The approval override was on the command line of the usage-limited smoke above; that run accepted the command and kept `workspace-write`, and it did not reach a tool call.

`config` keys: `command` (default `codex`), `model`, `sandbox` (default `workspace-write`), `bypass_approvals_and_sandbox` (default false), `env`, `secrets`. There is no `args` key. A config that sets `args` is rejected with `invalid adapter config: free-form arguments are not supported; the config keys are command, model, sandbox, bypass_approvals_and_sandbox, env, secrets`. That includes spellings that used to slip past a flag block-list (`-sdanger-full-access`, `-C/tmp`, a glued `-c`, `--ephemeral`).

`turn.completed` becomes `Usage` only when it has a `usage` object (missing counts are then zero), with `cost_e7: None` (Codex reports no price). With no `usage` object nothing is reported, so the engine charges its estimate. Success requires exit 0, a `turn.completed`, and no error event. Exit 0 without `turn.completed` is a failure: `the agent exited before it finished`. `type: error` and types ending in `.failed` supply the failure message and emit no event of their own. `result_text` is the last `agent_message`.

### Process

```
<command>
```

No arguments are passed; if the command needs arguments, wrap it in a script. `command` is required. The prompt (with `system_append` prepended when set) is written to stdin and stdin is closed. Working directory is `spec.cwd`.

Environment set on the child after `config.env` and `spec.env` so zerohead's values win: `ZEROHEAD_RUN_ID`, `ZEROHEAD_AGENT_ID`, `ZEROHEAD_TASK_ID` (absent, not empty, when the run has no task) and, when an MCP endpoint exists, `ZEROHEAD_MCP_URL` and `ZEROHEAD_MCP_TOKEN_FILE` (a current-user-only private file `zerohead-token-<random>/token`, mode `0600` inside a `0700` dir on Unix, removed before `Finished`). The token never appears in arguments.

Each stdout line becomes a `Text` event; stderr lines become `Stderr` events. Exit 0 is `succeeded` with the last non-empty stdout line as `result_text`; any other exit is `failed` with the last 4 KiB of stderr.

`config` keys: `command` (required), `env`, `secrets`. Setting `args` is rejected.

### HTTP

No child process is started. Sends one `POST` request with `Content-Type: application/json` (via `reqwest` + `rustls` with native roots; redirects disabled with `Policy::none()`) and body:

```json
{
  "run_id": "...",
  "agent_id": "...",
  "task_id": "...",
  "prompt": "...",
  "system_append": null,
  "cwd": "...",
  "mcp": { "url": "...", "token": "..." }
}
```

`agent_id` is always sent; `task_id` is left out when the run has no task. Both come from `RunSpec::agent_id` and `RunSpec::task_id`, which the engine fills in.

No proxy: the client is built with `no_proxy()`, so `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and the system proxy are never used, for any URL (the body carries the per-run token, and a proxy is not the agent it was made for). **Limit:** an owner who can reach a remote agent only through a proxy cannot use this adapter yet.

Token policy (`runner::http::may_send_token`): the MCP bearer token is included only for `https` URLs or plain `http` loopback addresses (`localhost`, `127.0.0.0/8`, `::1`). For plain `http` to any other host, the run still executes, `mcp.token` is omitted, and a `Stderr` event records why.

A 2xx response is `succeeded` (capped at 1 MiB); if the body is a JSON object with a string `result`, that string is `result_text`, otherwise the raw body text is used. Redirects (3xx), non-2xx responses (the body snippet is redacted first and then cut at 4 KiB; a fragment of a secret is removed at every cut, including the read limit of 4 KiB plus the longest secret, whatever length redaction leaves), oversized bodies (> 1 MiB), and transport errors are `failed`. The run's timeout (`TimedOut`) and cancel (`Cancelled`) drop the request future immediately, aborting the connection.

`config` keys: `url` (required, `http` or `https`), `headers` (optional map; every value is treated as a secret and added to redaction, and never echoed in validation errors), `secrets`. Setting `args` is rejected.

### OpenCode

```
opencode run \
  --standalone \
  --format json \
  [--auto] \
  [--model <provider/model#variant>] \
  [--agent <agent>] \
  [--session <session_id>] \
  <prompt>
```

`--auto` is passed unless `auto_approve` is `false`. `system_append` is prepended to `<prompt>` (no system-prompt flag exists on `opencode run`). Stdin is closed immediately. Working directory is `spec.cwd`.

When an MCP endpoint exists, a private per-run directory `zerohead-opencode-<random>/opencode/opencode.json` (dirs `0700`, file `0600` on Unix) is written with the v2 shape:

```json
{
  "mcp": {
    "servers": {
      "zerohead": {
        "type": "remote",
        "url": "<url>",
        "oauth": false,
        "headers": {
          "Authorization": "Bearer {env:ZEROHEAD_MCP_TOKEN}"
        }
      }
    }
  }
}
```

The child receives `XDG_CONFIG_HOME=<private dir>` and `ZEROHEAD_MCP_TOKEN=<token>` (set after user env). `XDG_DATA_HOME` is left untouched so saved credentials in `~/.local/share/opencode/opencode.db` remain reachable. The literal token never appears in `opencode.json` or argv, and the directory is deleted before `Finished`.

`config` keys: `command` (default `opencode`), `model`, `agent`, `auto_approve` (default `true`), `env`, `secrets`. Setting `args` is rejected.

#### OpenCode assumptions to verify against one real run

None of the following were executed against a real `opencode` v2.4.2 binary:

1. **Config discovery via `XDG_CONFIG_HOME`:** assumes `opencode run --standalone` reads `$XDG_CONFIG_HOME/opencode/opencode.json` on Linux/macOS/Windows and still loads saved credentials from `XDG_DATA_HOME` (`opencode.db`). Also assumes the task's project directory does not define a conflicting `zerohead` entry in `.opencode/opencode.json` (which has higher precedence).
2. **Prompt as positional argument and closed stdin:** `run --help` documents `[<message...>]` as positional; assumes closing stdin immediately does not cause `opencode run` to error or stall. The captured help text (`run-help.txt`) does not show that a `--` before the prompt is accepted, so the adapter does not add one: **a prompt that starts with `-` is refused** with an error (`the prompt cannot be sent: …`), since it could be read as an option. The prompt zerohead builds starts with "You are", so this is not met in normal runs. If one real run shows `--` is accepted, add it and drop the refusal.
3. **`{env:ZEROHEAD_MCP_TOKEN}` substitution:** from v2.4.2 docs; unverified locally with `--standalone` and `oauth: false`.
4. **`--format json` event schema:** v2.4.2 does not publish a JSONL schema. The tolerant parser (`runner::opencode_stream`) extracts `sessionID`/`session_id`, `type: text|message|assistant` (`part.text`/`text`/`content`), `type: tool_use|tool_call` (`part.tool`, `part.state.{input,status,output,error}`), `type: tool_result`, `type: step_finish|usage|result` (`part.tokens`/`usage`, `cost`), and `type: error`. Any JSON line whose structure does not match, and any malformed/non-JSON line, is emitted verbatim as `RunEvent::Text` and never dropped or failed.
5. **Exit code semantics:** assumes exit code 0 means success and non-zero means failure. **Fail closed (assumption to check against one real run):** an explicit `{"type":"error",…}` event makes the run `failed` even when the exit code is 0, with the event's message as the error (`OpenCode reported an error` when the message is not where the parser looks). Nothing else in the stream fails a zero exit. If a real OpenCode prints an `error` event for something it recovers from and still finishes the task, this rule is too strict.

### Pi

```
pi \
  --mode json \
  [--provider <provider>] \
  [--model <model>] \
  [--thinking <level>] \
  [--tools <tools>] \
  [--exclude-tools <tools>] \
  [--append-system-prompt <system_append>] \
  [--session-dir <session_dir>] \
  --agent-dir <private_dir> \
  [--no-mcp] \
  -- \
  <prompt>
```

`provider` requires `model` (validated up front). `thinking` must be one of `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`. `--` terminates option parsing before `<prompt>` so a leading `-` is never parsed as a flag. Stdin is closed immediately. Working directory is `spec.cwd`.

Every run gets a private per-run directory `zerohead-pi-<random>/` (`0700` on Unix) that receives `mcp.json` (`0600` on Unix) and nothing else. With an MCP endpoint it is:

```json
{
  "mcpServers": {
    "zerohead": {
      "type": "http",
      "url": "<url>",
      "headers": {
        "Authorization": "Bearer ${ZEROHEAD_MCP_TOKEN}"
      }
    }
  }
}
```

Without an endpoint `mcp.json` is `{"mcpServers": {}}` and `--no-mcp` is also passed. `PI_CODING_AGENT_DIR` is removed from the child's environment before `config.env` is applied; `--agent-dir` overrides it anyway (help text).

Pi 1.7.0 has no per-run `--mcp-config` flag; `--agent-dir` isolates `mcp.json` cleanly without modifying `~/.pi/agent/mcp.json` or writing `.pi/mcp.json` into the project repo (which would also require `--approve`). `--agent-dir` also relocates `auth.json`, and that is the point: **the adapter never reads, copies, links or writes the owner's Pi folder or its `auth.json`.** An earlier version copied `auth.json` into the private directory; that was removed because a refreshed single-use sign-in token written to the copy would be deleted with it, while the provider had already invalidated the token still in the owner's real file. A run therefore signs in only through provider API keys named in the agent's `env` setting (for example `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`); an owner who has only an OAuth sign-in from `pi auth login` has no sign-in for zerohead runs. No key is passed on the command line. With no key Pi's own error ends the run as `failed`, and its text (from stdout events or the last stderr lines, redacted as usual) is the run's `error`; an exit 0 with no finished stream keeps that stderr text too (`the agent exited before it finished: …`).

**No resume.** The private directory, and the session file in it, is deleted when the run ends, so there is nothing a later run could resume. The adapter ignores `resume_session` (no `--session` flag is passed) and drops the stream's `session` header, so no `Session` event is emitted and the run has no `session_id`. `session_dir` only chooses where Pi writes its own session file.

`config` keys: `command` (default `pi`), `provider`, `model`, `thinking`, `tools`, `exclude_tools`, `session_dir`, `env`, `secrets`. Setting `args` is rejected.

The stream parser (`runner::pi_stream`) parses the documented v1.7.0 events (`session`, `message_start`, `message_update`, `message_end`, `tool_execution_start`, `tool_execution_end`, `turn_end`, `auto_retry_end`, `agent_end`, `agent_settled`, `extension_error`). Because Pi's JSON mode can exit 0 on a failed or aborted response, success requires exit 0, `agent_settled` with `aborted: false`, no unresolved `auto_retry_end` / `assistantMessageEvent` error, and a final `stopReason` other than `error`, `aborted`, or `length`. A stream ending without `agent_settled` fails with `the agent exited before it finished`. **Unverified against a real Pi 1.7.0 run:** `--agent-dir` with `${ZEROHEAD_MCP_TOKEN}` expansion, whether Pi starts and reports a clear error with an empty agent directory and no provider key, whether API keys from `env` are enough to sign in, closed stdin behavior in JSON mode, and whether real v1.7.0 streams match the documented fixtures verbatim.

### Cursor

See the Cursor section above for the reasons. The argv order is locked by `cursor::tests::command_lines_golden`.

```
cursor-agent mcp enable zerohead          # before the run, only when it has an endpoint
cursor-agent -p --output-format stream-json --force --trust \
  [--model <model>] [--resume <session id>]
```

The prompt is on stdin. The environment has `ZEROHEAD_MCP_URL` and `ZEROHEAD_MCP_TOKEN` (removed when the run has no endpoint), after `config.env` and the run's `env`, so zerohead's values win. `<home>/.cursor/mcp.json` holds the one static `zerohead` entry. Exit 0 with no `result` line, and any `result` that is not a success, is a failure.

### Shared

All process-based adapters resolve the executable with the `which` crate (`PATH`, and `PATHEXT` on Windows). A missing program is `could not find \`<command>\`. <hint>`, and the hint says to install the CLI or set `command` to a full path. On Windows the child is started with `CREATE_NO_WINDOW` (`0x08000000`). A `.cmd` shim is started by passing the resolved path to `Command::new` and relying on Rust's batch-argument escaping (Rust 1.77+). Arguments are not joined into a `cmd /c` string. **None of the Windows behavior has been run**; this workspace is Linux.

`claude_code`, `codex`, and `process` pass the prompt on stdin (so prompts longer than the Windows ~32,000-char command-line limit work); `opencode` and `pi` pass the prompt as a positional argument per their CLI help and close stdin.

Each stdout line is parsed before any secret is removed. The MCP token and `config.secrets` are then replaced with `[redacted]` in the text fields of the events, in errors, and in stored strings. Replacement is one left-to-right pass over the original text: a longer secret wins when two overlap, and `[redacted]` is not scanned again. Secrets shorter than 8 characters are ignored. A secret cut in half by the line cap is not stored: a trailing prefix is stripped when the truncated text is stored, after parsing. Stderr is plain text, so it is capped and then redacted once as stored text. There is one implementation, `runner::redact`, used from the process supervisor. It is not applied twice.

One line is read up to 64 KiB. Only a line longer than that is truncated. The stored form is cut on a character boundary so the marker `…[truncated]` fits, and an incomplete UTF-8 sequence at the cut is dropped before the bytes are decoded. Bytes past the cap are discarded, not buffered. The stderr text on a failed `Finished` is the last 4 KiB of those lines. The front of that tail is cut at a line break when there is one; when one very long line is cut mid-line, a leading fragment of a secret is removed from the start of what is kept. A final line with no newline is still parsed.

After a cancel or timeout the supervisor waits at most 10 seconds for the process to exit, then emits `Finished` and drops the wait. It does not wait again. The prompt writer is aborted if it is still blocked when the run ends, the same way the output readers are. `tokio::process::Child::wait` is reactor-based and drops cleanly; it does not block a worker thread.

`runner::platform::process_start_time(pid)` reads the start time of a running process. `ProcessStartedAt::to_persist` is the decimal text a server stores, and `from_persist` is how that text is passed back to `kill_process_tree`. `0` and `unknown` are not usable start times. `kill_process_tree(pid, started_at)` kills that process and the processes it started only when a process with that id and start time still exists, and returns whether it killed it. A process that has already exited is `Ok(false)` for that process and does not stop the rest of the tree from being killed. A start time of 0 never matches, so nothing is killed on a guess. One real failure is returned after the remaining processes have been signalled. A signal that is refused is sent once more, and a process that is then gone within one second counts as gone, not as a failure: on Windows the signal is the `taskkill` program, which can report failure for a process that is gone a moment later. On Linux the start time is clock ticks from `/proc/<pid>/stat` field 22. Elsewhere it is seconds since the unix epoch, from sysinfo; a reported start time of 0 is treated as unknown. The id is checked again immediately before the signal. A reuse in that gap that lands on the same tick (Linux) or the same second (macOS and Windows) can still be killed. The start time is not a field of `RunEvent`.
