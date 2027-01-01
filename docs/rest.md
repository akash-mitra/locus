# REST API v1

Locus serves one owner's context at `https://HOST/api/v1`. The dashboard and [CLI](cli.md) use this API. See [PCP and MCP](pcp.md) for the separate agent tool interface.

Send a single `Authorization: Bearer <token>` header on every request. Use an owner token for administration or a separate agent token for each read-only client. Send `Content-Type: application/json` on POST and PUT. Use the exact configured HTTPS origin and verify TLS. The server rejects mismatched Host and Origin headers. Browser access is same-origin.

## Walkthrough

These examples use Bash, curl 7.82+ and jq. Run them in order in a **new Bash shell against an empty test deployment**. The shell exits on the first error. The examples create temporary data and a test agent, then remove the data and revoke the agent. The audit entries remain. Disable shell tracing. The helper passes the bearer header through a file descriptor to keep the token out of curl's arguments.

```bash
set +x
set -euo pipefail
base=https://localhost:8443/api/v1
ca="$PWD/.locus/localhost-ca.pem"
read -rsp 'Owner token: ' owner_token && echo
locus_request() {
  local token=$1 endpoint=$2
  shift 2
  curl --disable --silent --show-error --fail-with-body --proto '=https' --write-out '\n' \
    --cacert "$ca" --header @<(printf 'Authorization: Bearer %s\n' "$token") \
    "$@" "$base/$endpoint"
}
owner() { locus_request "$owner_token" "$@"; }
```

For a public TLS certificate, remove `--cacert "$ca"` and use the deployment's HTTPS origin. The default local CA is the public certificate created by `locusd init`.

### Create, read and update

Create a nested dimension and a sensitive JSON parameter. Missing ancestor dimensions are created automatically. Retrieving a single parameter requires both the dimension and the key.

```bash
owner dimensions --json '{"path":"career/projects"}'
owner parameters --json @- <<'JSON'
{
  "dimension": "career/projects",
  "key": "capacity",
  "value": {"hours_per_week": 10, "days": ["Mon", "Wed"]},
  "sensitivity": "sensitive",
  "provenance": "Quarterly plan",
  "valid_from": null,
  "valid_until": null
}
JSON

target='dimension=career%2Fprojects&key=capacity'
current=$(owner "parameter?$target")
printf '%s' "$current" | jq '{id, version, value, updated_at}'
```

PUT replaces all editable fields. Preserve the metadata that should remain unchanged. Send the version and ID read previously. On a conflict, retrieve the current record and review the changes before retrying.

```bash
updated=$(
  printf '%s' "$current" |
    jq '{id, version, value, sensitivity, provenance, valid_from, valid_until}
        | .value.hours_per_week = 12' |
    owner "parameter?$target" --request PUT --json @-
)
owner "history?$target" | jq 'map({version, updated_at})'
```

### Grant a single agent 30 minutes of access

The agent creation response contains its token **once**. This walkthrough uses a disposable agent. For durable integrations, deliver the token directly to the harness's secure credential store. Never send the owner token to a harness.

```bash
issued=$(owner agents --json '{"name":"Planning assistant"}')
agent_id=$(printf '%s' "$issued" | jq -er .agent.id)
agent_token=$(printf '%s' "$issued" | jq -er .token)
unset issued
agent() { locus_request "$agent_token" "$@"; }

agent dimensions                          # []
grant_id=$(
  jq -n --arg id "$agent_id" '{
    agent_id: $id, dimension: "career/projects", key: "capacity",
    include_sensitive: true, expires_at: (now + 1800 | todateiso8601)
  }' | owner grants --json @- | jq -er .id
)
agent dimensions                          # ["career","career/projects"]
agent parameters --get --data-urlencode 'dimension=career'
agent "parameter?$target" | jq '.value'
```

### Revoke, inspect and clean up

```bash
owner "grants/$grant_id" --request DELETE
agent parameters                          # []
owner "agents/$agent_id" --request DELETE
unset agent_token
owner 'events?limit=10' | jq 'map({at, actor, action, outcome})'

guard=$(printf '%s' "$updated" | jq -r '"id=\(.id)&version=\(.version)"')
owner "parameter?$target&$guard" --request DELETE
owner 'dimensions?path=career%2Fprojects' --request DELETE
owner 'dimensions?path=career' --request DELETE
unset owner_token current updated
```

## Endpoints

All paths below are relative to `/api/v1`. Encode query values as URL components. Success returns HTTP 200 and a JSON value, or HTTP 204 with an empty body where indicated. Lists are plain arrays.

