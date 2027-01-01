# Locus documentation

Start with a single fact, then decide which assistant can read it.

## Save your first fact

1. Open [Locus](https://locusvault.com/) and choose **Continue with Google**.
2. Select **+** beside **Dimensions** and create `career`.
3. Choose **Add parameter**. Set the key to `role` and the value to `Designer`. Save it.

## Share it with an assistant

1. Open **Agents → Add agent** and give the assistant a name. Copy the token into your password manager. Locus shows it once.
2. Select **Grant access**, choose `career/role` and set an expiry of one hour.
3. Follow the [assistant setup guide](clients.md) and ask the assistant to read `career/role`. See who read it under **Access logs**.

[Claude](https://locusvault.com/guide#claude) · [Codex](https://locusvault.com/guide#codex) · [VS Code](https://locusvault.com/guide#vs-code) · [ChatGPT Web](https://locusvault.com/guide#chatgpt-web)

## Download and set up the CLI

Download the [latest CLI release](https://github.com/akash-mitra/locus/releases/latest). Choose `locus-macos-arm64.tar.gz` for an Apple silicon Mac or `locus-linux-x86_64.tar.gz` for 64-bit Intel or AMD Linux. For other platforms, see [building from source](cli.md).

From the directory containing your download, run the following. Substitute the Linux filename if needed.

```sh
tar -xzf locus-macos-arm64.tar.gz
mkdir -p "$HOME/.local/bin"
install -m 755 locus "$HOME/.local/bin/locus"
export PATH="$HOME/.local/bin:$PATH"
locus --version
```

For the hosted service, create a separate agent called **CLI** and grant it access to `career/role`. In a Bash or Zsh terminal, enter the token when prompted.

```sh
export LOCUS_URL=https://locusvault.com
printf 'Agent token: '
read -rs LOCUS_TOKEN
printf '\n'
export LOCUS_TOKEN
locus get career/role
unset LOCUS_TOKEN
```

You should see `Designer`. The hosted CLI reads only the values included in its grants. Manage agents and edit your vault through the dashboard.

## More resources

[CLI commands](cli.md) · [REST API](rest.md) · [MCP tools](pcp.md) · [Self-hosting](../README.md#start-a-private-vault) · [Contact](contact.md)
