# zerohead-connectors

Outside MCP servers, re-exposed to a company's agents under zerohead's rules. The reasoning
is in [`DESIGN.md`](DESIGN.md).

An owner registers an outside MCP server as a connector. `Gateway` connects to it over
Streamable HTTP as a client, holds its credential, and offers its tools to agents as
`x_<slug>_<tool>`: nothing unless granted, an approval flag per tool, size caps on
everything the server says, and a `CallRecord` for every attempt. GitHub, Slack and Google
Workspace are presets on top, as data.

The crate opens no database and knows nothing about runs. The server passes one company's
connectors and grants in with each request as an `Access`, and stores what comes back.
`seal` and `open` keep credentials encrypted at rest under a `SecretKey`.

`crates/server` wires it in: the tables, the owner's methods on `/ws`, the tools on `/mcp` and the approval of a call that needs one (`plan/05` sections 3, 4, 6 and 7).

## Tests

`cargo test -p zerohead-connectors`. The tests use a stand-in MCP server on loopback
(`tests/standin`) that can behave well and badly. Nothing contacts a real service. The server's tests and the browser test reuse it: `cargo run -p zerohead-connectors --example standin` runs it as a program that prints each tool call it receives.

## Limits

- A credential is safe from agents only as far as the agent cannot read the owner's files.
  Anything running as the owner's user can read the key file and the database.
- Redaction finds whole credentials only. Matching pieces would let an agent guess a
  credential one character at a time. So it finds a whole credential (as it is, with
  spaces collapsed, JSON-escaped, percent-encoded, in base64, in any letter case) and not
  pieces, reversed or split copies; the crate itself never produces a piece.
- Nothing here has been run against GitHub, Slack or Google.
