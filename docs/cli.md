# Locus CLI

`locus` is a REST client. Run it on any machine that can reach your server. It needs neither the database nor its encryption key. Run `locus --help` or `locus grant --help` to explore a command.

## Download and install

Download the archive for your computer from [Locus releases](https://github.com/akash-mitra/locus/releases/latest). Run `uname -m` to check the processor.

- Apple silicon Mac (`arm64`) uses `locus-macos-arm64.tar.gz`.
- Linux (`x86_64`) uses `locus-linux-x86_64.tar.gz`.

In the directory where you downloaded the file, unpack the archive and install the executable in your account. Use the matching filename for Linux.

```sh
tar -xzf locus-macos-arm64.tar.gz
mkdir -p "$HOME/.local/bin"
install -m 755 locus "$HOME/.local/bin/locus"
export PATH="$HOME/.local/bin:$PATH"
locus --version
```

To keep `locus` available in new terminals, add the `export PATH` line to `~/.zshrc` for Zsh or `~/.bashrc` for Bash.

For other platforms, install [Rust](https://rustup.rs/) and the [build prerequisites](../README.md#build-from-source), then run

```sh
git clone https://github.com/akash-mitra/locus.git
cd locus
cargo install --locked --path . --bin locus
locus --version
```

## Connect to Locus Vault

Open [locusvault.com](https://locusvault.com/) and sign in. In **Agents**, create a dedicated agent named **CLI**, save its token and grant it access to a value such as `career/role`. See [first steps](start.md) for a complete example.

```sh
export LOCUS_URL=https://locusvault.com
printf 'Agent token: '
read -rs LOCUS_TOKEN
printf '\n'
export LOCUS_TOKEN
locus list
locus get career/role
unset LOCUS_TOKEN
```

Hosted accounts use the dashboard for management and an agent token for CLI reads. If you see an empty list, check the grant, its expiry and whether the value is sensitive.

## Connect to a self-hosted vault

For the local server initialized with `locusd init`, use the generated public CA certificate. In Bash, load the owner token from your password manager without placing its value in shell history.

```bash
export LOCUS_CA="$PWD/.locus/localhost-ca.pem"
read -rsp 'Owner token: ' LOCUS_TOKEN && echo
export LOCUS_TOKEN
locus dimensions
```

The Compose image includes the client. For its default local TLS setup, after loading `LOCUS_TOKEN` in your shell, run the following from the project directory. Add `-T` to `docker compose exec` when piping stdin.

```bash
docker compose exec -e LOCUS_TOKEN -e LOCUS_CA=/config/localhost-ca.pem locus locus dimensions
```

For a server with a public TLS certificate, omit `LOCUS_CA` and set `LOCUS_URL` to the exact configured origin. Verify the host before supplying a token.

| Setting | Behavior |
| --- | --- |
| `--url` or `LOCUS_URL` | Defaults to `https://localhost:8443`. Provide an origin without a path. The client refuses HTTP outside loopback and never follows redirects. |
| `--ca` or `LOCUS_CA` | Trust an additional PEM certificate. Verify its source before trusting it. |
| `--token-file` or `LOCUS_TOKEN_FILE` | Read a token from a file supplied by a secret manager. This takes precedence over `LOCUS_TOKEN`. Restrict file permissions to your account. |
| `LOCUS_TOKEN` | An owner or agent bearer token. A token in the environment is inherited by child processes. Run `unset LOCUS_TOKEN` after use. |
| `--json` | Write the complete JSON result on stdout, including values and any newly issued token. An empty success prints `null`. Errors go to stderr with a nonzero exit status. |

The CLI never saves tokens or offers a literal token argument. Do not use passwords or API credentials as context. For private values, prefer stdin to command arguments. Disable shell tracing and avoid recording sensitive output.

## Manage context

A parameter path is its dimension followed by a slash and its key. Create a nested dimension in one step. Missing ancestors are created automatically.

```bash
locus dimensions create career/projects
locus put career/role "Data analyst"
locus put career/projects/capacity 12 --type number --provenance "Quarterly plan"
locus put career/projects/available true --type boolean
printf '%s' '{"formats":["csv","parquet"],"timezone":"UTC"}' |
  locus put career/projects/preferences - --type json --sensitivity sensitive

locus list career
locus get career/projects/preferences
locus get career/role --json | jq -r '.value'
```

- Paths use lowercase ASCII letters, digits, dots, underscores or hyphens. Each segment starts with a letter or digit and has 1–64 characters. A complete parameter path has at most 255 characters.
- `put` (alias `create`) only creates new entries. A value defaults to a string. Specify `--type number`, `--type boolean` or `--type json` to parse a different type. JSON accepts any JSON value, including `null`. Use `-` to read stdin. For strings, all characters including the final newline are preserved.
- `list` (alias `ls`) includes descendants. Human output omits values. With `--json` the response contains every visible value in scope.
- An agent can use `dimensions`, `list` and `get` for authorized data only. Management and version history require the owner token.

```bash
locus update career/projects/capacity 8 --type number --if-version 1
locus update career/projects/capacity --valid-until 2035-01-01T00:00:00Z
locus update career/projects/capacity --valid-until none
locus history career/projects/capacity
```

`update` preserves omitted metadata. Omit the value for a metadata-only edit. When replacing a value, specify its type again if it is not a string. Use RFC 3339 timestamps for `--valid-from` (inclusive) and `--valid-until` (exclusive), or `none` to clear either bound. Agents see a parameter only during this interval. The owner can still manage it outside the interval.

Updates and deletions read the current parameter and send back its ID and version to catch concurrent edits. Use `--if-version N` to require a specific version before proceeding. If there is a conflict, read the current record before retrying.

## Give one agent access

```bash
locus agents create Planner
locus agents
```

Copy the **one-time token** directly into the agent's secure configuration. Keep the owner token private. The new agent has no grants. Replace the placeholders below with the displayed **IDs**, which are distinct from credentials.

```bash
locus grant AGENT_ID --parameter career/role --for 2h
locus grant AGENT_ID --dimension career/projects --for 7d
locus grants
locus logs --limit 20
```

An individual grant follows the parameter's identity across updates. A dimension grant covers all current and future descendants. Both exclude sensitive data unless explicitly issued with `--include-sensitive`. Grants are additive. A second grant may independently allow access after the first expires or is revoked.

CLI grants expire after **24 hours by default**. Set one of `--for 30m`, `--for 8h`, `--for 7d`, `--until 2035-01-01T00:00:00Z` or `--forever`. Relative durations use the client clock. The server evaluates expiry on each request.

```bash
locus revoke GRANT_ID
locus agents revoke AGENT_ID
```

The first command revokes one grant. The second disables the credential and revokes all grants for that agent.

## Remove context

```bash
locus delete career/projects/capacity
locus delete career/projects/available --if-version 1 --yes
locus delete career/projects/preferences
locus dimensions delete career/projects
```

Parameter deletion removes its history and revokes individual grants. The CLI prompts before deletion. Scripts must use `--yes`. Only empty dimensions can be removed.