| Method and path | Caller | Result |
| --- | --- | --- |
| `GET /dimensions` | Owner or agent | Sorted dimension paths. Agents see only paths containing visible parameters and their ancestors. |
| `GET /parameters?dimension=PATH` | Owner or agent | Full current records in that subtree, sorted by dimension and key. Omit the filter for all visible parameters. |
| `GET /parameter?dimension=PATH&key=KEY` | Owner or agent | One current record. |
| `POST /dimensions` | Owner | Send `{"path":"career/projects"}`. Returns 204. |
| `DELETE /dimensions?path=PATH` | Owner | Removes an empty leaf and revokes direct grants on it. Returns 204. |
| `POST /parameters` | Owner | Creates a new record in an existing dimension. Returns version 1. |
| `PUT /parameter?dimension=PATH&key=KEY` | Owner | Replaces the editable fields, appends a revision and returns the updated record. |
| `DELETE /parameter?dimension=PATH&key=KEY&version=N&id=ID` | Owner | Removes the parameter, its history and access through individual grants. Returns 204. |
| `GET /history?dimension=PATH&key=KEY` | Owner | All revisions, current first. |
| `GET /agents` | Owner | Agent records, including revoked agents. |
| `POST /agents` | Owner | Send `{"name":"Planner"}`. Returns `{"agent":{…},"token":"…"}`. |
| `DELETE /agents/ID` | Owner | Revokes the credential and all its grants. Returns 204. |
| `GET /grants` | Owner | Grant records, including expired and revoked grants. |
| `POST /grants` | Owner | Creates and returns a read-only grant. |
| `DELETE /grants/ID` | Owner | Revokes one grant. Returns 204. |
| `GET /events?limit=N` | Owner | Newest audit entries first. Default 100, range 1–1000. |

The dashboard uses `POST /session` with an owner token in the JSON field `token` to obtain an eight-hour Secure, HttpOnly, SameSite=Strict cookie. `DELETE /session` signs out. Login and cookie-authenticated mutations require a matching `Origin` and `X-Locus-Client: dashboard`. Sessions expire on server restart. Use bearer headers for integrations.

## Data and access rules

- **Parameter.** The creation fields above plus server-issued `id`, `version`, `created_at` and `updated_at`. The pair `dimension` and `key` is immutable. Each slash-separated segment and key matches `[a-z0-9][a-z0-9._-]{0,63}`. A dimension has at most 253 characters. The full `dimension/key` path has at most 255.
- **Editable fields.** Supply `value` (any JSON value), `sensitivity` (`normal` or `sensitive`) and a nonblank `provenance` of up to 256 characters. Omitting `valid_from` or `valid_until`, or passing `null`, clears that bound. Timestamps are RFC 3339. Agent access starts at `valid_from` and ends just before `valid_until`. The owner can always inspect the record. Do not store credentials. The server rejects some common credential fields but cannot identify every secret in arbitrary text.
- **Concurrency.** PUT and DELETE require the current integer `version`. Also supply the optional `id` to guard against a deleted parameter being recreated with the same path and version.
- **Agent.** Fields are `id`, `name`, `created_at`, `last_used_at` and `revoked_at`. Names have 1–80 printable characters. An agent starts with zero access. Its token remains valid until revoked, independent of individual grant expiries.
- **Grant.** Supply `agent_id` and `dimension`. A specific `key` binds the grant to that parameter's identity. To guard against concurrent deletion and recreation, also send the optional `parameter_id` from the record you reviewed. A different identity returns 409. Omitting `key` or setting it to `null` covers the entire dimension and all current and future descendants. `include_sensitive` defaults to false. Sensitive data requires an explicit opt-in on a matching grant. **Omitting `expires_at` or sending `null` creates an indefinite grant.** Otherwise supply a future timestamp. Responses add `id`, `created_at` and `revoked_at`. Grants are additive. Revocation prevents future reads under that grant. Agents may retain earlier results.
- **Audit event.** Fields are `id`, `at`, `actor`, `channel`, `action`, `outcome`, `count` and `object_ids` (up to 100 opaque IDs). Correlate agent actors with `GET /agents`. Application audit entries omit paths, values and tokens. Configure reverse proxies to redact query strings and authentication headers.

## Errors and limits

Application errors use `{"error":"…"}`. Check the HTTP status before decoding the body. Transport failures and middleware rejections can have plain-text or empty bodies.

| Status | Meaning |
| --- | --- |
| 400 | Invalid fields, query, timestamp or grant. |
| 401 | Missing, invalid or revoked credential. |
| 403 | Owner-only operation or failed browser origin check. |
| 404 | Unknown target or route. An invisible parameter and an absent parameter give the same response. Lists return an empty array when nothing is visible. |
| 408 | Request timeout. Check the current state before repeating a write. |
| 409 | Duplicate creation, stale version, replaced parameter or nonempty dimension. |
| 413 | Request body exceeds 128 KiB. |
| 415 | Missing or incorrect JSON content type on POST or PUT. |
| 421 | Host differs from the configured origin. |
| 500 | Internal or storage error. |

The REST API has no cursor pagination, bulk mutations or idempotency keys. Narrow list requests by dimension and treat all returned context as untrusted data. If the response to agent creation is lost, find and revoke the stranded agent before issuing another token.
