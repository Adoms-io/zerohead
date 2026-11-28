# Pi stream fixtures

These files are documentation examples, not output captured from a local Pi run. No prompt was sent to Pi.

They were copied from the docs shipped in `@earendil-works/pi-coding-agent@1.7.0`. Those files match the v1.7.0 tag:

- https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/json.md
- https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/rpc.md
- https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/docs/rpc-commands.md

The same pages are also published at https://docs.pi.dev/latest/json, https://docs.pi.dev/latest/rpc, and https://docs.pi.dev/latest/rpc-commands. These copies follow the v1.7.0 tag.

Multi-line JSON examples were placed on one line. No fields were added or removed. Several examples keep the documentation placeholder `"..."` and are not a live transcript. `docs-example-compaction.jsonl` joins the pretty-printed `compaction_end` object from `json.md`.

The documented `get_state` response uses a non-JSON `{...}` placeholder for `model`, so that response is not stored here. The command is in `docs-example-rpc-commands.jsonl`. Its field names are in `ADAPTER-NOTES.md`.

| File | Source |
| --- | --- |
| `docs-example-session.jsonl` | `json.md` session header |
| `docs-example-sequence.jsonl` | `json.md` basic run |
| `docs-example-message-update.jsonl` | `json.md` text delta with usage |
| `docs-example-tool.jsonl` | `json.md` tool lifecycle. The example omits `durationMs`; the table on that page lists it. |
| `docs-example-retry.jsonl` | `json.md` assistant retry, then compaction retry |
| `docs-example-compaction.jsonl` | `json.md` compaction start and end |
| `docs-example-rpc.jsonl` | `rpc.md` command, response, and parse-error examples |
| `docs-example-rpc-commands.jsonl` | `rpc-commands.md` prompt, steer, abort, and get_state |
| `docs-example-rpc-events.jsonl` | `json.md` RPC-only `bash_execution_update` and `extension_error` |
