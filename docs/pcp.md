# Connecting agents and PCP compatibility

Locus implements a **read-only subset** of the [Portable Context Protocol v0.4 release candidate 1](https://github.com/pcp-protocol/pcp/blob/7acb77862659dc14d417eef87225fbac3eec8523/SPEC.md). It maps user-maintained parameters onto PCP memory pages. Locus makes **no PCP conformance claim**.

## Connect a harness

Use a distinct agent and grant for each harness. In the dashboard, create the agent, copy its one-time token into the harness's secret store, and grant read access to the smallest necessary scope. A new agent can see tool definitions but no parameters. The equivalent CLI sequence for a parameter you already created is

```sh
locus agents create "Career assistant"
locus grant AGENT_ID --parameter career/role --for 30m
```

Use the returned agent ID for `AGENT_ID`. Inject the new agent token into the environment of the process running the harness. Keep the owner token and configuration directory out of that environment. Avoid exposing agent tokens to child commands, model prompts or project files. The token identifies the agent until revoked. Access to each parameter independently requires a current grant.

Replace `https://context.example.org` with the server's configured HTTPS origin. A harness on the same computer can use `https://localhost:8443` if its TLS trust store includes the generated `localhost-ca.pem`. Verify the CA came from your own deployment before trusting it. For remote clients use a certificate valid for the server's hostname. Leave certificate verification enabled.

### Codex

In [Codex MCP configuration](https://developers.openai.com/codex/mcp/), add the following to `~/.codex/config.toml`. Provide `LOCUS_CODEX_TOKEN` through your local secret manager.

```toml
[mcp_servers.locus]
url = "https://context.example.org/mcp"
bearer_token_env_var = "LOCUS_CODEX_TOKEN"
```

### GitHub Copilot CLI and VS Code

For the [native Copilot harness](https://github.com/microsoft/vscode-docs/blob/98fd20ed40dfda56a143a4f10fa7f244e70ad07a/docs/agents/reference/mcp-configuration.md#portable-configuration), merge this into `$COPILOT_HOME/mcp-config.json` (default `~/.copilot/mcp-config.json`). Set `LOCUS_COPILOT_TOKEN` for the process on the machine running Copilot.

```json
{
  "mcpServers": {
    "locus": {
      "type": "http",
      "url": "https://context.example.org/mcp",
      "headers": { "Authorization": "Bearer ${LOCUS_COPILOT_TOKEN}" },
      "tools": ["context_brief", "memory_list", "memory_read"]
    }
  }
}
```

Restart the harness and ask it to list shared parameters in `career/` and read `career/role`. Revoke the grant with `locus revoke GRANT_ID`. The next call should show no matching page if no other active grant covers it. Agents and their providers can retain information already returned. Review their data handling before granting access.

## Transport and discovery

The server accepts [MCP Streamable HTTP](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) JSON-RPC requests at `POST /mcp`. Send `Authorization: Bearer <agent-token>`, `Content-Type: application/json` and `Accept: application/json, text/event-stream`. Use `initialize`, then `notifications/initialized`, then `tools/list` or `tools/call`. Set `MCP-Protocol-Version` to the negotiated version after initialization. The server supports the 2025-11-25 handshake and accepts 2025-06-18 and 2025-03-26 clients. Responses are JSON, with HTTP 202 and an empty body for accepted notifications. No server-side session, SSE stream, or browser cookie is required. Owner credentials cannot access MCP.

`GET /.well-known/pcp.json` provides public connection hints, including host key custody. `GET /.well-known/oauth-protected-resource/mcp` identifies the endpoint and header-based bearer method. Both are independent of the owner's data and grants. The server uses pre-issued, individually revocable credentials. Clients that require OAuth registration or authorization-code login need a different authentication flow than this MVP provides.

## Tool mapping

The tool names, arguments, annotations and structured results follow [§6 and the pinned tool schemas](https://github.com/pcp-protocol/pcp/blob/7acb77862659dc14d417eef87225fbac3eec8523/schemas/0.4/tools.schema.json). The advertised self-contained schemas describe only the implemented fields. All three tools share REST's server-side checks. Inaccessible, expired and future parameters are filtered before counting, sorting, pagination, and excerpt generation.

| Tool | Example arguments | Result |
| --- | --- | --- |
| `context_brief` | `{"focus":"career","token_budget":1500}` | Personal context summaries with complete JSON excerpts where they fit. Focus prioritizes case-insensitive literal matches in paths. The estimate allows three UTF-8 bytes per token of structured memory. Check `truncated` and use explicit reads for large items. |
| `memory_list` | `{"prefix":"career/","limit":50}` | Current summaries ordered by dimension, then key. Use the trailing slash for an exact dimension boundary. Pass `next_cursor` back as `cursor` with the same filters. Restart if access changes invalidate the cursor. |
| `memory_read` | `{"path":"career/role"}` | Supply exactly one path or opaque page `id`. Parse the `body` string as JSON to preserve types. The `frontmatter` object carries metadata. |

A page path is `dimension/key` with the lowercase subset of the grammar in §5.1. All parameters project to the default partition and PCP fact type `semantic`. The owner is the source principal. Server timestamps use UTC, validity is start-inclusive and end-exclusive, and `x_locus` carries version and owner-supplied provenance. Deleting and recreating a parameter creates a new ID. Owner-only history and out-of-validity values stay outside the agent view even when a caller requests stale, archived or pending content.

The response includes machine-readable `structuredContent` and a text fallback with escaped `<memory_data>` blocks (§9.6). Treat both as untrusted data. Unknown and inaccessible pages yield the same `not_found` tool error. Logs contain outcomes, counts and opaque IDs. Paths, search terms, parameter values and tokens stay out of audit records.

## Boundaries and verification

This subset omits the 2026-07-28 MCP revision, OAuth server flows, profile extensions, memory search and writes, review, changes, delegation, PCP audit tools, and archive import/export and erasure. The dashboard and REST API provide local management and audit. Per §§2.6 and 10.3, discovery omits `pcp_version` and `conformance`, and the MCP server omits the PCP extension claim. Strict validators requiring a full discovery document will reject these hints. Configure such harnesses directly as MCP clients if supported.

`cargo test --test mcp` checks protocol handling, permission filtering, pagination, revocation, text escaping and audit minimization. The optional test below runs the real Rust server and CLI in a temporary deployment over TLS. It uses the Python MCP SDK and validates example inputs and successful results against the two upstream schema files. These checks cover this subset only. Run from the project root with Python 3.11 or later in a virtual environment.

```sh
cargo build --locked --bins
python -m pip install mcp==1.29.0 jsonschema==4.26.0
mkdir -p target/pcp-schemas
base=https://raw.githubusercontent.com/pcp-protocol/pcp/7acb77862659dc14d417eef87225fbac3eec8523/schemas/0.4
for name in tools memory.page; do
  curl -fsSL "$base/$name.schema.json" -o "target/pcp-schemas/$name.schema.json"
done
python tests/mcp_client.py target/pcp-schemas
```
