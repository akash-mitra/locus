# Locus

**Keep your context in one place and choose what each AI assistant can read.** Locus is an open-source personal context vault with a web dashboard, a command-line client and a read-only Model Context Protocol (MCP) server.

For example, save your current role as `career/role`. Give Codex access to that one value for an hour. Later, update it once in Locus and any assistant with a current grant can read the new value.

- **Organize** facts by topic, search them and review earlier versions.
- **Share** a single value or an entire branch with one agent. Set an expiry and opt in separately for sensitive values.
- **Review** access logs and revoke permissions from the dashboard or CLI.

[Try the fictional demo](#take-a-tour) · [Run a private vault](#start-a-private-vault) · [Host multiple accounts](docs/hosted.md) · [Connect assistants](docs/clients.md) · [CLI](docs/cli.md) · [REST](docs/rest.md) · [MCP](docs/pcp.md) · [Security](SECURITY.md)

![Locus dashboard with fictional personal context](docs/dashboard.png)

## Connect your assistants

[Open Locus](https://locusvault.com/) · [Documentation](https://locusvault.com/docs) · [Download the CLI](https://github.com/akash-mitra/locus/releases/latest) · [Contact](https://locusvault.com/contact)

Open **Connect an agent** in the dashboard or visit `/guide` for the [step-by-step guide](docs/clients.md). Claude, Codex and VS Code can read granted values over MCP. The ChatGPT Web section explains manual sharing and the OAuth requirement for live access.

For multiple users, run [hosted mode](docs/hosted.md) with PostgreSQL and Google sign-in. Each Google account gets its own encrypted vault. The hosted dashboard manages grants and the CLI can read permitted values with an agent token. See the [AWS deployment guide](deploy/README.md) for ECS, HTTPS and DNS setup.

## Start a private vault

The self-hosted server runs locally with a single owner. It stores your data in SQLCipher and needs no model account, hosted database or external service.

Use Docker with Compose v2 and BuildKit. From this directory, run

```sh
docker compose build
docker compose run --rm locus init
```

Save the **one-time owner token** in your password manager. This command generates the SQLCipher key, an owner-token verifier and local TLS material. It refuses to initialize a nonempty configuration directory.

```sh
docker compose up -d
docker compose cp locus:/config/localhost-ca.pem ./localhost-ca.pem
curl --cacert ./localhost-ca.pem https://localhost:8443/.well-known/pcp.json
```

Trust **only the public CA certificate from your own deployment** in the browser you will use. For example, in Firefox go to Settings → Privacy & Security → Certificates → View Certificates → Authorities → Import, select `localhost-ca.pem` and allow it to identify websites. Visit [https://localhost:8443](https://localhost:8443) and unlock with the owner token. Use this exact hostname. The server validates Host and Origin. For remote access and an existing trusted certificate see [deploying with HTTPS](SECURITY.md#deploying-with-https).

The default publishes only on the host's loopback interface. Compose stores the encrypted database and configuration in separate named volumes. Use `docker compose stop` to stop and `docker compose up -d` to resume. Keep both volumes. **Deleting the config volume can make the vault unrecoverable.** Never share your configuration, owner token or database key with an agent.

## Take a tour

To explore the interface without setting up a vault, clone the repository and run the demo with the [build prerequisites](#build-from-source).

```sh
git clone https://github.com/akash-mitra/locus.git
cd locus
TMPDIR="$(cd "${TMPDIR:-/tmp}" && pwd -P)" cargo run --locked --example demo
```

Open [http://localhost:3000](http://localhost:3000). The demo uses a temporary store containing fictional records. It grants all visitors owner capabilities on that sample store, resets on restart and is excluded from the Docker image. Keep it local and use only fictional data.

## Share your first parameter

1. Use **+** beside **Dimensions** to create `career` or a nested path such as `career/goals`. Choose **Add parameter**, select `career`, and enter a key such as `role` and a value such as `Designer`.
2. Select **Agents → Add agent**. Save the new agent token in your harness's secure configuration. Each agent starts with zero access.
3. Choose **Grant access**, then select the agent, dimension, individual key or subtree, and expiry. A subtree includes future additions. Sensitive parameters require an explicit opt-in on the same grant.
4. Configure your client for Streamable HTTP at `https://localhost:8443/mcp` using the **agent** token. Try `memory_list` with `{"prefix":"career/"}`, then `memory_read` with `{"path":"career/role"}`. See [Codex and Copilot examples](docs/pcp.md).
5. Review **Access logs**. Revoke a single grant to remove that permission, or revoke the agent to disable its credential and all grants. Permissions are additive. A different grant can still authorize the same record.

The dashboard provides exact key and subtree browsing, local text filtering, type and sensitivity filters, sort controls, version history and a current-sharing preview. Press **/** to search and **N** to create. Select your account at the bottom of the sidebar to lock the vault. Changes made from other clients are visible on refresh.

## Command line

The image includes both binaries. For example, with a new local Compose deployment, in Bash

```bash
read -rsp 'Owner token: ' LOCUS_TOKEN && echo
export LOCUS_TOKEN
locus_local() {
  docker compose exec -T -e LOCUS_TOKEN -e LOCUS_CA=/config/localhost-ca.pem locus locus "$@"
}
locus_local dimensions create education/courses
locus_local put education/courses/current '["Statistics","Rust"]' --type json
locus_local get education/courses/current --json
locus_local update education/courses/current '["Rust"]' --type json --if-version 1
locus_local history education/courses/current
unset LOCUS_TOKEN
```

The [CLI guide](docs/cli.md) covers standalone installation, expiry durations, reading from stdin, the JSON output mode and using the CLI as an agent. Keep the owner environment separate from agent processes.

## Protocol scope

Locus targets the [Portable Context Protocol v0.4-rc1 specification](https://github.com/pcp-protocol/pcp/blob/7acb77862659dc14d417eef87225fbac3eec8523/SPEC.md). It exposes a **read-only subset** over MCP with pre-issued bearer tokens. The tools are `context_brief`, `memory_list` and `memory_read`. Parameter paths map to PCP memory pages. The body is JSON text and metadata accompanies the value. Public discovery hints contain no context inventory.

Locus makes **no full PCP compliance claim**. Strict PCP discovery and OAuth-only clients are outside this subset. See the [compatibility matrix, omissions and upstream schema test](docs/pcp.md). There are no agent writes, AI inference, document ingestion, synchronization, external data connectors or secret-brokering features.

## Build from source

Use current stable Rust (edition 2024), a C compiler, pkg-config and OpenSSL development files for bundled SQLCipher. On Debian these are `build-essential pkg-config libssl-dev`. Rust embeds the dashboard assets at build time. No Node runtime or separate frontend build is needed to serve it.

```sh
cargo build --locked --release --bins
./target/release/locusd init
./target/release/locusd serve
```

The default local configuration is `.locus/` under the working directory. For services set an absolute `LOCUS_CONFIG` outside the checkout. Use `.locus/localhost-ca.pem` for a default source installation. CLI and server options are listed by `locus --help` and `locusd serve --help`.

### Design

- `src/hosted/` handles Google sign-in, session storage and account isolation. PostgreSQL locks one vault per request and commits its encrypted snapshot and credential index together.
- `src/store/` owns SQLite schema versioning, immutable revisions, validity, authorization and the audit trail. One SQL visibility predicate serves list, point lookup and discovery. REST mutations and audit records share a transaction.
- `src/api/` and `src/api.rs` implement Axum handlers, owner sessions, bearer checks and public metadata. A single blocking worker at a time operates on the store. This keeps revocation and reads ordered in a small personal deployment.
- `src/mcp/` projects the filtered records into PCP summaries, pages and briefs. It has no write tools or separate access policy. The server uses stateless JSON responses over Streamable HTTP.
- `web/` is a self-contained HTML, CSS and JavaScript dashboard. `src/bin/` contains the Rust CLI. Both are ordinary REST clients. Future transports can share the same store and permission rules.

### Verify

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
docker compose config --quiet
```

These tests exercise SQLCipher restart and wrong-key rejection, grant boundaries and expiry, session and origin checks, TLS trust, revocation, optimistic concurrency, audit rollback, JSON-RPC and CLI flows. The intentional wrong-key test can print SQLCipher diagnostics. After building the image, run `bash tests/compose.sh` with port 8443 free to check first-run setup, the embedded dashboard assets, TLS, the in-container CLI and persistence across a restart. It uses a fresh Compose project and removes its test volumes on exit.

For an optional dashboard smoke test, use Node 22+ and Playwright. It starts a fresh local HTTPS deployment with test data and closes it when finished.

```sh
cargo build --locked --bins
npm install --no-save --package-lock=false playwright
npx playwright install chromium
node tests/dashboard.cjs
```

Set `CHROMIUM` to use an installed browser executable. The [Python MCP test](docs/pcp.md#boundaries-and-verification) is independent and validates successful responses against upstream schemas.

## Contribute

Found a bug or have a use case to share? [Open an issue](https://github.com/akash-mitra/locus/issues/new) with your platform, version and steps using fictional data. For code changes, fork the repository, run the [checks](#verify) and [open a pull request](https://github.com/akash-mitra/locus/pulls). For a security report, use [private vulnerability reporting](https://github.com/akash-mitra/locus/security/advisories/new).

## License

[MIT](LICENSE). Bundled [Inter](web/licenses/Inter.txt) and [Lucide](web/licenses/Lucide.txt) assets retain their respective licenses.
