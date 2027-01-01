"""Optional end-to-end check with the Python MCP SDK and upstream PCP schemas.

Run after cargo build --bins. See docs/pcp.md for dependencies and schema version.
This launches a temporary HTTPS server and only uses synthetic fixture data.
"""

import asyncio
import json
import os
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import httpx
from jsonschema import Draft202012Validator
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client
from referencing import Registry, Resource

BIN = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug"


def schemas(folder):
    registry = Registry()
    for name in ["memory.page", "tools"]:
        schema = json.loads((folder / f"{name}.schema.json").read_text())
        registry = registry.with_resource(schema["$id"], Resource.from_contents(schema))

    def check(key, data):
        ref = f'{schema["$id"]}#/$defs/{key}'
        Draft202012Validator({"$ref": ref}, registry=registry).validate(data)

    return check


async def exercise(session, cli, agent, check):
    server = await session.initialize()
    assert server.serverInfo.name == "locus"
    tools = (await session.list_tools()).tools
    assert {t.name for t in tools} == {"memory_list", "memory_read", "context_brief"}
    for tool in tools:
        assert tool.annotations.readOnlyHint and not tool.annotations.destructiveHint
        for schema in [tool.inputSchema, tool.outputSchema]:
            Draft202012Validator.check_schema(schema)
            assert "$ref" not in json.dumps(schema)

    async def call(tool, **arguments):
        check(f"{tool}_input", arguments)
        result = await session.call_tool(tool, arguments=arguments)
        assert not result.isError
        check(f"{tool}_output", result.structuredContent)
        return result.structuredContent

    path = "career/current/role"
    assert (await call("memory_list"))["pages"] == []
    grant = cli("grant", agent["id"], "--dimension", "career", "--for", "30m")
    brief = await call("context_brief", focus="role", token_budget=1500)
    assert [m["path"] for m in brief["memory"]] == [path]
    listing = await call("memory_list", prefix="career/", limit=1)
    assert len(listing["pages"]) == 1 and "next_cursor" not in listing
    page = await call("memory_read", path=path)
    assert json.loads(page["body"]) == {"team": "Writing"}
    assert await call("memory_read", id=listing["pages"][0]["id"]) == page
    cli("revoke", grant["id"])
    assert (await call("context_brief"))["memory"] == []
    denied = await session.call_tool("memory_read", {"path": path})
    assert denied.isError and denied.structuredContent["error"]["code"] == "not_found"


async def run(config, check):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    bind = f"127.0.0.1:{port}"
    origin = f"https://{bind}"
    env = {k: v for k, v in os.environ.items() if not k.startswith("LOCUS_")}
    env.update(LOCUS_CONFIG=str(config), LOCUS_URL=origin, LOCUS_BIND=bind)
    owner = subprocess.check_output([BIN / "locusd", "init"], env=env, text=True).strip()
    ca = str(config / "localhost-ca.pem")

    def cli(*args):
        out = subprocess.check_output(
            [BIN / "locus", "--json", *args],
            env=dict(env, LOCUS_TOKEN=owner, LOCUS_CA=ca),
        )
        return json.loads(out)

    with subprocess.Popen([BIN / "locusd", "serve"], env=env) as server:
        try:
            tls = ssl.create_default_context(cafile=ca)
            with httpx.Client(verify=tls, trust_env=False) as probe:
                for _ in range(100):
                    try:
                        probe.get(origin).raise_for_status()
                        break
                    except httpx.ConnectError:
                        time.sleep(0.05)
                else:
                    raise RuntimeError("Local server did not start")
            cli("dimensions", "create", "career/current")
            cli("put", "career/current/role", '{"team":"Writing"}', "--type", "json")
            cli("put", "career/current/salary", "excluded", "--sensitivity", "sensitive")
            data = cli("agents", "create", "SDK fixture")
            headers = {"Authorization": f'Bearer {data["token"]}'}
            async with httpx.AsyncClient(verify=tls, headers=headers, trust_env=False) as http:
                async with streamable_http_client(f"{origin}/mcp", http_client=http) as (r, w, _):
                    async with ClientSession(r, w) as session:
                        await exercise(session, cli, data["agent"], check)
        finally:
            server.terminate()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        asyncio.run(run(Path(folder), schemas(Path(sys.argv[1]))))
    print("MCP client, PCP I/O schemas and in-session grant checks passed")
