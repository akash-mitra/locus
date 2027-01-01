# Use Locus with Claude, Codex, ChatGPT Web and VS Code

Locus lets an assistant read selected facts through the Model Context Protocol (MCP). You choose each fact and how long the assistant can read it.

[Claude](#claude) · [Codex](#codex) · [ChatGPT Web](#chatgpt-web) · [VS Code](#vs-code) · [Test and revoke access](#test-and-revoke-access)

## Share one test value

1. Open your Locus dashboard. For a local vault, follow the [setup instructions](../README.md#start-a-private-vault) and use `https://localhost:8443`. For [hosted accounts](hosted.md), sign in with Google. The demo on port 3000 is for exploring the interface.
2. Use **+** beside **Dimensions** to create `career`. Choose **Add parameter** and save a normal string with key `role` and value `Designer`. If you already have this key, use a different test key throughout this guide.
3. For each connected client, choose **Agents → Add agent** and give it a name such as `Codex`. Copy the **agent token** into your password manager. Locus shows it once. Keep the owner token private.
4. Choose **Grant access**, select the agent, choose dimension `career` and scope `role`, and set expiry to **In 1 hour**. Leave sensitive values unchecked.
5. Copy the MCP URL shown with the token. The examples use `https://localhost:8443/mcp`. For a hosted vault, replace it with your own HTTPS endpoint, including `/mcp`.

For local connections, the computer running the client must trust the public `localhost-ca.pem` from your own vault. Browser trust alone may be insufficient. Keep certificate verification enabled. For hosted connections, use a certificate trusted by the client.

### Set the token for a terminal client

Use your secret manager to set `LOCUS_AGENT_TOKEN` for the client process. In Bash or Zsh, you can also run this in a fresh terminal and paste the agent token when prompted. The input stays hidden.

```sh
printf 'Agent token: '
read -rs LOCUS_AGENT_TOKEN
printf '\n'
export LOCUS_AGENT_TOKEN
```

Start the client from that terminal. Use a separate terminal and token for each client. Child processes can inherit the token. After closing the client, run `unset LOCUS_AGENT_TOKEN`. Keep credentials out of prompts and project files.

## Claude

### Claude Code

1. Set the token in your terminal. For a local vault, set `NODE_EXTRA_CA_CERTS` to the absolute path of your own `localhost-ca.pem` before launching Claude Code.
2. In your project directory, run the following. The single quotes let Claude Code read the token at connection time.

   ```sh
   claude mcp add-json locus '{"type":"http","url":"https://localhost:8443/mcp","headers":{"Authorization":"Bearer ${LOCUS_AGENT_TOKEN}"}}'
   claude
   ```

3. Enter `/mcp` and check that **locus** is connected. Try the [test prompt](#test-and-revoke-access).

[Claude Code MCP guide](https://code.claude.com/docs/en/mcp)

### Claude on the web or desktop

Use a hosted endpoint that Claude can reach over public HTTPS. On a personal plan with custom connectors enabled:

1. Open **Connectors → Add → Add custom connector** and enter the hosted MCP URL.
2. Choose **API key** and select **Authorization: Bearer**. Paste only the agent token. Claude adds the prefix.
3. Choose **Add**, then **Connect**. In a new conversation, open **+ → Connectors** and enable Locus.
4. Try the [test prompt](#test-and-revoke-access).

For a Team or Enterprise connector, a fixed API key gives everyone using that connector the same access. Use an agent dedicated to data intended for the whole group.

[Claude custom connector guide](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp)

## Codex

1. Add this section to `~/.codex/config.toml`. If the section already exists, update it.

   ```toml
   [mcp_servers.locus]
   url = "https://localhost:8443/mcp"
   bearer_token_env_var = "LOCUS_AGENT_TOKEN"
   ```

2. Set the token in your terminal and run `codex` there. For the IDE extension, make the variable available to the process that starts your editor, then restart it.
3. In the Codex terminal, type `/mcp` to inspect the connection. Try the [test prompt](#test-and-revoke-access).

[Codex MCP configuration](https://developers.openai.com/codex/mcp/)

## ChatGPT Web

**Share a value manually today.** Open `career/role` in Locus, copy only the value you want to share and paste it into a new ChatGPT conversation. For example:

> My current role is Designer. Suggest three skills I could practice this month.

This is a snapshot. Copy the value again when it changes. Revoking an agent grant cannot remove text already sent in a chat.

**Live access requires an OAuth connection.** ChatGPT Web uses an interactive sign-in for private MCP data. The Locus agent-token endpoint uses a fixed bearer token. Google sign-in to the dashboard alone does not authorize ChatGPT to read your vault.

If your deployment provides an OAuth-enabled MCP endpoint, use these steps:

1. In ChatGPT Web, enable **Developer mode** if required by your workspace. Open **Plugins → + → Add custom MCP server**.
2. Enter the hosted MCP URL and select **OAuth**. Use the client details supplied by the operator if required.
3. Review the permissions, create and install the plugin, and complete sign-in. Select the plugin in a new conversation and try the [test prompt](#test-and-revoke-access).

[ChatGPT custom MCP setup](https://developers.openai.com/api/docs/guides/custom-mcp-server) · [OAuth requirements](https://developers.openai.com/plugins/build/auth)

## VS Code

These steps use GitHub Copilot in VS Code. For the Codex extension, follow the [Codex steps](#codex).

1. Open `~/.copilot/mcp-config.json` or `$COPILOT_HOME/mcp-config.json` if you set that directory. Create it if needed. If you already have servers, add only the `locus` entry under `mcpServers`.

   ```json
   {
     "mcpServers": {
       "locus": {
         "type": "http",
         "url": "https://localhost:8443/mcp",
         "headers": { "Authorization": "Bearer ${LOCUS_AGENT_TOKEN}" },
         "tools": ["context_brief", "memory_list", "memory_read"]
       }
     }
   }
   ```

2. Set the token in your terminal. Fully quit VS Code and reopen it from that terminal with `code .`. For a remote session, configure the file and token on the machine running Copilot.
3. Select **Copilot** in Chat. Open the Command Palette and choose **Chat: Open Customizations → MCP Servers**. Check **locus**, then try the [test prompt](#test-and-revoke-access).

[VS Code MCP configuration](https://code.visualstudio.com/docs/agents/reference/mcp-configuration)

### Existing VS Code workspace configuration

If your workspace already uses `.vscode/mcp.json`, add this entry under `servers`. Use the same terminal steps above. VS Code can forward this definition to Copilot. Keep the token in the environment and check the endpoint before starting the server.

```json
{
  "servers": {
    "locus": {
      "type": "http",
      "url": "https://localhost:8443/mcp",
      "headers": { "Authorization": "Bearer ${env:LOCUS_AGENT_TOKEN}" }
    }
  }
}
```

[VS Code editor forwarding](https://code.visualstudio.com/docs/agents/reference/mcp-configuration#_editor-forwarding-to-copilot)

## Test and revoke access

In a new chat, ask:

> Use Locus to list the keys under career/ and read career/role. Tell me the value returned by the tool.

Approve the read if prompted. You should see `Designer`. In Locus, check **Access logs** for the agent's request.

- **Connection failed** — check the URL, whether the server is running, and certificate trust on the machine making the request.
- **Authentication failed** — check that the client inherited the right agent token. If you lost it, revoke the agent and create a new one.
- **No matching value** — check the exact key, the grant's expiry, and the parameter's validity dates.

To stop future reads, revoke the grant or choose **Agents → Revoke agent** to disable the token and all its grants. Repeat the test in a fresh chat and check the tool result. An assistant may retain information from earlier reads.

[CLI guide](cli.md) · [MCP tools and protocol details](pcp.md)
